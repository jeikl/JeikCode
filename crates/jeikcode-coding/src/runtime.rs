//! Stable driver control plane and kernel-agent owner for a coding runtime.
//!
//! The runtime owns the replaceable kernel [`AgentHandle`] so native controls and
//! events never need to traverse a legacy driver adapter.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::error::Error;
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;

use jeikcode_capabilities::session::snapshot::SnapshotPersistenceStatus;
use jeikcode_capabilities::session::{
    ContextBreakdownStats, DisplayAnchor, PendingPermission, PresentationEntry, RewindPoint,
    RewindTransactionReceipt, SessionLease, SessionStoreError, SessionTelemetry,
    TurnOutputBreakdown, TurnStat,
};
#[cfg(test)]
use jeikcode_capabilities::session::{PresentationFile, SessionMeta, StorageOwner};
use jeikcode_capabilities::tools::bash_runtime::BashRuntimeState;
use jeikcode_capabilities::tools::{ApprovalRequest, ApprovalResponse, APPROVAL_KIND};
use jeikcode_kernel::agent::AgentHandle;
use jeikcode_kernel::checkpoint::CompactionCheckpointError;
use jeikcode_kernel::event::{
    AgentCommand, AgentEvent, RequestId, StopReason, VisibleSystemEventInput,
};
pub use jeikcode_kernel::message::CompactTrigger;
use jeikcode_kernel::message::{
    CompactionStrategy, CompactionView, Conversation, ImageContent, Message, MessageMeta, Role,
    SessionSnapshot,
};
use jeikcode_kernel::provider::LlmProvider;
use jeikcode_kernel::task_coordinator::{
    format_duration_compact, CancelScope, InterruptEvent, SystemEventKind, TaskCoordinator,
};
use tokio::sync::{mpsc, oneshot, watch};

use crate::controllers::{
    classify_followup, evaluate_goal, goal_cap_stop_note, goal_continuation_message,
    summarize_for_goal, EvalOutcome, FollowupClass, GoalPhase, GoalProgress, GoalResult, GoalState,
    GoalTerminal, MAX_UNPRODUCTIVE,
};
use crate::parts::prepare_with_plugin_hook_source_reusing_lease;
#[cfg(test)]
use crate::prepare_with_plugin_hook_source;
use crate::{assemble, CodingAgentConfig, CodingProviderFactory, PluginHookSource, PrepareOptions};

/// Runtime facts emitted by the coding engine without depending on the legacy
/// `jeikcode-core` driver protocol.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub enum CodingRuntimeEvent {
    /// A kernel observation that is not owned as a runtime terminal/request.
    Agent(AgentEvent),
    /// Vision (VL) preprocessing recognised the turn's image(s) — the driver
    /// renders a "✓ VL recognised image, returned N chars" status line.
    VisionPreprocessSuccess {
        vl_model: String,
        char_count: usize,
    },
    /// Vision (VL) preprocessing failed — the driver surfaces a warning and
    /// re-attaches the images it remembers from submit so the user can retry
    /// without re-pasting from the clipboard.
    VisionPreprocessFailed {
        reason: String,
    },
    /// A potentially slow compaction strategy has started.
    CompactionStarted {
        trigger: CompactTrigger,
    },
    /// A compaction attempt reached exactly one terminal state.
    CompactionFinished {
        completion: CompactionCompletion,
    },
    /// Turn entered or left an API-idle suspended sleep state (`held_turn` State B
    /// waiting on background tasks or `/loop` wakeup timer).
    TurnSleepChanged {
        sleeping: bool,
    },
    /// Exactly-once runtime terminal on the native event stream.
    RuntimeStopped(RuntimeExit),
    /// Driver-correlated approval or other middleware request.
    Request(RuntimeRequest),
    /// Exactly one terminal for an accepted foreground turn.
    TurnFinished(TurnCompletion),
    /// Emitted immediately before [`TurnFinished`] when the kernel is guaranteed
    /// to continue immediately with a queued `drain_pending` steer turn (`StopReason::Stopped`).
    TurnContinuationPending {
        turn_id: u64,
    },
    ModeChanged {
        mode: RuntimeMode,
    },
    Reconfiguring {
        operation: ReconfigureKind,
    },
    Reconfigured {
        operation: ReconfigureKind,
    },
    ProviderChanged {
        provider: String,
        model: String,
    },
    /// A queued provider switch actually took effect at a kernel round boundary
    /// (the next `chat_stream`). The turn continues with the existing context;
    /// drivers attach a display-only `Switch to <model>` marker to the next
    /// assistant message. Never forwarded to the model.
    ModelSwitched {
        provider: String,
        model: String,
        reasoning_effort: Option<String>,
        context_window: Option<u32>,
        max_tokens: Option<u32>,
        thinking_budget: Option<u32>,
        requested_at: u64,
        applied_at: u64,
    },
    ProviderUnavailable {
        reason: ProviderUnavailableReason,
        forced: bool,
    },
    SessionNameSuggested {
        name: String,
    },
    /// Provisional first-prompt title (raw user input). Does not set `ai_named`
    /// or `user_renamed`; a later [`SessionNameSuggested`] may replace it, while
    /// protocol-pinned `user` titles never emit this.
    SessionTitleSeeded {
        name: String,
    },
    /// Ephemeral composer suggestion sampled after a naturally completed turn.
    /// It is not part of the conversation or session persistence. Drivers must
    /// discard it when the correlated generation/session/turn is no longer current.
    NextPromptSuggested {
        generation: RuntimeGeneration,
        session_id: Option<String>,
        turn_id: u64,
        text: String,
    },
    SessionChanged(SessionChanged),
    WorkingDirectoryChanged(std::path::PathBuf),
    GoalChanged(GoalProgress),
    UndoFinished(Result<UndoResult, RuntimeError>),
    RewindCatalogRefreshed(Result<RewindCatalog, RuntimeError>),
    RewindFinished(Result<RewindResult, RuntimeError>),
    ContextStatsRefreshed(Result<RuntimeContextStats, RuntimeError>),
    /// Per-bucket split of the exact prompt sent to the model for one request,
    /// emitted right after the matching `AgentEvent::Usage`. Captured at the
    /// kernel `on_request` seam so a round's streaming output never enters the
    /// input buckets until the NEXT request.
    ContextBreakdown {
        request_id: u64,
        breakdown: crate::context::ContextBreakdown,
    },
    SnapshotRestoreFinished {
        correlation_id: u64,
        result: Result<Arc<SessionSnapshot>, RuntimeError>,
    },
    SessionResumeFinished(Result<SessionChanged, RuntimeError>),
    ProviderReloadFinished(Result<RuntimeGeneration, RuntimeError>),
    ProviderDeactivationFinished(Result<RuntimeGeneration, RuntimeError>),
    ControllerWarning(String),
    /// Non-fatal failure of an auxiliary persistence surface such as the raw
    /// per-turn transcript. Drivers must present this outside the conversation;
    /// it is not model output and does not change the turn terminal.
    PersistenceWarning(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconfigureKind {
    Provider,
    Reprepare,
    FreshSession,
    ResumeSession,
    ChangeDirectory,
    RestoreSession,
    Undo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeGeneration(pub u64);

#[derive(Clone, Debug, PartialEq)]
pub struct McpStatusSnapshot {
    pub generation: RuntimeGeneration,
    pub servers: Vec<(String, jeikcode_capabilities::mcp::ServerStatus)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct McpToolsSnapshot {
    pub generation: RuntimeGeneration,
    pub server: String,
    pub status: Option<jeikcode_capabilities::mcp::ServerStatus>,
    pub tools: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionChanged {
    pub generation: RuntimeGeneration,
    pub session_id: Option<String>,
    pub working_dir: std::path::PathBuf,
}

#[derive(Clone)]
pub struct ReprepareInput {
    pub config: CodingAgentConfig,
    pub prepare: PrepareOptions,
    pub operation: ReconfigureKind,
}

#[derive(Clone, Debug)]
pub struct UndoResult {
    pub generation: RuntimeGeneration,
    pub snapshot: Arc<SessionSnapshot>,
    pub restored_prompt: String,
    pub target_n: usize,
    pub prompts_before: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RewindScope {
    Conversation,
    Code,
    ConversationAndCode,
}

impl RewindScope {
    fn restores_conversation(self) -> bool {
        matches!(self, Self::Conversation | Self::ConversationAndCode)
    }

    fn restores_code(self) -> bool {
        matches!(self, Self::Code | Self::ConversationAndCode)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RewindCatalog {
    pub generation: RuntimeGeneration,
    pub revision: u64,
    pub points: Vec<RewindPoint>,
    pub code_unavailable: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RewindResult {
    pub generation: RuntimeGeneration,
    pub scope: RewindScope,
    pub point: RewindPoint,
    pub snapshot: Arc<SessionSnapshot>,
    pub restored_prompt: Option<String>,
    pub restored_files: Vec<String>,
}

/// Internal ownership token carried by [`CodingRuntimeControl::BeginRewind`].
///
/// Public only because the driver control protocol is public; callers should use
/// [`CodingRuntimeHandle::rewind_from_catalog`] rather than construct or inspect it.
#[doc(hidden)]
pub struct RewindTransactionGuard {
    tx: mpsc::UnboundedSender<CodingRuntimeControl>,
    generation: u64,
    receipt: Option<RewindTransactionReceipt>,
}

impl RewindTransactionGuard {
    fn new(
        tx: mpsc::UnboundedSender<CodingRuntimeControl>,
        generation: u64,
        receipt: RewindTransactionReceipt,
    ) -> Self {
        Self {
            tx,
            generation,
            receipt: Some(receipt),
        }
    }

    fn receipt(&self) -> &RewindTransactionReceipt {
        self.receipt
            .as_ref()
            .expect("active rewind transaction has a receipt")
    }

    fn commit(mut self) -> RewindTransactionReceipt {
        self.receipt
            .take()
            .expect("active rewind transaction has a receipt")
    }

    fn take_for_compensation(&mut self) -> RewindTransactionReceipt {
        self.receipt
            .take()
            .expect("active rewind transaction has a receipt")
    }
}

impl Drop for RewindTransactionGuard {
    fn drop(&mut self) {
        let Some(receipt) = self.receipt.take() else {
            return;
        };
        let (done, _result) = oneshot::channel();
        let _ = self.tx.send(CodingRuntimeControl::FinishRewind {
            generation: self.generation,
            receipt,
            outcome: RewindFinalization::Recover,
            done,
        });
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SnapshotUndoResult {
    pub snapshot: SessionSnapshot,
    pub restored_prompt: String,
    pub target_n: usize,
    pub prompts_before: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeMode {
    #[default]
    Build,
    #[serde(rename = "accept_edits")]
    AcceptEdits,
    #[serde(rename = "bypass")]
    Auto,
    Plan,
}

impl RuntimeMode {
    pub fn next(self) -> Self {
        match self {
            Self::Build => Self::AcceptEdits,
            Self::AcceptEdits => Self::Auto,
            Self::Auto => Self::Plan,
            Self::Plan => Self::Build,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Build => Self::Plan,
            Self::Plan => Self::Auto,
            Self::Auto => Self::AcceptEdits,
            Self::AcceptEdits => Self::Build,
        }
    }

    pub fn is_plan(self) -> bool {
        matches!(self, Self::Plan)
    }

    pub fn is_auto(self) -> bool {
        matches!(self, Self::Auto)
    }

    pub fn is_accept_edits(self) -> bool {
        matches!(self, Self::AcceptEdits)
    }

    pub fn to_flags(self) -> (bool, bool, bool) {
        match self {
            Self::Build => (false, false, false),
            Self::AcceptEdits => (false, false, true),
            Self::Auto => (false, true, false),
            Self::Plan => (true, false, false),
        }
    }

    pub fn wire(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::AcceptEdits => "accept_edits",
            Self::Auto => "bypass",
            Self::Plan => "plan",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Build => "Build",
            Self::AcceptEdits => "AcceptEdits",
            Self::Auto => "Auto",
            Self::Plan => "Plan",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeContextStats {
    pub context_window: u32,
    pub used_tokens: u32,
    pub utilization: f32,
    pub model: String,
    pub working_dir: std::path::PathBuf,
    pub system_tokens: usize,
    pub tool_defs_tokens: usize,
    pub cold_zone_tokens: usize,
    pub sent_tokens: usize,
    pub total_messages: usize,
    pub system_prompt: String,
    pub breakdown: crate::context::ContextBreakdown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalContextInput {
    pub content: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeRequest {
    pub id: RequestId,
    pub kind: String,
    pub payload: serde_json::Value,
    pub snapshot: Option<Arc<SessionSnapshot>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuntimeTurnStats {
    pub last_usage: Option<MessageMeta>,
    pub duration: std::time::Duration,
    pub turn_count: usize,
    pub tool_call_count: usize,
}

fn estimate_stream_output_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    ((text.chars().count() as f64) / 3.5).ceil().max(1.0) as usize
}

/// Mirrors the WebUI live output-bucket accumulator server-side so TUI, WebUI and
/// cold starts share the same settled `tool / body / reasoning` numbers.
#[derive(Default)]
struct RuntimeOutputAccumulator {
    round_reasoning: usize,
    round_tool: usize,
    round_body: usize,
    turn_id: u64,
    reasoning: usize,
    tool: usize,
    body: usize,
    turn_output: usize,
    turn_billable: usize,
    last_request_id: Option<u64>,
}

impl RuntimeOutputAccumulator {
    fn begin_round(&mut self) {
        self.round_reasoning = 0;
        self.round_tool = 0;
        self.round_body = 0;
    }

    fn observe_text(&mut self, text: &str) {
        self.round_body = self
            .round_body
            .saturating_add(estimate_stream_output_tokens(text));
    }

    fn observe_reasoning(&mut self, text: &str) {
        self.round_reasoning = self
            .round_reasoning
            .saturating_add(estimate_stream_output_tokens(text));
    }

    fn observe_tool(&mut self, arguments: &str) {
        self.round_tool = self
            .round_tool
            .saturating_add(estimate_stream_output_tokens(arguments));
    }

    fn snapshot(&self) -> TurnOutputBreakdown {
        TurnOutputBreakdown {
            turn_id: self.turn_id,
            turn_output: self.turn_output,
            turn_billable: self.turn_billable,
            tool: self.tool,
            body: self.body,
            reasoning: self.reasoning,
        }
    }

    fn settle(&mut self, meta: &MessageMeta) -> TurnOutputBreakdown {
        if meta.request_id != 0 && self.last_request_id == Some(meta.request_id) {
            return self.snapshot();
        }
        if meta.turn_id != 0 && self.turn_id != meta.turn_id {
            self.turn_id = meta.turn_id;
            self.reasoning = 0;
            self.tool = 0;
            self.body = 0;
            self.turn_output = 0;
            self.turn_billable = 0;
        } else if self.turn_id == 0 {
            self.turn_id = meta.turn_id;
        }

        let completion = meta.tokens.completion as usize;
        let round_sum = self
            .round_reasoning
            .saturating_add(self.round_tool)
            .saturating_add(self.round_body);
        let (final_reasoning, final_tool, final_body) = if completion > 0 {
            if round_sum > 0 {
                let reasoning = ((self.round_reasoning as f64 * completion as f64)
                    / round_sum as f64)
                    .round() as usize;
                let tool = ((self.round_tool as f64 * completion as f64) / round_sum as f64).round()
                    as usize;
                let body = completion.saturating_sub(reasoning).saturating_sub(tool);
                (reasoning, tool, body)
            } else {
                (0, 0, completion)
            }
        } else {
            (self.round_reasoning, self.round_tool, self.round_body)
        };
        self.reasoning = self.reasoning.saturating_add(final_reasoning);
        self.tool = self.tool.saturating_add(final_tool);
        self.body = self.body.saturating_add(final_body);

        let settled_output = if completion > 0 {
            completion
        } else {
            round_sum
        };
        self.turn_output = self.turn_output.saturating_add(settled_output);
        let prompt = meta.tokens.prompt as usize;
        let cached = (meta.tokens.cached as usize).min(prompt);
        let settled_billable = settled_output.saturating_add(prompt.saturating_sub(cached));
        self.turn_billable = self.turn_billable.saturating_add(settled_billable);
        if meta.request_id != 0 {
            self.last_request_id = Some(meta.request_id);
        }
        self.begin_round();
        self.snapshot()
    }
}

fn publish_telemetry_usage_view(session_id: &str, telemetry: &SessionTelemetry) {
    let patch = telemetry.view_usage_patch();
    if patch.as_object().is_some_and(|object| !object.is_empty()) {
        jeikcode_capabilities::session::view::global().merge_usage(session_id, patch);
    }
}

fn persist_runtime_telemetry(
    resources: Option<&RuntimeResources>,
    update: impl FnOnce(&mut SessionTelemetry),
) {
    let Some(binding) = resources.and_then(|runtime| runtime.parts.session.as_ref()) else {
        return;
    };
    if let Ok(telemetry) = binding.manager.update_telemetry(&binding.id, update) {
        publish_telemetry_usage_view(&binding.id, &telemetry);
    }
}

/// Full response occupancy used by the context gauge: `prompt + completion`
/// (matches kernel `anchored_context_tokens` and WebUI's footer total).
fn context_occupancy_tokens(meta: &jeikcode_kernel::message::MessageMeta) -> usize {
    if meta.tokens.prompt > 0 {
        meta.tokens.prompt.saturating_add(meta.tokens.completion) as usize
    } else {
        meta.used_tokens as usize
    }
}

fn observe_runtime_telemetry(
    event: &AgentEvent,
    resources: Option<&RuntimeResources>,
    output: &mut RuntimeOutputAccumulator,
) {
    match event {
        AgentEvent::AssistantMessage { .. } => output.begin_round(),
        AgentEvent::TextDelta(text) => output.observe_text(text),
        AgentEvent::Reasoning(text) => output.observe_reasoning(text),
        AgentEvent::ToolStarted { call } => output.observe_tool(&call.arguments),
        AgentEvent::Usage(meta) => {
            let turn_output = output.settle(meta);
            let breakdown = resources
                .and_then(|runtime| runtime.parts.context_breakdown_hook())
                .and_then(|hook| hook.latest())
                .map(|estimate| {
                    let normalized = crate::context::normalize_breakdown(
                        estimate,
                        context_occupancy_tokens(meta),
                    );
                    ContextBreakdownStats {
                        prompt: normalized.prompt,
                        system_prompt: normalized.system_prompt,
                        user_prompt: normalized.user_prompt,
                        skills_prompt: normalized.skills_prompt,
                        mcp_prompt: normalized.mcp_prompt,
                        tool_defs: normalized.tool_defs,
                        user_request: normalized.user_request,
                        model_output: normalized.model_output,
                        tool_result: normalized.tool_result,
                        cold_summary: normalized.cold_summary,
                        other: normalized.other,
                        request_id: Some(meta.request_id),
                        turn_id: meta.turn_id,
                    }
                });
            persist_runtime_telemetry(resources, |telemetry| {
                telemetry.prompt = meta.tokens.prompt as usize;
                telemetry.completion = meta.tokens.completion as usize;
                telemetry.cached = meta.tokens.cached as usize;
                telemetry.ctx_window = meta.ctx_window as usize;
                telemetry.turn_id = meta.turn_id;
                telemetry.request_id = Some(meta.request_id);
                telemetry.ttft_ms = meta.ttft_ms;
                telemetry.output_tps = meta.output_tps;
                telemetry.compacted_context_tokens = None;
                if let Some(breakdown) = breakdown {
                    telemetry.context_breakdown = Some(breakdown);
                }
                telemetry.turn_output = Some(turn_output);
            });
        }
        AgentEvent::Compacted {
            committed: true,
            estimated_tokens_after,
            ..
        } => {
            let Some(after) = *estimated_tokens_after else {
                return;
            };
            if let Some(binding) = resources.and_then(|runtime| runtime.parts.session.as_ref()) {
                let _ = binding.manager.update_meta(&binding.id, |meta| {
                    meta.compacted_context_tokens = Some(after as u64);
                });
            }
            persist_runtime_telemetry(resources, |telemetry| {
                telemetry.compacted_context_tokens = Some(after as u64);
                telemetry.context_breakdown = None;
            });
        }
        _ => {}
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TurnCompletion {
    Completed {
        turn_id: u64,
        reason: StopReason,
        snapshot: Arc<SessionSnapshot>,
        stats: RuntimeTurnStats,
    },
    SnapshotUnavailable {
        turn_id: u64,
        reason: StopReason,
        error: RuntimeSnapshotError,
        stats: RuntimeTurnStats,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeSnapshotError {
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserInput {
    pub text: String,
    pub images: Vec<ImageContent>,
    /// 调用方铸造的持久消息 id（`u-…`）。`None` = 内核自行分配。
    /// 跨端一致性依赖它：同一个提问在 wire / 磁盘 / 大纲三处必须是同一个 id。
    pub id: Option<String>,
    /// 用户原始输入原文（在 steer / local_context / VL 预处理前保留）。
    #[allow(dead_code)]
    pub display_text: Option<String>,
}

impl UserInput {
    /// Text-only input without a caller-minted identity.
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            images: Vec::new(),
            id: None,
            display_text: None,
        }
    }

    /// Attach the caller-minted identity (used by `/chat` and `/chat/steer`).
    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Attach explicit pre-wrap user display text.
    pub fn with_display_text(mut self, display_text: impl Into<String>) -> Self {
        self.display_text = Some(display_text.into());
        self
    }
}

/// Ordered, fire-and-forget driver requests. This is the native replacement for
/// the core AgentCommand channel during asynchronous runtime startup.
#[derive(Clone, Debug)]
pub enum DriverCommand {
    Submit(UserInput),
    Respond {
        id: RequestId,
        value: serde_json::Value,
    },
    Cancel,
    CancelSteer {
        text: Option<String>,
        message_id: Option<String>,
    },
    PauseGoal,
    Compact(Option<String>),
    SetMode(RuntimeMode),
    QueueLocalContext(LocalContextInput),
    ReloadProvider(CodingAgentConfig),
    DeactivateProvider(ProviderUnavailableReason),
    UndoToPrompt(Option<usize>),
    Rewind {
        turn_id: u64,
        scope: RewindScope,
    },
    RefreshContextStats,
    RestoreSnapshot(SessionSnapshot),
    RestoreSnapshotCorrelated {
        snapshot: SessionSnapshot,
        correlation_id: u64,
    },
    StartGoal(String),
    StopGoal,
    Shutdown,
}

impl From<String> for UserInput {
    fn from(text: String) -> Self {
        Self {
            text,
            images: Vec::new(),
            id: None,
            display_text: None,
        }
    }
}

impl From<&str> for UserInput {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitReceipt {
    Started { generation: u64, turn_id: u64 },
    Steered { generation: u64, turn_id: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeError {
    Busy,
    SessionInUse { id: String },
    StaleRequest { id: RequestId },
    DeliveryFailed,
    Unavailable,
    ProviderUnavailable(ProviderUnavailableReason),
    SnapshotUnavailable(String),
    ReconfigureFailed(String),
    InvalidWorkingDirectory(String),
    UndoOutOfRange { requested: usize, available: usize },
    RewindPointUnavailable { turn_id: u64 },
    CodeRewindUnavailable(String),
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("coding runtime is busy"),
            Self::SessionInUse { id } => {
                write!(f, "session {id:?} is already in use by another runtime")
            }
            Self::StaleRequest { id } => write!(f, "runtime request {id} is stale"),
            Self::DeliveryFailed => f.write_str("kernel command delivery failed"),
            Self::Unavailable => f.write_str("coding runtime is unavailable"),
            Self::ProviderUnavailable(reason) => write!(f, "provider unavailable: {reason}"),
            Self::SnapshotUnavailable(message) => write!(f, "snapshot unavailable: {message}"),
            Self::ReconfigureFailed(message) => {
                write!(f, "runtime reconfiguration failed: {message}")
            }
            Self::InvalidWorkingDirectory(message) => f.write_str(message),
            Self::UndoOutOfRange {
                requested,
                available,
            } => write!(
                f,
                "cannot undo prompt {requested}; only {available} user prompts are available"
            ),
            Self::RewindPointUnavailable { turn_id } => {
                write!(f, "rewind point for turn {turn_id} is unavailable")
            }
            Self::CodeRewindUnavailable(reason) => {
                write!(f, "code rewind is unavailable: {reason}")
            }
        }
    }
}

impl Error for RuntimeError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderUnavailableReason {
    NotConfigured,
    AuthenticationRequired,
    UnsupportedBuild,
}

impl fmt::Display for ProviderUnavailableReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotConfigured => f.write_str("no provider configured — run /provider"),
            Self::AuthenticationRequired => {
                f.write_str("provider authentication required — configure via /provider")
            }
            Self::UnsupportedBuild => f.write_str(
                "this build cannot access the JeikCode gateway — use an official build or switch provider",
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderBootstrap {
    Required,
    RecoverAuthentication,
    Unavailable(ProviderUnavailableReason),
}

/// One totally ordered event emitted by a runtime instance.
#[derive(Clone, Debug)]
pub struct SequencedRuntimeEvent {
    pub generation: u64,
    pub sequence: u64,
    pub event: CodingRuntimeEvent,
}

pub type CodingRuntimeEvents = mpsc::UnboundedReceiver<SequencedRuntimeEvent>;

struct GenerationTaggedRuntimeEvent {
    generation: u64,
    event: CodingRuntimeEvent,
}

fn unwrap_runtime_event_for_display(event: CodingRuntimeEvent) -> CodingRuntimeEvent {
    match event {
        CodingRuntimeEvent::Agent(event) => CodingRuntimeEvent::Agent(
            jeikcode_capabilities::mcp::unwrap_mcp_call_event_for_display(event),
        ),
        other => other,
    }
}

struct RuntimeEventEmitter {
    raw: mpsc::UnboundedSender<CodingRuntimeEvent>,
    tagged: Option<mpsc::UnboundedSender<GenerationTaggedRuntimeEvent>>,
    generation: Arc<AtomicU64>,
}

impl RuntimeEventEmitter {
    fn send(&self, event: CodingRuntimeEvent) -> Result<(), ()> {
        let raw_sent = self.raw.send(event.clone()).is_ok();
        let tagged_sent = self
            .tagged
            .as_ref()
            .map(|sender| {
                sender
                    .send(GenerationTaggedRuntimeEvent {
                        generation: self.generation.load(Ordering::Acquire),
                        event,
                    })
                    .is_ok()
            })
            .unwrap_or(false);
        if raw_sent || tagged_sent {
            Ok(())
        } else {
            Err(())
        }
    }
}

/// Inputs needed to build the first runtime generation without a bridge dependency.
/// Injected hook that rewrites a user turn's `(text, images)` before it is
/// sent to the model — the seam for vision (VL) preprocessing.
///
/// When the active model can't accept images, the implementation replaces
/// them with a VL-generated text description and returns empty images; a
/// vision-capable model passes through unchanged. Lives here (rather than the
/// runtime calling `jeikcode_core::vision_preprocessor` directly) so
/// `jeikcode-coding` keeps its no-`core` dependency: the driver (CLI/daemon),
/// which has `core`, injects the concrete implementation via
/// [`CodingRuntimeStart::image_preprocessor`], mirroring `provider_factory`.
///
/// Runs on the async owner task with the turn already marked in-progress, so
/// it never blocks the (fire-and-forget) submit call or the UI spinner. It
/// DOES hold the runtime's owner loop for its duration — controls (cancel,
/// compact) queue until it returns — matching the retired bridge's behavior.
#[async_trait::async_trait]
pub trait ImagePreprocessor: Send + Sync {
    /// `active_model` is the runtime's resolved main-turn model name (honours
    /// a `--provider` / `/model` selection). `supports_vision` is the same
    /// flag the runtime already resolved onto [`CodingAgentConfig`] for this
    /// turn — pass it in so the preprocessor never relies on a startup
    /// snapshot that goes stale after `/model` reassemble. `session_id` is
    /// the active conversation's id, forwarded onto any auxiliary (VL) call
    /// so a gateway pins it to the same upstream account.
    ///
    /// Returns the rewritten input plus an optional [`VisionNotice`] the
    /// runtime turns into a user-visible status line (the "✓ VL recognised
    /// image …" toast / a failure warning). `None` = nothing to surface
    /// (vision-capable model or no images).
    async fn preprocess(
        &self,
        text: String,
        images: Vec<ImageContent>,
        active_model: String,
        supports_vision: bool,
        session_id: Option<String>,
    ) -> (UserInput, Option<VisionNotice>);
}

/// Result of a vision preprocessing pass, surfaced to the user as a status
/// line by the runtime (the driver deliberately can't render directly — it
/// runs on the owner task, not the UI loop).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VisionNotice {
    /// VL converted the image(s) to text — show the "recognised" toast.
    Recognised { vl_model: String, char_count: usize },
    /// VL failed (images were cleared from the model request + a failure
    /// marker folded into the text) — the driver surfaces a warning and
    /// re-attaches the images it remembers from submit (the runtime doesn't
    /// carry them, so image↔marker pairing stays authoritative on the driver).
    Failed { reason: String },
}

pub struct CodingRuntimeStart {
    pub agent: CodingAgentConfig,
    pub prepare: PrepareOptions,
    pub provider_factory: Arc<dyn CodingProviderFactory>,
    pub plugin_hooks: Arc<dyn PluginHookSource>,
    /// Optional VL preprocessing hook (see [`ImagePreprocessor`]). `None` on
    /// paths that either can't send images to a non-vision model or already
    /// preprocess upstream (the daemon today).
    pub image_preprocessor: Option<Arc<dyn ImagePreprocessor>>,
}

struct RuntimeResources {
    config: CodingAgentConfig,
    prepare: PrepareOptions,
    provider_factory: Arc<dyn CodingProviderFactory>,
    plugin_hooks: Arc<dyn PluginHookSource>,
    parts: crate::CodingParts,
    image_preprocessor: Option<Arc<dyn ImagePreprocessor>>,
}

struct NextPromptSuggestionOutcome {
    generation: u64,
    revision: u64,
    session_id: Option<String>,
    turn_id: u64,
    text: String,
}

/// Owner-loop delivery of an AI title attempt. The [`TitleFlightGuard`] stays
/// alive until this tuple is received so a retry cannot overlap the prior try.
type SessionNameSuggestion = (u64, Option<String>, crate::session_title::TitleFlightGuard);

fn ai_session_naming_enabled_for(runtime: &RuntimeResources) -> bool {
    runtime
        .config
        .subagent_config
        .as_deref()
        .map(jeikcode_config::config::ai_session_naming_enabled)
        .unwrap_or_else(|| {
            jeikcode_config::config::Config::load(&jeikcode_config::config::Config::default_path())
                .map(|config| jeikcode_config::config::ai_session_naming_enabled(&config))
                .unwrap_or(false)
        })
}

fn user_prompt_title_conversation(working_dir: &std::path::Path, text: &str) -> Option<String> {
    let display = jeikcode_capabilities::session::user_text_for_display(working_dir, text);
    let display = display.trim();
    if display.is_empty() {
        None
    } else {
        Some(format!("User: {display}"))
    }
}

/// At most one AI title task per session. Claim is held until the owner loop
/// observes the result, so failure retries never overlap a still-running try.
fn try_spawn_ai_session_title(
    resources: &Option<RuntimeResources>,
    session_name_tx: &mpsc::UnboundedSender<SessionNameSuggestion>,
    generation: u64,
    conversation: String,
) -> bool {
    if conversation.trim().is_empty() {
        return false;
    }
    let Some(runtime) = resources.as_ref() else {
        return false;
    };
    let Some(binding) = runtime.parts.session.as_ref() else {
        return false;
    };
    let accept = binding
        .manager
        .read_meta(&binding.id)
        .ok()
        .map(|meta| {
            crate::session_title::should_accept_ai_name(meta.user_renamed, meta.ai_named)
                && (meta.turn_count <= 1
                    || jeikcode_capabilities::session::SessionMeta::name_needs_fallback(
                        &meta.name, &meta.id,
                    ))
        })
        .unwrap_or(false);
    if !accept || !ai_session_naming_enabled_for(runtime) {
        return false;
    }
    // Dedicated lightweight, non-reasoning configuration for title generation.
    // Avoids runaway reasoning token explosion, timeouts, or output truncation
    // on thinking models configured with high thinking_budget.
    let mut title_cfg = runtime.config.clone();
    title_cfg.thinking_budget = None;
    title_cfg.thinking_enabled = Some(false);
    title_cfg.thinking_type = Some("disabled".to_string());
    title_cfg.chat_options.reasoning_effort = Some(jeikcode_kernel::provider::ReasoningEffort::Low);
    let Ok(provider) = runtime
        .provider_factory
        .build(&title_cfg, Some(binding.id.as_str()))
    else {
        return false;
    };
    let Some(guard) = crate::session_title::try_begin_title_flight(&binding.id) else {
        return false;
    };
    let tx = session_name_tx.clone();
    let manager = binding.manager.clone();
    let session_id = binding.id.clone();
    tokio::spawn(async move {
        let name = crate::session_title::generate_session_title(provider, conversation).await;
        // If the runtime owner loop is still alive, deliver via channel so it can
        // update metadata and broadcast SessionNameSuggested. If the runtime shut down
        // early (e.g. single-turn webui /chat completed), directly persist to metadata
        // so `ai_named: true` and the generated title are never lost to a closed channel.
        if let Some(ref generated_name) = name {
            if tx.send((generation, name.clone(), guard)).is_err() {
                let _ = manager.update_meta(&session_id, |meta| {
                    if !crate::session_title::should_accept_ai_name(
                        meta.user_renamed,
                        meta.ai_named,
                    ) {
                        return None;
                    }
                    let old_name = std::mem::replace(&mut meta.name, generated_name.clone());
                    meta.ai_named = true;
                    // 自动命名属于助手侧活动，不得刷新侧栏活跃时间。
                    Some(old_name)
                });
            }
        } else {
            let _ = tx.send((generation, None, guard));
        }
    });
    true
}

/// A native coding runtime. Dropping `events` causes a fail-closed shutdown.
pub struct CodingRuntime {
    pub handle: CodingRuntimeHandle,
    pub events: CodingRuntimeEvents,
    pub task: tokio::task::JoinHandle<RuntimeExit>,
    pub session: Option<RuntimeSessionInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeSessionInfo {
    pub id: String,
    pub resumed: bool,
}

#[derive(Debug)]
pub enum RuntimeStartError {
    Prepare(std::io::Error),
    SessionInUse { id: String },
    Provider(crate::ProviderBuildError),
    Assemble(std::io::Error),
}

impl fmt::Display for RuntimeStartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Prepare(error) => write!(f, "coding runtime prepare failed: {error}"),
            Self::SessionInUse { id } => {
                write!(f, "session {id:?} is already in use by another runtime")
            }
            Self::Provider(error) => write!(f, "coding runtime provider failed: {error}"),
            Self::Assemble(error) => write!(f, "coding runtime assemble failed: {error}"),
        }
    }
}

impl Error for RuntimeStartError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Prepare(error) | Self::Assemble(error) => Some(error),
            Self::Provider(error) => Some(error),
            Self::SessionInUse { .. } => None,
        }
    }
}

/// Terminal state of a compaction accepted by the coding runtime.
#[derive(Clone, Debug, PartialEq)]
pub enum CompactionCompletion {
    /// The kernel returned a normal compaction result.
    Completed(CompactionOutcome),
    /// The prepared result could not be durably checkpointed, so it was not committed.
    Failed {
        trigger: CompactTrigger,
        error: CompactionCheckpointError,
    },
    /// The owning runtime was replaced or stopped before the kernel returned a result.
    Interrupted {
        trigger: CompactTrigger,
        reason: CompactionInterruption,
    },
}

impl CompactionCompletion {
    /// Trigger that initiated this compaction attempt.
    pub fn trigger(&self) -> &CompactTrigger {
        match self {
            Self::Completed(outcome) => &outcome.trigger,
            Self::Failed { trigger, .. } => trigger,
            Self::Interrupted { trigger, .. } => trigger,
        }
    }

    /// Whether this terminal belongs to a user-requested `/compact`.
    pub fn is_manual(&self) -> bool {
        matches!(self.trigger(), CompactTrigger::Manual { .. })
    }
}

/// Why a compaction could not reach a kernel result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactionInterruption {
    /// The agent/session/provider owning the request was replaced.
    RuntimeReconfigured,
    /// The coding runtime was shut down.
    RuntimeShutdown,
    /// The current agent was already unavailable when delivery was attempted.
    RuntimeUnavailable,
}

/// The driver-neutral result of a compaction attempt.
#[derive(Clone, Debug, PartialEq)]
pub struct CompactionOutcome {
    pub trigger: CompactTrigger,
    pub epoch: u64,
    pub removed_messages: usize,
    pub bytes_before: usize,
    pub bytes_after: usize,
    pub committed: bool,
    pub estimated_tokens_before: usize,
    pub estimated_tokens_after: usize,
    /// 仅原地折叠/截断（未摘除消息）时，紫线通知展示的原因标签。
    pub fold_reason: Option<jeikcode_kernel::message::CompactFoldReason>,
    /// Exact candidate used for a committed manual compaction. For a session-bound
    /// runtime its durable checkpoint has already succeeded; ephemeral runtimes may
    /// also carry it so driver projections can converge on the live state.
    pub committed_snapshot: Option<Arc<SessionSnapshot>>,
}

/// Result of compacting an already-persisted conversation without starting an
/// agent loop. Used by stateless daemon slash-command execution.
pub struct SnapshotCompaction {
    pub messages: Vec<Message>,
    pub outcome: CompactionOutcome,
    pub mutation: SnapshotCompactionMutation,
    pub consumed_precompute: bool,
}

/// Optional persistent session context passed when running idle `/compact` on disk,
/// wiring artifact archive, `<id>.precompact.json`, and shared UI context settings.
pub struct SnapshotCompactionContext {
    pub manager: jeikcode_capabilities::session::SessionManager,
    pub session_id: String,
    pub compaction_config: Option<jeikcode_kernel::message::SharedCompactionConfig>,
}

/// Shape of the committed snapshot mutation. Stateless drivers use this to
/// preserve legacy-only fields on messages that survived compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotCompactionMutation {
    /// The kernel refused the plan or the policy proposed no changes.
    Noop,
    /// Existing message positions were retained; only message bodies changed
    /// in place (and a synthetic note may have been appended).
    RewriteOnly,
    /// One contiguous old span was replaced by a new span.
    Replace {
        old_start: usize,
        old_end: usize,
        new_end: usize,
    },
}

/// Apply the same v2 manual-compaction policy and kernel invariants to a
/// persisted message list.
pub async fn compact_snapshot(
    messages: Vec<Message>,
    provider: Arc<dyn LlmProvider>,
    focus: Option<String>,
) -> SnapshotCompaction {
    compact_snapshot_with_context(messages, provider, focus, None).await
}

/// Same as [`compact_snapshot`] with optional session persistence & precompute context.
pub async fn compact_snapshot_with_context(
    messages: Vec<Message>,
    provider: Arc<dyn LlmProvider>,
    focus: Option<String>,
    ctx: Option<SnapshotCompactionContext>,
) -> SnapshotCompaction {
    let mut conversation = Conversation {
        messages,
        cache_epoch: 0,
        compaction_baseline_tokens: None,
    };
    let floor = conversation.sacred_floor();
    let (recorded_window, used_tokens, _) = conversation.last_pressure();
    let pinned = provider.pinned_snapshot();
    let live_window = provider.context_window().max(pinned.context_window);
    let raw_ctx_window = if live_window > 0 {
        live_window
    } else {
        recorded_window
    };
    let ctx_window = jeikcode_kernel::agent::input_watermark_budget(raw_ctx_window);
    let utilization = if ctx_window > 0 {
        used_tokens as f32 / ctx_window as f32
    } else {
        0.0
    };
    let trigger = CompactTrigger::Manual { focus };
    let mut strategy = jeikcode_capabilities::compaction::OverflowCompaction::new(
        jeikcode_capabilities::compaction::StubCompaction::default(),
        Some(Arc::clone(&provider)),
    );
    let mut runtime_cfg = None;
    if let Some(c) = ctx {
        if let Ok(dir) = c.manager.artifacts_dir(&c.session_id) {
            let blobs_dir = jeikcode_capabilities::session::default_blobs_dir_for(c.manager.root());
            strategy = strategy.with_archive(Arc::new(
                jeikcode_capabilities::tools::output_artifact::ArtifactStore::new_global(
                    dir, blobs_dir,
                ),
            ));
        }
        if let Ok(pre_path) = c.manager.precompact_path(&c.session_id) {
            strategy = strategy.with_precompute_path(pre_path);
        }
        strategy = strategy
            .with_session_id(&c.session_id)
            .with_telemetry_sessions_root(c.manager.root().to_path_buf());
        if let Some(shared) = c.compaction_config {
            if let Ok(g) = shared.read() {
                runtime_cfg = Some(g.normalized());
            }
            strategy = strategy.with_compaction_config(shared);
        }
    }
    let plan = strategy
        .plan(&CompactionView {
            messages: &conversation.messages,
            trigger: trigger.clone(),
            ctx_window,
            used_tokens,
            utilization,
            sacred_floor: floor,
            at_turn_boundary: true,
            now_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            compact_threshold: runtime_cfg.as_ref().map(|c| c.compact_threshold),
            allow_tier15_fallback: false,
            compaction_baseline_tokens: conversation.compaction_baseline_tokens,
            chat_options: pinned.chat_options.as_ref(),
            model_id: &pinned.model_name,
            provider_scope: &pinned.provider_scope,
            raw_ctx_window,
            runtime_config: runtime_cfg,
            ..CompactionView::default()
        })
        .await;
    let consumed_precompute = plan.consumed_precompute;
    let fold_reason = plan
        .metrics
        .as_ref()
        .and_then(|metrics| metrics.fold_reason);
    let history_before_est =
        jeikcode_kernel::message::estimate_history_tokens(&conversation.messages) as usize;
    let mutation = snapshot_mutation(&conversation, &plan);
    let report = conversation.apply_plan(plan, floor);
    let history_after_est = conversation
        .compaction_baseline_tokens
        .map(|tokens| tokens as usize)
        .unwrap_or_else(|| {
            jeikcode_kernel::message::estimate_history_tokens(&conversation.messages) as usize
        });
    let estimated_tokens_after = report.committed.then(|| {
        // 此路径不持有挂载工具目录，传 0（只做历史比例校准，不假设固定开销）。
        jeikcode_kernel::message::estimate_post_compaction_prompt_tokens(
            used_tokens as usize,
            history_before_est,
            history_after_est,
            0,
            report.bytes_before,
            report.bytes_after,
        )
    });
    let mut outcome = CompactionOutcome::from_kernel_with_after(
        trigger,
        report.epoch_after,
        report.removed,
        report.bytes_before,
        report.bytes_after,
        report.committed,
        Some(used_tokens as usize).filter(|tokens| *tokens > 0),
        estimated_tokens_after,
    );
    outcome.fold_reason = fold_reason;
    let mutation = if report.committed {
        mutation
    } else {
        SnapshotCompactionMutation::Noop
    };
    SnapshotCompaction {
        messages: conversation.messages,
        outcome,
        mutation,
        consumed_precompute,
    }
}

fn snapshot_mutation(
    conversation: &Conversation,
    plan: &jeikcode_kernel::message::CompactionPlan,
) -> SnapshotCompactionMutation {
    let len = conversation.messages.len();
    let floor = conversation.sacred_floor().min(len);
    let old_start = plan.drain_from.max(floor).min(len);
    let old_end = plan.drain_to.min(len);
    if old_start < old_end || plan.summary.is_some() {
        let new_end = old_start + usize::from(plan.summary.is_some());
        SnapshotCompactionMutation::Replace {
            old_start,
            old_end,
            new_end,
        }
    } else {
        SnapshotCompactionMutation::RewriteOnly
    }
}

impl CompactionOutcome {
    /// Build an outcome from the kernel audit fields and the most recent real
    /// provider usage observed by the runtime owner.
    #[doc(hidden)]
    pub fn from_kernel(
        trigger: CompactTrigger,
        epoch: u64,
        removed_messages: usize,
        bytes_before: usize,
        bytes_after: usize,
        committed: bool,
        observed_tokens_before: Option<usize>,
    ) -> Self {
        Self::from_kernel_with_after(
            trigger,
            epoch,
            removed_messages,
            bytes_before,
            bytes_after,
            committed,
            observed_tokens_before,
            None,
        )
    }

    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub fn from_kernel_with_after(
        trigger: CompactTrigger,
        epoch: u64,
        removed_messages: usize,
        bytes_before: usize,
        bytes_after: usize,
        committed: bool,
        observed_tokens_before: Option<usize>,
        estimated_tokens_after: Option<usize>,
    ) -> Self {
        let estimated_tokens_before = observed_tokens_before
            .filter(|tokens| *tokens > 0)
            .unwrap_or(bytes_before / 4);
        let estimated_tokens_after = estimated_tokens_after.unwrap_or_else(|| {
            estimate_after_tokens(estimated_tokens_before, bytes_before, bytes_after)
        });

        Self {
            trigger,
            epoch,
            removed_messages,
            bytes_before,
            bytes_after,
            committed,
            estimated_tokens_before,
            estimated_tokens_after,
            fold_reason: None,
            committed_snapshot: None,
        }
    }

    /// Whether the attempt was explicitly requested by a user.
    pub fn is_manual(&self) -> bool {
        matches!(self.trigger, CompactTrigger::Manual { .. })
    }

    /// Whether the proposed compacted conversation was larger than the input.
    pub fn summary_would_grow(&self) -> bool {
        self.bytes_after > self.bytes_before
    }
}

fn estimate_after_tokens(tokens_before: usize, bytes_before: usize, bytes_after: usize) -> usize {
    if bytes_before == 0 {
        return tokens_before;
    }

    ((tokens_before as u128 * bytes_after as u128) / bytes_before as u128) as usize
}

/// Cloneable, stable control handle held by a driver.
#[derive(Clone, Debug)]
pub struct CodingRuntimeHandle {
    tx: mpsc::UnboundedSender<CodingRuntimeControl>,
    state: Arc<AtomicU64>,
    provider_unavailable_reason: Arc<AtomicU8>,
    held_sleeping: Arc<AtomicBool>,
    terminal: watch::Receiver<Option<RuntimeExit>>,
    /// Stable identity for this concrete runtime owner. Generations are scoped to
    /// one owner and may restart when a runtime is replaced, so external
    /// correlation must pair them with this value.
    instance_id: Arc<str>,
}

#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct RuntimeSnapshotReceipt {
    snapshot: Arc<SessionSnapshot>,
    undo_snapshot: Arc<SessionSnapshot>,
    revision: u64,
}

impl RuntimeSnapshotReceipt {
    /// 供跨 crate 集成测试构造 `CodingRuntimeControl::Snapshot` 回执。
    #[doc(hidden)]
    pub fn new(
        snapshot: Arc<SessionSnapshot>,
        undo_snapshot: Arc<SessionSnapshot>,
        revision: u64,
    ) -> Self {
        Self {
            snapshot,
            undo_snapshot,
            revision,
        }
    }
}

type RuntimeSnapshotWaiter = oneshot::Sender<Result<RuntimeSnapshotReceipt, RuntimeError>>;

/// Readiness of a runtime whose asynchronous preparation is owned by a driver adapter.
/// Once ready, consumers read the authoritative phase from the stable runtime handle
/// instead of maintaining a second lifecycle state mirror.
#[derive(Clone, Debug)]
pub enum DeferredRuntimeState {
    Starting,
    Ready(CodingRuntimeHandle),
    Failed(String),
}

impl CodingRuntimeHandle {
    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub fn is_stopped(&self) -> bool {
        self.terminal.borrow().is_some() || self.tx.is_closed()
    }

    /// Current actor-owned lifecycle state projected for fast driver checks.
    pub fn status(&self) -> RuntimeStatus {
        runtime_status(self.state.load(Ordering::Acquire))
    }

    /// Whether the runtime is currently sleeping in `held_turn`.
    pub fn is_held_turn_sleeping(&self) -> bool {
        !self.is_stopped() && self.held_sleeping.load(Ordering::Acquire)
    }

    /// Current reason an `AwaitingProvider` runtime cannot accept turns.
    /// The runtime owner is the sole writer; drivers use this projection to
    /// distinguish recoverable authentication from configuration/build gaps.
    pub fn provider_unavailable_reason(&self) -> Option<ProviderUnavailableReason> {
        decode_provider_unavailable_reason(self.provider_unavailable_reason.load(Ordering::Acquire))
    }

    /// Whether a fire-and-forget driver command can be accepted in the current
    /// authoritative runtime phase. Drivers use this before entering UI states
    /// that assume the command reached the runtime owner.
    pub fn accepts(&self, command: &DriverCommand) -> bool {
        !self.is_stopped() && runtime_phase_accepts_command(self.status().phase, command)
    }

    /// Request manual conversation compaction from the current kernel agent.
    pub fn compact(&self, focus: Option<String>) -> Result<(), RuntimeUnavailable> {
        let state = self.state.load(Ordering::Acquire);
        if !runtime_state_available(state) {
            return Err(RuntimeUnavailable);
        }
        self.tx
            .send(CodingRuntimeControl::Compact {
                generation: runtime_state_generation(state),
                focus,
            })
            .map_err(|_| RuntimeUnavailable)
    }

    pub fn dispatch(&self, command: DriverCommand) -> Result<(), RuntimeUnavailable> {
        let state = self.state.load(Ordering::Acquire);
        if self.is_stopped()
            || !runtime_phase_accepts_command(runtime_status(state).phase, &command)
        {
            return Err(RuntimeUnavailable);
        }
        let generation = runtime_state_generation(state);
        let command = match command {
            DriverCommand::UndoToPrompt(nth) => {
                let handle = self.clone();
                tokio::spawn(async move {
                    let _ = handle.undo_to_prompt(nth).await;
                });
                return Ok(());
            }
            DriverCommand::Rewind { turn_id, scope } => {
                let handle = self.clone();
                tokio::spawn(async move {
                    let _ = handle.rewind(turn_id, scope).await;
                });
                return Ok(());
            }
            DriverCommand::RefreshContextStats => {
                let handle = self.clone();
                tokio::spawn(async move {
                    let _ = handle.context_stats().await;
                });
                return Ok(());
            }
            command => command,
        };
        let control = match command {
            DriverCommand::Submit(input) => {
                let (done, _result) = oneshot::channel();
                CodingRuntimeControl::Submit {
                    generation,
                    input,
                    urgent: false,
                    done,
                }
            }
            DriverCommand::Respond { id, value } => {
                let (done, _result) = oneshot::channel();
                CodingRuntimeControl::Respond {
                    generation,
                    id,
                    value,
                    done,
                }
            }
            DriverCommand::Cancel => {
                let (done, _result) = oneshot::channel();
                CodingRuntimeControl::Cancel { generation, done }
            }
            DriverCommand::CancelSteer { text, message_id } => {
                let (done, _result) = oneshot::channel();
                CodingRuntimeControl::CancelSteer {
                    generation,
                    text,
                    message_id,
                    done,
                }
            }
            DriverCommand::PauseGoal => {
                let (done, _result) = oneshot::channel();
                CodingRuntimeControl::PauseGoal { generation, done }
            }
            DriverCommand::Compact(focus) => CodingRuntimeControl::Compact { generation, focus },
            DriverCommand::SetMode(mode) => {
                let (done, _result) = oneshot::channel();
                CodingRuntimeControl::SetMode {
                    generation,
                    mode,
                    done,
                }
            }
            DriverCommand::QueueLocalContext(input) => {
                let (done, _result) = oneshot::channel();
                CodingRuntimeControl::QueueLocalContext {
                    generation,
                    input,
                    done,
                }
            }
            DriverCommand::ReloadProvider(next) => {
                let (done, _result) = oneshot::channel();
                CodingRuntimeControl::ReassembleProvider {
                    generation,
                    next,
                    done,
                }
            }
            DriverCommand::DeactivateProvider(reason) => {
                let (done, _result) = oneshot::channel();
                CodingRuntimeControl::DeactivateProvider {
                    generation,
                    reason,
                    done,
                }
            }
            DriverCommand::UndoToPrompt(_)
            | DriverCommand::Rewind { .. }
            | DriverCommand::RefreshContextStats => {
                unreachable!("handled before control conversion")
            }
            DriverCommand::RestoreSnapshot(snapshot) => {
                let (done, _result) = oneshot::channel();
                CodingRuntimeControl::RestoreSnapshot {
                    generation,
                    snapshot,
                    done,
                }
            }
            DriverCommand::RestoreSnapshotCorrelated { snapshot, .. } => {
                let (done, _result) = oneshot::channel();
                CodingRuntimeControl::RestoreSnapshot {
                    generation,
                    snapshot,
                    done,
                }
            }
            DriverCommand::StartGoal(condition) => {
                let (done, _result) = oneshot::channel();
                CodingRuntimeControl::StartGoal {
                    generation,
                    condition,
                    done,
                    recovery_tx: self.tx.clone(),
                }
            }
            DriverCommand::StopGoal => {
                let (done, _result) = oneshot::channel();
                CodingRuntimeControl::StopGoal { generation, done }
            }
            DriverCommand::Shutdown => CodingRuntimeControl::Shutdown { generation },
        };
        self.tx.send(control).map_err(|_| RuntimeUnavailable)
    }

    async fn submit_inner(
        &self,
        input: UserInput,
        urgent: bool,
    ) -> Result<(SubmitReceipt, bool), RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::Submit {
                generation: runtime_state_generation(state),
                input,
                urgent,
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn submit(&self, input: UserInput) -> Result<SubmitReceipt, RuntimeError> {
        self.submit_inner(input, false)
            .await
            .map(|(receipt, _)| receipt)
    }

    /// 强行逐字保护打断续发（WebUI「立即发送」/ API 急发）：
    /// 若当前回合在途（含休眠、卡上游或运行 `<20s` 命令），在内核回合内原地打断当前阻塞、
    /// 提前将 `<20s` 前台命令升入看板并逐字保留已有内容，无缝注入新输入续跑。
    pub async fn urgent_submit(&self, input: UserInput) -> Result<SubmitReceipt, RuntimeError> {
        self.submit_inner(input, true)
            .await
            .map(|(receipt, _)| receipt)
    }

    /// 投递转向并额外返回本次是否唤醒了处于休眠态的 `held_turn`（`woke_held_turn`）。
    /// `daemon` 用它区分「在途 Steer（需等 `AgentEvent::Steered` 折叠）」与「唤醒休眠回合（无 `Steered` 事件，随总终态统一收尾）」。
    pub async fn submit_steer_with_held_state(
        &self,
        input: UserInput,
        urgent: bool,
    ) -> Result<(SubmitReceipt, bool), RuntimeError> {
        self.submit_inner(input, urgent).await
    }

    pub async fn respond(
        &self,
        id: RequestId,
        value: serde_json::Value,
    ) -> Result<(), RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        self.respond_for_generation(
            RuntimeGeneration(runtime_state_generation(state)),
            id,
            value,
        )
        .await
    }

    /// Respond to an exact runtime generation. Callers that surface a native
    /// request outside the runtime (for example `/live/permission`) must echo
    /// the generation they observed so a delayed response cannot be rebound to
    /// a later runtime generation that reused the same request id.
    pub async fn respond_for_generation(
        &self,
        generation: RuntimeGeneration,
        id: RequestId,
        value: serde_json::Value,
    ) -> Result<(), RuntimeError> {
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::Respond {
                generation: generation.0,
                id,
                value,
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn snapshot(&self) -> Result<Arc<SessionSnapshot>, RuntimeError> {
        Ok(self.snapshot_with_revision().await?.snapshot)
    }

    async fn snapshot_with_revision(&self) -> Result<RuntimeSnapshotReceipt, RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::Snapshot {
                generation: runtime_state_generation(state),
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    async fn cancel_inner(&self) -> Result<bool, RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::CancelWithTerminalCheck {
                generation: runtime_state_generation(state),
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn cancel(&self) -> Result<(), RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::Cancel {
                generation: runtime_state_generation(state),
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    /// 取消当前回合，并返回内核是否仍会向上游发射 `TurnFinished`（`Ok(false)` 表示运行时已处于空闲无在途回合）。
    pub async fn cancel_expecting_terminal(&self) -> Result<bool, RuntimeError> {
        self.cancel_inner().await
    }

    /// 取消当前运行中回合已排队但尚未并入模型的转向消息（steer）。
    pub async fn cancel_steer(
        &self,
        text: Option<String>,
        message_id: Option<String>,
    ) -> Result<(), RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::CancelSteer {
                generation: runtime_state_generation(state),
                text,
                message_id,
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn pause_goal(&self) -> Result<(), RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::PauseGoal {
                generation: runtime_state_generation(state),
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn set_mode(&self, mode: RuntimeMode) -> Result<(), RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::SetMode {
                generation: runtime_state_generation(state),
                mode,
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn context_stats(&self) -> Result<RuntimeContextStats, RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::ContextStats {
                generation: runtime_state_generation(state),
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    /// Explicit headless readiness policy. Interactive callers should let MCP
    /// connect in the background (`FIRST_TURN_SOFT_WAIT`) and observe new tools
    /// from the next turn. One-shot / CI may still wait up to `CONNECT_TIMEOUT`.
    pub async fn wait_mcp_ready(&self, timeout: std::time::Duration) -> Result<(), RuntimeError> {
        self.wait_mcp_ready_status(timeout).await.map(|_| ())
    }

    /// Status-preserving variant used by drivers that need to distinguish a
    /// caller-owned timeout from successful MCP catalog publication.
    pub async fn wait_mcp_ready_status(
        &self,
        timeout: std::time::Duration,
    ) -> Result<bool, RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::WaitMcpReady {
                generation: runtime_state_generation(state),
                timeout,
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn mcp_status(&self) -> Result<McpStatusSnapshot, RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::McpStatus {
                generation: runtime_state_generation(state),
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn mcp_tools(&self, server: String) -> Result<McpToolsSnapshot, RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::McpTools {
                generation: runtime_state_generation(state),
                server,
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    /// Remove every MCP tool from the model-facing catalog without reading
    /// mutable config, trust, or auth state. Security-reducing mutations must
    /// await this terminal before changing those inputs.
    pub async fn withdraw_mcp_tools(&self) -> Result<(), RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::WithdrawMcpTools {
                generation: runtime_state_generation(state),
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn queue_local_context(&self, input: LocalContextInput) -> Result<(), RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::QueueLocalContext {
                generation: runtime_state_generation(state),
                input,
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn reassemble_provider(
        &self,
        next: CodingAgentConfig,
    ) -> Result<RuntimeGeneration, RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::ReassembleProvider {
                generation: runtime_state_generation(state),
                next,
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    /// Queue a provider change for the next model round without stopping the
    /// in-flight turn. Returns the request timestamp used by the ops log.
    pub async fn swap_provider_for_next_round(
        &self,
        next: CodingAgentConfig,
        provider_name: String,
        model: String,
    ) -> Result<u64, RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::SwapProviderForNextRound {
                generation: runtime_state_generation(state),
                next,
                provider_name,
                model,
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn deactivate_provider(
        &self,
        reason: ProviderUnavailableReason,
    ) -> Result<RuntimeGeneration, RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::DeactivateProvider {
                generation: runtime_state_generation(state),
                reason,
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn reprepare(&self, input: ReprepareInput) -> Result<SessionChanged, RuntimeError> {
        self.reprepare_target(ReprepareTarget::Exact(input)).await
    }

    pub async fn fresh_session(&self) -> Result<SessionChanged, RuntimeError> {
        self.reprepare_target(ReprepareTarget::Fresh).await
    }

    pub async fn reload_capabilities(&self) -> Result<SessionChanged, RuntimeError> {
        self.reload_capabilities_with_plugin_skills(None).await
    }

    /// Reload the capability graph, optionally replacing the plugin skill
    /// directories captured at runtime startup. Drivers call this after plugin
    /// install/update/uninstall so the replacement generation sees current
    /// disk state rather than the stale startup snapshot.
    pub async fn reload_capabilities_with_plugin_skills(
        &self,
        plugin_skill_dirs: Option<Vec<(std::path::PathBuf, String)>>,
    ) -> Result<SessionChanged, RuntimeError> {
        self.withdraw_mcp_tools().await?;
        self.reprepare_target(ReprepareTarget::Reload {
            plugin_skill_dirs,
            refresh_config: None,
        })
        .await
    }

    /// Reload the capability graph while also refreshing hot-reloadable runtime
    /// settings (timeouts, `[subagent]`, `[tools.tool_output]`, `[web_search]`)
    /// from the latest persisted configuration without disturbing the active model.
    pub async fn reload_capabilities_with_config(
        &self,
        plugin_skill_dirs: Option<Vec<(std::path::PathBuf, String)>>,
        latest_config: jeikcode_config::config::Config,
    ) -> Result<SessionChanged, RuntimeError> {
        self.withdraw_mcp_tools().await?;
        self.reprepare_target(ReprepareTarget::Reload {
            plugin_skill_dirs,
            refresh_config: Some(Box::new(latest_config)),
        })
        .await
    }

    pub async fn resume_session(
        &self,
        id: impl Into<String>,
    ) -> Result<SessionChanged, RuntimeError> {
        self.reprepare_target(ReprepareTarget::Resume(id.into()))
            .await
    }

    /// Resume a session whose catalog cutover lease is already held by the driver.
    /// The same guard is validated and transferred into the replacement
    /// [`SessionBinding`], so legacy import and runtime ownership have no unlocked
    /// window between them.
    pub async fn resume_session_with_lease(
        &self,
        id: impl Into<String>,
        working_dir: std::path::PathBuf,
        lease: SessionLease,
    ) -> Result<SessionChanged, RuntimeError> {
        self.reprepare_target(ReprepareTarget::ResumeWithLease {
            id: id.into(),
            working_dir,
            lease,
        })
        .await
    }

    pub async fn change_directory(
        &self,
        directory: std::path::PathBuf,
    ) -> Result<SessionChanged, RuntimeError> {
        self.reprepare_target(ReprepareTarget::ChangeDirectory(directory))
            .await
    }

    pub async fn undo_to_prompt(&self, nth: Option<usize>) -> Result<UndoResult, RuntimeError> {
        let generation = self.status().generation;
        let original = self.snapshot_with_revision().await?;
        let undo = undo_snapshot_to_prompt(&original.undo_snapshot, nth)?;
        self.apply_undo(generation, original.revision, original.undo_snapshot, undo)
            .await
    }

    async fn apply_undo(
        &self,
        generation: u64,
        expected_revision: u64,
        original: Arc<SessionSnapshot>,
        undo: SnapshotUndoResult,
    ) -> Result<UndoResult, RuntimeError> {
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::ApplyUndo {
                generation,
                expected_revision,
                original,
                truncated: undo.snapshot,
                restored_prompt: undo.restored_prompt,
                target_n: undo.target_n,
                prompts_before: undo.prompts_before,
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn rewind_points(&self) -> Result<RewindCatalog, RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::RewindCatalog {
                generation: runtime_state_generation(state),
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn rewind(
        &self,
        turn_id: u64,
        scope: RewindScope,
    ) -> Result<RewindResult, RuntimeError> {
        let catalog = self.rewind_points().await?;
        self.rewind_from_catalog(catalog, turn_id, scope).await
    }

    /// Execute a choice made from a previously rendered catalog.
    ///
    /// Keeping the catalog's generation and conversation revision is
    /// intentional: a modal must not silently reinterpret an old turn id
    /// against a session selected while that modal was open.
    pub async fn rewind_from_catalog(
        &self,
        catalog: RewindCatalog,
        turn_id: u64,
        scope: RewindScope,
    ) -> Result<RewindResult, RuntimeError> {
        let point = catalog
            .points
            .iter()
            .find(|point| point.turn_id == turn_id)
            .cloned()
            .ok_or(RuntimeError::RewindPointUnavailable { turn_id })?;
        if scope.restores_code() {
            if let Some(reason) = catalog.code_unavailable {
                return Err(RuntimeError::CodeRewindUnavailable(reason));
            }
        }
        let original = self.snapshot_with_revision().await?;
        if original.revision != catalog.revision {
            return Err(RuntimeError::Busy);
        }
        let undo = if scope.restores_conversation() {
            Some(undo_snapshot_to_prompt(
                &original.undo_snapshot,
                Some(point.prompt_number),
            )?)
        } else {
            None
        };
        let (begin_done, begin_result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::BeginRewind {
                generation: catalog.generation.0,
                expected_revision: catalog.revision,
                point: point.clone(),
                restore_code: scope.restores_code(),
                target_snapshot: undo.as_ref().map(|undo| undo.snapshot.clone()),
                recovery_tx: self.tx.clone(),
                done: begin_done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        let mut transaction = begin_result
            .await
            .map_err(|_| RuntimeError::Unavailable)??;
        if scope == RewindScope::Code {
            let restored_files = transaction.receipt().restored_files().to_vec();
            let receipt = transaction.commit();
            self.finish_rewind(catalog.generation.0, receipt, RewindFinalization::Commit)
                .await?;
            return Ok(RewindResult {
                generation: catalog.generation,
                scope,
                point,
                snapshot: original.undo_snapshot,
                restored_prompt: None,
                restored_files,
            });
        }
        let undo = undo.expect("conversation rewind must have an undo plan");
        match self
            .apply_undo(
                catalog.generation.0,
                catalog.revision,
                original.undo_snapshot,
                undo,
            )
            .await
        {
            Ok(result) => {
                let receipt = transaction.commit();
                let restored_files = receipt.restored_files().to_vec();
                self.finish_rewind(result.generation.0, receipt, RewindFinalization::Commit)
                    .await?;
                Ok(RewindResult {
                    generation: result.generation,
                    scope,
                    point,
                    snapshot: result.snapshot,
                    restored_prompt: Some(result.restored_prompt),
                    restored_files,
                })
            }
            Err(error) => {
                let receipt = transaction.take_for_compensation();
                match self
                    .finish_rewind(
                        catalog.generation.0,
                        receipt,
                        RewindFinalization::Compensate,
                    )
                    .await
                {
                    Ok(()) => Err(error),
                    Err(compensation) => Err(RuntimeError::ReconfigureFailed(format!(
                        "{error}; rewind compensation failed: {compensation}"
                    ))),
                }
            }
        }
    }

    async fn finish_rewind(
        &self,
        generation: u64,
        receipt: RewindTransactionReceipt,
        outcome: RewindFinalization,
    ) -> Result<(), RuntimeError> {
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::FinishRewind {
                generation,
                receipt,
                outcome,
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn restore_snapshot(
        &self,
        snapshot: SessionSnapshot,
    ) -> Result<SessionChanged, RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::RestoreSnapshot {
                generation: runtime_state_generation(state),
                snapshot,
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn start_goal(&self, condition: impl Into<String>) -> Result<(), RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::StartGoal {
                generation: runtime_state_generation(state),
                condition: condition.into(),
                done,
                recovery_tx: self.tx.clone(),
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    pub async fn stop_goal(&self) -> Result<(), RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::StopGoal {
                generation: runtime_state_generation(state),
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    async fn reprepare_target(
        &self,
        target: ReprepareTarget,
    ) -> Result<SessionChanged, RuntimeError> {
        let state = self.state.load(Ordering::Acquire);
        let (done, result) = oneshot::channel();
        self.tx
            .send(CodingRuntimeControl::Reprepare {
                generation: runtime_state_generation(state),
                target,
                done,
            })
            .map_err(|_| RuntimeError::Unavailable)?;
        result.await.map_err(|_| RuntimeError::Unavailable)?
    }

    /// Stop the runtime. All concurrent callers observe the same terminal result.
    pub async fn shutdown(&self) -> Result<RuntimeExit, RuntimeUnavailable> {
        let mut terminal = self.terminal.clone();
        if let Some(exit) = *terminal.borrow() {
            return Ok(exit);
        }

        let state = self.state.load(Ordering::Acquire);
        let sent = self.tx.send(CodingRuntimeControl::Shutdown {
            generation: runtime_state_generation(state),
        });
        if sent.is_err() {
            if let Some(exit) = *terminal.borrow() {
                return Ok(exit);
            }
            return Err(RuntimeUnavailable);
        }

        loop {
            if let Some(exit) = *terminal.borrow() {
                return Ok(exit);
            }
            terminal.changed().await.map_err(|_| RuntimeUnavailable)?;
        }
    }

    async fn wait_for_terminal(&self) -> Result<RuntimeExit, RuntimeUnavailable> {
        let mut terminal = self.terminal.clone();
        loop {
            if let Some(exit) = *terminal.borrow() {
                return Ok(exit);
            }
            terminal.changed().await.map_err(|_| RuntimeUnavailable)?;
        }
    }
}

impl CodingRuntime {
    /// Build and start a native runtime. Startup errors are explicit; no inert handle is
    /// returned.
    pub async fn start(input: CodingRuntimeStart) -> Result<Self, RuntimeStartError> {
        Self::start_with_bootstrap(input, ProviderBootstrap::Required).await
    }

    pub async fn start_with_bootstrap(
        input: CodingRuntimeStart,
        bootstrap: ProviderBootstrap,
    ) -> Result<Self, RuntimeStartError> {
        Self::start_with_bootstrap_and_session_lease(input, bootstrap, None).await
    }

    /// Start while reusing a lease held across legacy import/ownership commit.
    /// The guard is validated against the prepared project bucket before reuse.
    pub async fn start_with_session_lease(
        input: CodingRuntimeStart,
        bootstrap: ProviderBootstrap,
        lease: SessionLease,
    ) -> Result<Self, RuntimeStartError> {
        Self::start_with_bootstrap_and_session_lease(input, bootstrap, Some(lease)).await
    }

    async fn start_with_bootstrap_and_session_lease(
        input: CodingRuntimeStart,
        bootstrap: ProviderBootstrap,
        session_lease: Option<SessionLease>,
    ) -> Result<Self, RuntimeStartError> {
        let CodingRuntimeStart {
            mut agent,
            prepare,
            provider_factory,
            plugin_hooks,
            image_preprocessor,
        } = input;
        if let Some(config) = agent.subagent_config.clone() {
            crate::provider_factory::install_subagent_tiers(
                provider_factory.clone(),
                &mut agent,
                config.as_ref(),
            );
        }
        let mut parts = prepare_with_plugin_hook_source_reusing_lease(
            &agent,
            prepare.clone(),
            plugin_hooks.as_ref(),
            session_lease,
            true,
            None,
        )
        .await
        .map_err(runtime_start_prepare_error)?;
        let session_id = parts.session.as_ref().map(|binding| binding.id.as_str());
        let session = parts.session.as_ref().map(|binding| RuntimeSessionInfo {
            id: binding.id.clone(),
            resumed: binding.resume.is_some(),
        });
        let (kernel_agent, unavailable_reason) = match bootstrap {
            ProviderBootstrap::Unavailable(reason) => (None, Some(reason)),
            ProviderBootstrap::Required | ProviderBootstrap::RecoverAuthentication => {
                match provider_factory.build(&agent, session_id) {
                    Ok(provider) => (
                        Some(
                            assemble(&mut parts, &agent, provider)
                                .map_err(RuntimeStartError::Assemble)?
                                .spawn(),
                        ),
                        None,
                    ),
                    Err(crate::ProviderBuildError::Authentication(_))
                        if bootstrap == ProviderBootstrap::RecoverAuthentication =>
                    {
                        (
                            None,
                            Some(ProviderUnavailableReason::AuthenticationRequired),
                        )
                    }
                    Err(crate::ProviderBuildError::SourceBuildGatewayUnsupported { .. })
                        if bootstrap == ProviderBootstrap::RecoverAuthentication =>
                    {
                        (None, Some(ProviderUnavailableReason::UnsupportedBuild))
                    }
                    Err(error) => return Err(RuntimeStartError::Provider(error)),
                }
            }
        };
        // Fresh sessions stay staged (not catalog-visible) until the first real
        // user Submit — OpenCode-style /new drafts must not litter the session list.
        // `publish_staged_session` is a no-op when nothing is staged.

        let (handle, controls) = coding_runtime_control_channel();
        let (raw_event_tx, _raw_events) = mpsc::unbounded_channel();
        let (swap_event_tx, mut swap_events) = mpsc::unbounded_channel();
        // 将 provider 热切换通道接到运行态事件转发循环，保证下一轮生效时的
        // `ModelSwitched` 事件能够准确送达订阅端，而不会被丢弃的通道吞掉。
        if let Some(swap) = parts.primary_provider_swap.as_ref() {
            swap.set_event_sender(swap_event_tx.clone());
        }
        let (tagged_event_tx, mut tagged_events) = mpsc::unbounded_channel();
        let adapter = spawn_runtime_owner_with_optional_agent(
            kernel_agent,
            controls,
            raw_event_tx,
            if unavailable_reason.is_some() {
                RuntimePhase::AwaitingProvider
            } else {
                RuntimePhase::Ready
            },
            unavailable_reason,
            true,
            Some(tagged_event_tx),
            Some(RuntimeResources {
                config: agent,
                prepare,
                provider_factory,
                plugin_hooks,
                parts,
                image_preprocessor,
            }),
            Some(swap_event_tx),
        );
        let KernelRuntimeAdapter {
            commands: kernel_commands,
            events: mut kernel_events,
            owner_tx,
            owner_task,
        } = adapter;
        let (event_tx, events) = mpsc::unbounded_channel();
        let task_handle = handle.clone();
        let task = tokio::spawn(async move {
            let _owner_lifetime = (kernel_commands, owner_tx);
            let mut sequence = 0u64;
            let mut raw_open = true;
            let mut swap_open = true;
            let mut kernel_open = true;
            let mut receiver_dropped = false;

            while raw_open || kernel_open {
                tokio::select! {
                    _ = event_tx.closed() => {
                        receiver_dropped = true;
                        break;
                    }
                    event = swap_events.recv(), if swap_open => match event {
                        Some(swap_event) => {
                            let envelope = SequencedRuntimeEvent {
                                generation: task_handle.status().generation,
                                sequence,
                                event: swap_event,
                            };
                            sequence = sequence.wrapping_add(1);
                            if event_tx.send(envelope).is_err() {
                                receiver_dropped = true;
                                break;
                            }
                        }
                        None => swap_open = false,
                    },
                    event = tagged_events.recv(), if raw_open => match event {
                        Some(tagged) => {
                            // A queued provider switch must be projected before ANY
                            // later event (raw or kernel) that may carry the next
                            // round's content. The kernel branch below drains too;
                            // raw/tagged events could otherwise win the select and
                            // emit `TextDelta(round-2)` before `ModelSwitched`.
                            while let Ok(swap_event) = swap_events.try_recv() {
                                let envelope = SequencedRuntimeEvent {
                                    generation: task_handle.status().generation,
                                    sequence,
                                    event: swap_event,
                                };
                                sequence = sequence.wrapping_add(1);
                                if event_tx.send(envelope).is_err() {
                                    receiver_dropped = true;
                                    break;
                                }
                            }
                            if receiver_dropped {
                                break;
                            }
                            let envelope = SequencedRuntimeEvent {
                                generation: tagged.generation,
                                sequence,
                                event: unwrap_runtime_event_for_display(tagged.event),
                            };
                            sequence = sequence.wrapping_add(1);
                            if event_tx.send(envelope).is_err() {
                                receiver_dropped = true;
                                break;
                            }
                        }
                        None => raw_open = false,
                    },
                    event = kernel_events.recv(), if kernel_open => match event {
                        Some(event) => {
                            // 先排空热切换通知，保证 `ModelSwitched` 一定先于新一轮的
                            // `AssistantMessage` / 首块内容到达投影器。
                            while let Ok(swap_event) = swap_events.try_recv() {
                                let envelope = SequencedRuntimeEvent {
                                    generation: task_handle.status().generation,
                                    sequence,
                                    event: swap_event,
                                };
                                sequence = sequence.wrapping_add(1);
                                if event_tx.send(envelope).is_err() {
                                    receiver_dropped = true;
                                    break;
                                }
                            }
                            if receiver_dropped {
                                break;
                            }
                            let envelope = SequencedRuntimeEvent {
                                generation: task_handle.status().generation,
                                sequence,
                                event: CodingRuntimeEvent::Agent(event),
                            };
                            sequence = sequence.wrapping_add(1);
                            if event_tx.send(envelope).is_err() {
                                receiver_dropped = true;
                                break;
                            }
                        }
                        None => kernel_open = false,
                    },
                }
            }

            let exit = if receiver_dropped {
                task_handle.shutdown().await.unwrap_or(RuntimeExit {
                    reason: RuntimeExitReason::OwnerStopped,
                    forced: true,
                })
            } else {
                task_handle
                    .wait_for_terminal()
                    .await
                    .unwrap_or(RuntimeExit {
                        reason: RuntimeExitReason::OwnerStopped,
                        forced: true,
                    })
            };
            let _ = owner_task.await;
            if !receiver_dropped {
                let _ = event_tx.send(SequencedRuntimeEvent {
                    generation: task_handle.status().generation,
                    sequence,
                    event: CodingRuntimeEvent::RuntimeStopped(exit),
                });
            }
            exit
        });

        Ok(Self {
            handle,
            events,
            task,
            session,
        })
    }
}

/// Public runtime lifecycle phase. The actor is the sole writer; handles only observe it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimePhase {
    Ready,
    InTurn,
    WaitingApproval,
    Reconfiguring,
    AwaitingProvider,
    ShuttingDown,
    Stopped,
    Failed,
}

/// Generation-bound lifecycle snapshot exposed by [`CodingRuntimeHandle::status`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeStatus {
    pub generation: u64,
    pub phase: RuntimePhase,
}

/// Why the runtime owner terminated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeExitReason {
    ShutdownRequested,
    OwnerStopped,
}

/// Stable terminal shared by all shutdown waiters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeExit {
    pub reason: RuntimeExitReason,
    /// The kernel task exceeded the bounded shutdown window and was aborted.
    pub forced: bool,
}

/// The runtime owner side of [`CodingRuntimeHandle`].
///
/// This type intentionally hides the Tokio receiver so ownership stays singular.
#[derive(Debug)]
pub struct CodingRuntimeControlReceiver {
    rx: mpsc::UnboundedReceiver<CodingRuntimeControl>,
    state: Arc<AtomicU64>,
    provider_unavailable_reason: Arc<AtomicU8>,
    held_sleeping: Arc<AtomicBool>,
    terminal_tx: watch::Sender<Option<RuntimeExit>>,
}

impl CodingRuntimeControlReceiver {
    pub async fn recv(&mut self) -> Option<CodingRuntimeControl> {
        self.rx.recv().await
    }
}

/// Internal control envelope consumed by the current runtime owner.
///
/// Drivers should use capability methods on [`CodingRuntimeHandle`].
#[doc(hidden)]
pub enum CodingRuntimeControl {
    Compact {
        generation: u64,
        focus: Option<String>,
    },
    Shutdown {
        generation: u64,
    },
    Submit {
        generation: u64,
        input: UserInput,
        urgent: bool,
        done: oneshot::Sender<Result<(SubmitReceipt, bool), RuntimeError>>,
    },
    Respond {
        generation: u64,
        id: RequestId,
        value: serde_json::Value,
        done: oneshot::Sender<Result<(), RuntimeError>>,
    },
    Snapshot {
        generation: u64,
        done: oneshot::Sender<Result<RuntimeSnapshotReceipt, RuntimeError>>,
    },
    Cancel {
        generation: u64,
        done: oneshot::Sender<Result<(), RuntimeError>>,
    },
    CancelWithTerminalCheck {
        generation: u64,
        done: oneshot::Sender<Result<bool, RuntimeError>>,
    },
    CancelSteer {
        generation: u64,
        text: Option<String>,
        message_id: Option<String>,
        done: oneshot::Sender<Result<(), RuntimeError>>,
    },
    PauseGoal {
        generation: u64,
        done: oneshot::Sender<Result<(), RuntimeError>>,
    },
    SetMode {
        generation: u64,
        mode: RuntimeMode,
        done: oneshot::Sender<Result<(), RuntimeError>>,
    },
    ContextStats {
        generation: u64,
        done: oneshot::Sender<Result<RuntimeContextStats, RuntimeError>>,
    },
    WaitMcpReady {
        generation: u64,
        timeout: std::time::Duration,
        done: oneshot::Sender<Result<bool, RuntimeError>>,
    },
    McpStatus {
        generation: u64,
        done: oneshot::Sender<Result<McpStatusSnapshot, RuntimeError>>,
    },
    McpTools {
        generation: u64,
        server: String,
        done: oneshot::Sender<Result<McpToolsSnapshot, RuntimeError>>,
    },
    WithdrawMcpTools {
        generation: u64,
        done: oneshot::Sender<Result<(), RuntimeError>>,
    },
    QueueLocalContext {
        generation: u64,
        input: LocalContextInput,
        done: oneshot::Sender<Result<(), RuntimeError>>,
    },
    ReassembleProvider {
        generation: u64,
        next: CodingAgentConfig,
        done: oneshot::Sender<Result<RuntimeGeneration, RuntimeError>>,
    },
    /// Runtime model switch: queue a provider for the next kernel round WITHOUT
    /// stopping the active turn. The conversation (and therefore the full
    /// context) is preserved; the new provider is used by the next
    /// `chat_stream` call.
    SwapProviderForNextRound {
        generation: u64,
        next: CodingAgentConfig,
        provider_name: String,
        model: String,
        done: oneshot::Sender<Result<u64, RuntimeError>>,
    },
    DeactivateProvider {
        generation: u64,
        reason: ProviderUnavailableReason,
        done: oneshot::Sender<Result<RuntimeGeneration, RuntimeError>>,
    },
    Reprepare {
        generation: u64,
        target: ReprepareTarget,
        done: oneshot::Sender<Result<SessionChanged, RuntimeError>>,
    },
    ApplyUndo {
        generation: u64,
        expected_revision: u64,
        original: Arc<SessionSnapshot>,
        truncated: SessionSnapshot,
        restored_prompt: String,
        target_n: usize,
        prompts_before: usize,
        done: oneshot::Sender<Result<UndoResult, RuntimeError>>,
    },
    RewindCatalog {
        generation: u64,
        done: oneshot::Sender<Result<RewindCatalog, RuntimeError>>,
    },
    BeginRewind {
        generation: u64,
        expected_revision: u64,
        point: RewindPoint,
        restore_code: bool,
        target_snapshot: Option<SessionSnapshot>,
        recovery_tx: mpsc::UnboundedSender<CodingRuntimeControl>,
        done: oneshot::Sender<Result<RewindTransactionGuard, RuntimeError>>,
    },
    FinishRewind {
        generation: u64,
        receipt: RewindTransactionReceipt,
        outcome: RewindFinalization,
        done: oneshot::Sender<Result<(), RuntimeError>>,
    },
    RestoreSnapshot {
        generation: u64,
        snapshot: SessionSnapshot,
        done: oneshot::Sender<Result<SessionChanged, RuntimeError>>,
    },
    StartGoal {
        generation: u64,
        condition: String,
        done: oneshot::Sender<Result<(), RuntimeError>>,
        /// Self-send channel so the owner loop can post an [`AdjustGoalRounds`] once
        /// the live per-plan round budget has been resolved off the loop.
        recovery_tx: mpsc::UnboundedSender<CodingRuntimeControl>,
    },
    /// Self-sent from a background task after goal start: applies the live per-plan
    /// round budget that was resolved off the owner loop, so goal start never blocks
    /// the loop on a quota round-trip. A no-op if the target goal is gone or a newer
    /// generation/controller has taken over.
    AdjustGoalRounds {
        generation: u64,
        controller_id: u64,
        max_rounds: u32,
    },
    StopGoal {
        generation: u64,
        done: oneshot::Sender<Result<(), RuntimeError>>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum RewindFinalization {
    Commit,
    Compensate,
    Recover,
}

#[doc(hidden)]
#[derive(Clone)]
pub enum ReprepareTarget {
    Exact(ReprepareInput),
    Reload {
        plugin_skill_dirs: Option<Vec<(std::path::PathBuf, String)>>,
        refresh_config: Option<Box<jeikcode_config::config::Config>>,
    },
    Fresh,
    Resume(String),
    ResumeWithLease {
        id: String,
        working_dir: std::path::PathBuf,
        lease: SessionLease,
    },
    ChangeDirectory(std::path::PathBuf),
}

/// Build the two ends of the stable runtime control channel.
#[doc(hidden)]
pub fn coding_runtime_control_channel() -> (CodingRuntimeHandle, CodingRuntimeControlReceiver) {
    let (tx, rx) = mpsc::unbounded_channel();
    let (terminal_tx, terminal) = watch::channel(None);
    // A standalone channel is immediately usable. The runtime owner overrides
    // this flag at spawn time when startup produced only a degraded placeholder.
    let state = Arc::new(AtomicU64::new(runtime_state(0, true)));
    let provider_unavailable_reason = Arc::new(AtomicU8::new(0));
    let held_sleeping = Arc::new(AtomicBool::new(false));
    let instance_id: Arc<str> = Arc::from(uuid::Uuid::new_v4().simple().to_string());
    (
        CodingRuntimeHandle {
            tx,
            state: Arc::clone(&state),
            provider_unavailable_reason: Arc::clone(&provider_unavailable_reason),
            held_sleeping: Arc::clone(&held_sleeping),
            terminal,
            instance_id,
        },
        CodingRuntimeControlReceiver {
            rx,
            state,
            provider_unavailable_reason,
            held_sleeping,
            terminal_tx,
        },
    )
}

fn encode_provider_unavailable_reason(reason: Option<ProviderUnavailableReason>) -> u8 {
    match reason {
        None => 0,
        Some(ProviderUnavailableReason::NotConfigured) => 1,
        Some(ProviderUnavailableReason::AuthenticationRequired) => 2,
        Some(ProviderUnavailableReason::UnsupportedBuild) => 3,
    }
}

fn decode_provider_unavailable_reason(value: u8) -> Option<ProviderUnavailableReason> {
    match value {
        1 => Some(ProviderUnavailableReason::NotConfigured),
        2 => Some(ProviderUnavailableReason::AuthenticationRequired),
        3 => Some(ProviderUnavailableReason::UnsupportedBuild),
        _ => None,
    }
}

const RUNTIME_PHASE_BITS: u64 = 3;

fn runtime_state(generation: u64, available: bool) -> u64 {
    runtime_phase_state(
        generation,
        if available {
            RuntimePhase::Ready
        } else {
            RuntimePhase::Failed
        },
    )
}

fn runtime_phase_state(generation: u64, phase: RuntimePhase) -> u64 {
    (generation << RUNTIME_PHASE_BITS) | phase_code(phase)
}

fn phase_code(phase: RuntimePhase) -> u64 {
    match phase {
        RuntimePhase::Ready => 0,
        RuntimePhase::InTurn => 1,
        RuntimePhase::WaitingApproval => 2,
        RuntimePhase::Reconfiguring => 3,
        RuntimePhase::ShuttingDown => 4,
        RuntimePhase::Stopped => 5,
        RuntimePhase::Failed => 6,
        RuntimePhase::AwaitingProvider => 7,
    }
}

fn runtime_status(state: u64) -> RuntimeStatus {
    let phase = match state & ((1 << RUNTIME_PHASE_BITS) - 1) {
        0 => RuntimePhase::Ready,
        1 => RuntimePhase::InTurn,
        2 => RuntimePhase::WaitingApproval,
        3 => RuntimePhase::Reconfiguring,
        4 => RuntimePhase::ShuttingDown,
        5 => RuntimePhase::Stopped,
        6 => RuntimePhase::Failed,
        _ => RuntimePhase::AwaitingProvider,
    };
    RuntimeStatus {
        generation: runtime_state_generation(state),
        phase,
    }
}

fn runtime_state_generation(state: u64) -> u64 {
    state >> RUNTIME_PHASE_BITS
}

fn runtime_state_available(state: u64) -> bool {
    matches!(
        runtime_status(state).phase,
        RuntimePhase::Ready | RuntimePhase::InTurn | RuntimePhase::WaitingApproval
    )
}

fn runtime_phase_accepts_command(phase: RuntimePhase, command: &DriverCommand) -> bool {
    match phase {
        RuntimePhase::Ready | RuntimePhase::InTurn | RuntimePhase::WaitingApproval => true,
        RuntimePhase::AwaitingProvider | RuntimePhase::Failed => matches!(
            command,
            DriverCommand::ReloadProvider(_)
                | DriverCommand::DeactivateProvider(_)
                | DriverCommand::Shutdown
        ),
        RuntimePhase::Reconfiguring | RuntimePhase::ShuttingDown => {
            matches!(command, DriverCommand::Shutdown)
        }
        RuntimePhase::Stopped => false,
    }
}

/// Internal kernel-facing owner adapter wrapped by [`CodingRuntime`].
pub struct KernelRuntimeAdapter {
    pub commands: mpsc::UnboundedSender<AgentCommand>,
    pub events: mpsc::UnboundedReceiver<AgentEvent>,
    owner_tx: mpsc::UnboundedSender<OwnerControl>,
    owner_task: tokio::task::JoinHandle<()>,
}

impl KernelRuntimeAdapter {
    /// Reject new native compaction controls while a coordinator rebuilds the
    /// underlying agent. Accepted controls from the prior generation terminate as
    /// interrupted rather than crossing into the replacement agent.
    pub async fn suspend_compaction(&self) -> Result<(), RuntimeUnavailable> {
        self.manage(|done| OwnerControl::SuspendCompaction { done })
            .await
    }

    /// Resume delivery of native compaction controls after a replacement agent
    /// has been installed successfully.
    pub async fn resume_compaction(&self) -> Result<(), RuntimeUnavailable> {
        self.manage(|done| OwnerControl::ResumeCompaction { done })
            .await
    }

    /// Stop the current agent and install an inert placeholder. Used before a
    /// session/provider rebuild whose prepare phase must run after persistence.
    pub async fn stop_agent(&self) -> Result<(), RuntimeUnavailable> {
        self.manage(|done| OwnerControl::Stop { done }).await
    }

    /// Atomically replace the current agent after shutting the previous one down.
    pub async fn replace_agent(&self, agent: AgentHandle) -> Result<(), RuntimeUnavailable> {
        self.manage(|done| OwnerControl::Replace { agent, done })
            .await
    }

    /// Stop the current agent and terminate the runtime owner.
    pub async fn shutdown(&self) -> Result<(), RuntimeUnavailable> {
        self.manage(|done| OwnerControl::Shutdown { done }).await
    }

    async fn manage(
        &self,
        build: impl FnOnce(oneshot::Sender<()>) -> OwnerControl,
    ) -> Result<(), RuntimeUnavailable> {
        let (done_tx, done_rx) = oneshot::channel();
        self.owner_tx
            .send(build(done_tx))
            .map_err(|_| RuntimeUnavailable)?;
        done_rx.await.map_err(|_| RuntimeUnavailable)
    }
}

enum OwnerControl {
    SuspendCompaction {
        done: oneshot::Sender<()>,
    },
    ResumeCompaction {
        done: oneshot::Sender<()>,
    },
    Stop {
        done: oneshot::Sender<()>,
    },
    Replace {
        agent: AgentHandle,
        done: oneshot::Sender<()>,
    },
    Shutdown {
        done: oneshot::Sender<()>,
    },
}

#[derive(Debug)]
struct ManualCompactionFlight {
    trigger: CompactTrigger,
    started: bool,
}

#[derive(Debug, Default)]
struct CompactionTracker {
    manual: VecDeque<ManualCompactionFlight>,
    non_manual_started: Option<CompactTrigger>,
}

impl CompactionTracker {
    fn is_active(&self) -> bool {
        !self.manual.is_empty() || self.non_manual_started.is_some()
    }

    fn accepted_manual(&mut self, trigger: CompactTrigger) {
        self.manual.push_back(ManualCompactionFlight {
            trigger,
            started: false,
        });
    }

    fn started(&mut self, trigger: &CompactTrigger) {
        match trigger {
            CompactTrigger::Manual { .. } => {
                if let Some(flight) = self
                    .manual
                    .iter_mut()
                    .find(|flight| !flight.started && flight.trigger == *trigger)
                {
                    flight.started = true;
                } else {
                    self.manual.push_back(ManualCompactionFlight {
                        trigger: trigger.clone(),
                        started: true,
                    });
                }
            }
            CompactTrigger::Auto { .. } | CompactTrigger::Overflow { .. } => {
                self.non_manual_started = Some(trigger.clone());
            }
        }
    }

    fn finished(&mut self, trigger: &CompactTrigger) {
        match trigger {
            CompactTrigger::Manual { .. } => {
                if let Some(index) = self
                    .manual
                    .iter()
                    .position(|flight| flight.trigger == *trigger)
                {
                    self.manual.remove(index);
                }
            }
            CompactTrigger::Auto { .. } | CompactTrigger::Overflow { .. } => {
                self.non_manual_started = None;
            }
        }
    }

    fn interrupt_all(
        &mut self,
        reason: CompactionInterruption,
        runtime_event_tx: &RuntimeEventEmitter,
    ) {
        for flight in self.manual.drain(..) {
            emit_compaction_interrupted(runtime_event_tx, flight.trigger, reason);
        }
        if let Some(trigger) = self.non_manual_started.take() {
            emit_compaction_interrupted(runtime_event_tx, trigger, reason);
        }
    }
}

/// Start the long-lived owner of the replaceable kernel agent.
///
/// The returned adapter receives every non-compaction kernel event. Native
/// compaction events go straight to `runtime_event_tx`, and controls received on
/// `controls` go straight to whichever kernel agent is current.
pub fn spawn_runtime_owner(
    initial: AgentHandle,
    controls: CodingRuntimeControlReceiver,
    runtime_event_tx: mpsc::UnboundedSender<CodingRuntimeEvent>,
    initial_agent_available: bool,
) -> KernelRuntimeAdapter {
    spawn_runtime_owner_with_protocol(
        initial,
        controls,
        runtime_event_tx,
        initial_agent_available,
        false,
        None,
        None,
    )
}

fn spawn_runtime_owner_with_protocol(
    initial: AgentHandle,
    controls: CodingRuntimeControlReceiver,
    runtime_event_tx: mpsc::UnboundedSender<CodingRuntimeEvent>,
    initial_agent_available: bool,
    native_protocol: bool,
    tagged_event_tx: Option<mpsc::UnboundedSender<GenerationTaggedRuntimeEvent>>,
    resources: Option<RuntimeResources>,
) -> KernelRuntimeAdapter {
    spawn_runtime_owner_with_optional_agent(
        Some(initial),
        controls,
        runtime_event_tx,
        if initial_agent_available {
            RuntimePhase::Ready
        } else {
            RuntimePhase::Failed
        },
        None,
        native_protocol,
        tagged_event_tx,
        resources,
        None,
    )
}

fn spawn_runtime_owner_with_optional_agent(
    initial: Option<AgentHandle>,
    mut controls: CodingRuntimeControlReceiver,
    runtime_event_tx: mpsc::UnboundedSender<CodingRuntimeEvent>,
    initial_phase: RuntimePhase,
    initial_unavailable_reason: Option<ProviderUnavailableReason>,
    native_protocol: bool,
    tagged_event_tx: Option<mpsc::UnboundedSender<GenerationTaggedRuntimeEvent>>,
    mut resources: Option<RuntimeResources>,
    swap_event_tx: Option<mpsc::UnboundedSender<CodingRuntimeEvent>>,
) -> KernelRuntimeAdapter {
    let (kernel_command_tx, mut kernel_command_rx) = mpsc::unbounded_channel();
    let (kernel_event_tx, kernel_event_rx) = mpsc::unbounded_channel();
    let (owner_tx, mut owner_rx) = mpsc::unbounded_channel();
    let (goal_eval_tx, mut goal_eval_rx) = mpsc::unbounded_channel::<EvalOutcome>();
    let (task_wakeup_tx, mut task_wakeup_rx) = mpsc::unbounded_channel::<()>();
    let (session_name_tx, mut session_name_rx) = mpsc::unbounded_channel::<SessionNameSuggestion>();
    let (next_prompt_tx, mut next_prompt_rx) =
        mpsc::unbounded_channel::<NextPromptSuggestionOutcome>();
    let mut generation = 0;
    let event_generation = Arc::new(AtomicU64::new(generation));
    let runtime_event_tx = RuntimeEventEmitter {
        raw: runtime_event_tx,
        tagged: tagged_event_tx,
        generation: Arc::clone(&event_generation),
    };
    controls.state.store(
        runtime_phase_state(generation, initial_phase),
        Ordering::Release,
    );
    controls.provider_unavailable_reason.store(
        encode_provider_unavailable_reason(initial_unavailable_reason),
        Ordering::Release,
    );

    let owner_task = tokio::spawn(async move {
        let mut agent = initial;
        let mut observed_tokens = None;
        let mut latest_snapshot: Option<Arc<SessionSnapshot>> = None;
        let mut controls_open = true;
        let mut compaction_suspended = false;
        let mut agent_available = matches!(initial_phase, RuntimePhase::Ready);
        let mut provider_unavailable_reason = initial_unavailable_reason;
        let mut compactions = CompactionTracker::default();
        let mut shutdown_was_handled = false;
        let mut forced_shutdown = false;
        let mut exit_reason = RuntimeExitReason::OwnerStopped;
        let mut conversation_revision = 0u64;
        let mut active_turn = None;
        let mut pending_requests = BTreeMap::new();
        let mut snapshot_waiters: Vec<RuntimeSnapshotWaiter> = Vec::new();
        let mut snapshot_in_flight = false;
        let mut terminal_reason = None;
        let mut queued_continuation_turns: usize = 0;
        // A cancel is not complete when the command is merely delivered. Keep the
        // runtime closed to new submits until the cancelled conversation snapshot
        // arrives, otherwise a prompt can be accepted as a steer and then cleared by
        // the kernel's cancel path.
        let mut cancel_pending = false;
        // 取消超时看门狗：避免 Cancel 路径因前置卡顿/钩子异常无限挂起，超时升级为有界强停并保留快照。
        let mut cancel_deadline: Option<tokio::time::Instant> = None;
        let mut last_coord_turn_live: Option<bool> = None;
        let mut turn_stats = RuntimeTurnStats::default();
        let mut output_accumulator = RuntimeOutputAccumulator::default();
        let mut turn_started_at: Option<std::time::Instant> = None;
        let mut turn_paused_since: Option<std::time::Instant> = None;
        let mut turn_paused_total = std::time::Duration::ZERO;
        let mut next_prompt_task: Option<tokio::task::JoinHandle<()>> = None;
        let mut pending_local_context = Vec::new();
        let mut next_controller_id = 0u64;
        let mut goal: Option<GoalState> = None;
        let mut held_turn = HeldTurnSlot::default();
        held_turn.bind_sleeping_flag(Arc::clone(&controls.held_sleeping));
        let mut active_turn_root_message_id: Option<String> = None;
        let mut pulse_scheduler_task: Option<tokio::task::JoinHandle<()>> = None;
        let mut next_turn_id = 0u64;
        let mut persistence_failure = None;
        bind_and_spawn_pulse_scheduler(&resources, &task_wakeup_tx, &mut pulse_scheduler_task);
        if agent_available {
            replay_pending_resume_prompt(
                &agent,
                resources.as_mut(),
                controls.state.as_ref(),
                generation,
                &mut next_turn_id,
                &mut active_turn,
                &mut turn_stats,
                &mut agent_available,
            );
        }
        if let Some(reason) = provider_unavailable_reason {
            let _ = runtime_event_tx.send(CodingRuntimeEvent::ProviderUnavailable {
                reason,
                forced: false,
            });
        }
        loop {
            let coord_turn_live = active_turn.is_some() || held_turn.is_some();
            if last_coord_turn_live != Some(coord_turn_live) {
                last_coord_turn_live = Some(coord_turn_live);
                if let Some(runtime) = resources.as_ref() {
                    runtime
                        .parts
                        .task_coordinator
                        .set_turn_active(coord_turn_live);
                }
            }
            tokio::select! {
                biased;
                _ = async {
                    tokio::time::sleep_until(cancel_deadline.unwrap()).await;
                }, if cancel_pending && cancel_deadline.is_some() => {
                    cancel_deadline = None;
                    cancel_pending = false;
                    queued_continuation_turns = 0;
                    if native_protocol {
                        fail_close_pending_requests(
                            &agent,
                            &mut pending_requests,
                            active_turn.is_some(),
                        );
                    }
                    let stop_report = stop_current_agent(
                        &mut agent,
                        &mut compactions,
                        &mut observed_tokens,
                        &runtime_event_tx,
                        CompactionInterruption::RuntimeUnavailable,
                        resources
                            .as_ref()
                            .and_then(|runtime| runtime.parts.snapshot_persistence_status()),
                    )
                    .await;
                    agent_available = false;
                    pending_requests.clear();
                    finish_stopped_native_turn(
                        &stop_report,
                        resources.as_ref(),
                        &mut active_turn,
                        &mut terminal_reason,
                        &mut turn_stats,
                        &mut conversation_revision,
                        &mut snapshot_waiters,
                        &runtime_event_tx,
                    );
                    if let Some(runtime) = resources.as_ref() {
                        runtime.parts.task_coordinator.set_turn_active(false);
                        let _ = runtime
                            .parts
                            .task_coordinator
                            .clear_held_turn_and_discard_pulses();
                    }
                    last_coord_turn_live = Some(false);
                    controls.state.store(
                        runtime_phase_state(generation, RuntimePhase::Failed),
                        Ordering::Release,
                    );
                }
                management = owner_rx.recv() => match management {
                    Some(OwnerControl::SuspendCompaction { done }) => {
                        if !compaction_suspended {
                            generation = generation.wrapping_add(1);
                            event_generation.store(generation, Ordering::Release);
                            compaction_suspended = true;
                            controls
                                .state
                                .store(
                                    runtime_phase_state(generation, RuntimePhase::Reconfiguring),
                                    Ordering::Release,
                                );
                        }
                        let _ = done.send(());
                    }
                    Some(OwnerControl::ResumeCompaction { done }) => {
                        compaction_suspended = false;
                        controls.state.store(
                            runtime_phase_state(
                                generation,
                                if agent_available {
                                    RuntimePhase::Ready
                                } else {
                                    RuntimePhase::Failed
                                },
                            ),
                            Ordering::Release,
                        );
                        let _ = done.send(());
                    }
                    Some(OwnerControl::Stop { done }) => {
                        if !compaction_suspended {
                            generation = generation.wrapping_add(1);
                            event_generation.store(generation, Ordering::Release);
                        }
                        compaction_suspended = true;
                        controls
                            .state
                            .store(
                                runtime_phase_state(generation, RuntimePhase::Reconfiguring),
                                Ordering::Release,
                            );
                        if native_protocol {
                            fail_close_pending_requests(
                                &agent,
                                &mut pending_requests,
                                active_turn.is_some(),
                            );
                        }
                        let stop_report = stop_current_agent(
                            &mut agent,
                            &mut compactions,
                            &mut observed_tokens,
                            &runtime_event_tx,
                            CompactionInterruption::RuntimeReconfigured,
                            resources
                                .as_ref()
                                .and_then(|runtime| runtime.parts.snapshot_persistence_status()),
                        )
                        .await;
                        if fail_close_after_stopped_persistence(
                            &stop_report,
                            &mut goal,
                            &mut held_turn,
                            &mut active_turn,
                            &mut terminal_reason,
                            &mut turn_stats,
                            &mut conversation_revision,
                            &mut snapshot_waiters,
                            &mut agent_available,
                            controls.state.as_ref(),
                            generation,
                            &runtime_event_tx,
                        )
                        .is_some()
                        {
                            persistence_failure = stop_report.persistence_failure.clone();
                        }
                        if active_turn.is_none() {
                            active_turn_root_message_id = None;
                        }
                        agent = None;
                        agent_available = false;
                        observed_tokens = None;
                        let _ = done.send(());
                    }
                    Some(OwnerControl::Replace { agent: replacement, done }) => {
                        if persistence_failure.is_some() {
                            agent = None;
                            agent_available = false;
                            controls.state.store(
                                runtime_phase_state(generation, RuntimePhase::Failed),
                                Ordering::Release,
                            );
                            let _ = done.send(());
                            continue;
                        }
                        let resume_after_replace = !compaction_suspended;
                        if resume_after_replace {
                            generation = generation.wrapping_add(1);
                            event_generation.store(generation, Ordering::Release);
                            compaction_suspended = true;
                            controls
                                .state
                                .store(
                                    runtime_phase_state(
                                        generation,
                                        RuntimePhase::Reconfiguring,
                                    ),
                                    Ordering::Release,
                                );
                        }
                        if native_protocol {
                            fail_close_pending_requests(
                                &agent,
                                &mut pending_requests,
                                active_turn.is_some(),
                            );
                        }
                        let stop_report = stop_current_agent(
                            &mut agent,
                            &mut compactions,
                            &mut observed_tokens,
                            &runtime_event_tx,
                            CompactionInterruption::RuntimeReconfigured,
                            resources
                                .as_ref()
                                .and_then(|runtime| runtime.parts.snapshot_persistence_status()),
                        )
                        .await;
                        if fail_close_after_stopped_persistence(
                            &stop_report,
                            &mut goal,
                            &mut held_turn,
                            &mut active_turn,
                            &mut terminal_reason,
                            &mut turn_stats,
                            &mut conversation_revision,
                            &mut snapshot_waiters,
                            &mut agent_available,
                            controls.state.as_ref(),
                            generation,
                            &runtime_event_tx,
                        )
                        .is_some()
                        {
                            if active_turn.is_none() {
                                active_turn_root_message_id = None;
                            }
                            persistence_failure = stop_report.persistence_failure.clone();
                            agent = None;
                            compaction_suspended = false;
                            observed_tokens = None;
                            let _ = done.send(());
                            continue;
                        }
                        if active_turn.is_none() {
                            active_turn_root_message_id = None;
                        }
                        agent = Some(replacement);
                        agent_available = true;
                        observed_tokens = None;
                        if resume_after_replace {
                            compaction_suspended = false;
                            controls
                                .state
                                .store(
                                    runtime_phase_state(generation, RuntimePhase::Ready),
                                    Ordering::Release,
                                );
                        }
                        let _ = done.send(());
                    }
                    Some(OwnerControl::Shutdown { done }) => {
                        if let Some(task) = pulse_scheduler_task.take() {
                            task.abort();
                        }
                        if !compaction_suspended {
                            generation = generation.wrapping_add(1);
                            event_generation.store(generation, Ordering::Release);
                        }
                        controls
                            .state
                            .store(
                                runtime_phase_state(generation, RuntimePhase::ShuttingDown),
                                Ordering::Release,
                            );
                        if native_protocol {
                            fail_close_pending_requests(
                                &agent,
                                &mut pending_requests,
                                active_turn.is_some(),
                            );
                        }
                        let stop_report = stop_current_agent(
                            &mut agent,
                            &mut compactions,
                            &mut observed_tokens,
                            &runtime_event_tx,
                            CompactionInterruption::RuntimeShutdown,
                            resources
                                .as_ref()
                                .and_then(|runtime| runtime.parts.snapshot_persistence_status()),
                        )
                        .await;
                        forced_shutdown = stop_report.forced;
                        if native_protocol {
                            finish_stopped_native_turn(
                                &stop_report,
                                resources.as_ref(),
                                &mut active_turn,
                                &mut terminal_reason,
                                &mut turn_stats,
                                &mut conversation_revision,
                                &mut snapshot_waiters,
                                &runtime_event_tx,
                            );
                        }
                        let _ = fail_close_after_stopped_persistence(
                            &stop_report,
                            &mut goal,
                            &mut held_turn,
                            &mut active_turn,
                            &mut terminal_reason,
                            &mut turn_stats,
                            &mut conversation_revision,
                            &mut snapshot_waiters,
                            &mut agent_available,
                            controls.state.as_ref(),
                            generation,
                            &runtime_event_tx,
                        );
                        interrupt_queued_controls(
                            &mut controls,
                            &runtime_event_tx,
                            CompactionInterruption::RuntimeShutdown,
                        );
                        let _ = done.send(());
                        shutdown_was_handled = true;
                        exit_reason = RuntimeExitReason::ShutdownRequested;
                        break;
                    }
                    None => break,
                },
                suggestion = session_name_rx.recv(), if native_protocol => {
                    // Keep the flight guard alive until after meta apply so a
                    // concurrent turn-end retry cannot observe a pre-write gap.
                    let Some((name_generation, maybe_name, _flight_guard)) = suggestion else {
                        continue;
                    };
                    let Some(name) = maybe_name else { continue };
                    if name_generation == generation {
                        let mut applied = false;
                        if let Some(runtime) = resources.as_mut() {
                            if let Some(binding) = runtime.parts.session.as_mut() {
                                let update_res = binding.manager.update_meta(&binding.id, |meta| {
                                    if !crate::session_title::should_accept_ai_name(
                                        meta.user_renamed,
                                        meta.ai_named,
                                    ) {
                                        return None;
                                    }
                                    let old_name = std::mem::replace(&mut meta.name, name.clone());
                                    meta.ai_named = true;
                                    // 自动命名属于助手侧活动，不得刷新侧栏活跃时间。
                                    Some(old_name)
                                });
                                applied = matches!(update_res, Ok(Some(_)));
                            }
                        }
                        if applied {
                            let _ = runtime_event_tx.send(
                                CodingRuntimeEvent::SessionNameSuggested { name },
                            );
                        }
                    }
                }
                suggestion = next_prompt_rx.recv(), if native_protocol => {
                    let Some(suggestion) = suggestion else { continue };
                    if suggestion.generation == generation
                        && suggestion.revision == conversation_revision
                        && active_turn.is_none()
                    {
                        let _ = runtime_event_tx.send(
                            CodingRuntimeEvent::NextPromptSuggested {
                                generation: RuntimeGeneration(suggestion.generation),
                                session_id: suggestion.session_id,
                                turn_id: suggestion.turn_id,
                                text: suggestion.text,
                            },
                        );
                    }
                }
                outcome = goal_eval_rx.recv(), if native_protocol => {
                    let Some(outcome) = outcome else { continue };
                    if outcome.generation != generation
                        || goal.as_ref().map(|state| state.id) != Some(outcome.controller_id)
                        || held_turn.is_none()
                    {
                        continue;
                    }
                    if let Some(usage) = outcome.usage {
                        if let Some(state) = goal.as_mut() {
                            state.tokens_used = state.tokens_used.saturating_add((usage.prompt + usage.completion) as u64);
                        }
                    }
                    let mut finish_reason = None;
                    let mut continuation = None;
                    // Only GoalResult::Met keeps the goal registered after the turn ends.
                    // All other finish_reason paths (e.g. evaluator Error) must still clear it.
                    let mut keep_goal_on_eval = false;
                    match outcome.result {
                        GoalResult::Met(verdict) => {
                            if let Some(state) = goal.as_mut() {
                                state.mark_satisfied(verdict);
                                let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(state.progress()));
                            }
                            finish_reason = Some(StopReason::Stopped);
                            keep_goal_on_eval = true;
                        }
                        GoalResult::NotMet(verdict) => {
                            if let Some(state) = goal.as_mut() {
                                state.round = state.round.saturating_add(1);
                                state.last_reason = Some(verdict.clone());
                                if let Some((_, _, snapshot, _)) = held_turn.as_ref() {
                                    state.update_progress_recap(summarize_for_goal(
                                        &snapshot.messages,
                                        Some(&verdict),
                                    ));
                                }
                                continuation =
                                    Some(goal_continuation_message(&verdict, &state.condition));
                                let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(state.progress()));
                            }
                        }
                        GoalResult::Error(error) => {
                            if let Some(state) = goal.as_mut() {
                                state.finish(
                                    GoalTerminal::Failed,
                                    format!("evaluator failed: {error}"),
                                );
                                let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(state.progress()));
                            }
                            finish_reason = Some(StopReason::ProviderError);
                            let _ = runtime_event_tx.send(CodingRuntimeEvent::ControllerWarning(format!("goal evaluator failed: {error}")));
                        }
                    }
                    if let Some(reason) = finish_reason {
                        if let Some((turn_id, _held_reason, snapshot, stats)) =
                            held_turn.take(&runtime_event_tx)
                        {
                            active_turn = None;
                            active_turn_root_message_id = None;
                            // GoalResult::Met keeps the goal registered (phase=Satisfied);
                            // other finish_reason paths (e.g. evaluator Error) still clear
                            // via keep_goal_on_eval=false.
                            if !keep_goal_on_eval {
                                goal = None;
                            }
                            let _ = runtime_event_tx.send(CodingRuntimeEvent::TurnFinished(TurnCompletion::Completed { turn_id, reason, snapshot, stats }));
                            controls.state.store(runtime_phase_state(generation, RuntimePhase::Ready), Ordering::Release);
                        }
                    } else if let Some(text) = continuation {
                        if send_agent_command(
                            &agent,
                            AgentCommand::SendSyntheticMessage {
                                text,
                                system_event: None,
                                turn_root_message_id: None,
                            },
                        ) {
                            held_turn.clear(&runtime_event_tx);
                            terminal_reason = None;
                            turn_stats = RuntimeTurnStats::default();
                        } else {
                            agent_available = false;
                            if let Some(mut state) = goal.take() {
                                state.cancel.cancel();
                                state.finish(
                                    GoalTerminal::Failed,
                                    "continuation dispatch failed",
                                );
                                let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(state.progress()));
                            }
                            let _ = runtime_event_tx.send(CodingRuntimeEvent::ControllerWarning(
                                "goal stopped: continuation dispatch failed".into(),
                            ));
                            if let Some((turn_id, _held_reason, snapshot, stats)) =
                                held_turn.take(&runtime_event_tx)
                            {
                                active_turn = None;
                                active_turn_root_message_id = None;
                                terminal_reason = None;
                                turn_stats = RuntimeTurnStats::default();
                                let _ = runtime_event_tx.send(CodingRuntimeEvent::TurnFinished(
                                    TurnCompletion::Completed {
                                        turn_id,
                                        reason: StopReason::ProviderError,
                                        snapshot,
                                        stats,
                                    },
                                ));
                            }
                            controls.state.store(runtime_phase_state(generation, RuntimePhase::Failed), Ordering::Release);
                        }
                    }
                }
                _ = task_wakeup_rx.recv(), if native_protocol => {
                    if let Some(coord) = resources
                        .as_ref()
                        .map(|runtime| Arc::clone(&runtime.parts.task_coordinator))
                    {
                        if held_turn.is_some() {
                            if coord.has_draining_exit_tasks() || coord.has_running_waitable() {
                                for _ in 0..3 {
                                    tokio::time::sleep(std::time::Duration::from_millis(15)).await;
                                    if !coord.has_draining_exit_tasks() {
                                        break;
                                    }
                                }
                            }
                            while task_wakeup_rx.try_recv().is_ok() {}
                            let drained = coord.clear_held_turn_and_drain();
                            if let Some(cmd) = build_system_events_command(
                                &drained,
                                active_turn_root_message_id.clone(),
                            ) {
                                if send_agent_command(&agent, cmd) {
                                    held_turn.clear(&runtime_event_tx);
                                    terminal_reason = None;
                                    turn_stats = RuntimeTurnStats::default();
                                } else {
                                    agent_available = false;
                                    if let Some((turn_id, _held_reason, snapshot, stats)) =
                                        held_turn.take(&runtime_event_tx)
                                    {
                                        active_turn = None;
                                        active_turn_root_message_id = None;
                                        let _ = runtime_event_tx.send(
                                            CodingRuntimeEvent::TurnFinished(
                                                TurnCompletion::Completed {
                                                    turn_id,
                                                    reason: StopReason::ProviderError,
                                                    snapshot,
                                                    stats,
                                                },
                                            ),
                                        );
                                    }
                                    controls.state.store(
                                        runtime_phase_state(generation, RuntimePhase::Failed),
                                        Ordering::Release,
                                    );
                                }
                            } else if !coord.has_running_waitable() && goal.is_none() {
                                if let Some((turn_id, reason, snapshot, stats)) =
                                    held_turn.take(&runtime_event_tx)
                                {
                                    active_turn = None;
                                    active_turn_root_message_id = None;
                                    let _ = runtime_event_tx.send(
                                        CodingRuntimeEvent::TurnFinished(
                                            TurnCompletion::Completed {
                                                turn_id,
                                                reason,
                                                snapshot,
                                                stats,
                                            },
                                        ),
                                    );
                                    controls.state.store(
                                        runtime_phase_state(generation, RuntimePhase::Ready),
                                        Ordering::Release,
                                    );
                                }
                            }
                        } else if active_turn.is_none() {
                            // Idle session wakeup: handoff user-input updates and offline
                            // background task events start a synthetic system-event turn.
                            if coord.has_draining_exit_tasks() {
                                for _ in 0..3 {
                                    tokio::time::sleep(std::time::Duration::from_millis(15)).await;
                                    if !coord.has_draining_exit_tasks() {
                                        break;
                                    }
                                }
                            }
                            while task_wakeup_rx.try_recv().is_ok() {}
                            let drained = coord.drain_pending_interrupts();
                            if !drained.is_empty() {
                                if active_turn_root_message_id.is_none() {
                                    active_turn_root_message_id = latest_snapshot.as_ref().and_then(|snapshot| {
                                        snapshot
                                            .messages
                                            .iter()
                                            .rev()
                                            .filter(|m| {
                                                matches!(m.role, Role::User)
                                                    && !m.synthetic
                                                    && m.system_event.is_none()
                                            })
                                            .find_map(|m| m.id.clone())
                                    });
                                }
                                if let Some(cmd) = build_system_events_command(
                                    &drained,
                                    active_turn_root_message_id.clone(),
                                ) {
                                    next_turn_id = next_turn_id.wrapping_add(1);
                                    let wake_turn_id = next_turn_id;
                                    if send_agent_command(&agent, cmd) {
                                        active_turn = Some(wake_turn_id);
                                        turn_stats = RuntimeTurnStats::default();
                                        terminal_reason = None;
                                        controls.state.store(
                                            runtime_phase_state(generation, RuntimePhase::InTurn),
                                            Ordering::Release,
                                        );
                                    } else {
                                        agent_available = false;
                                        active_turn = None;
                                        controls.state.store(
                                            runtime_phase_state(generation, RuntimePhase::Failed),
                                            Ordering::Release,
                                        );
                                    }
                                }
                            }
                        } else {
                            // Events already queued for an active turn are drained by the
                            // kernel at the next model boundary; just coalesce wakeups.
                            while task_wakeup_rx.try_recv().is_ok() {}
                        }
                    }
                }
                control = controls.recv(), if controls_open => match control {
                    Some(control)
                        if persistence_failure.is_some()
                            && !matches!(&control, CodingRuntimeControl::Shutdown { .. }) =>
                    {
                        reject_runtime_control(
                            control,
                            &runtime_event_tx,
                            CompactionInterruption::RuntimeUnavailable,
                        );
                    }
                    Some(CodingRuntimeControl::Compact { generation: request_generation, focus }) => {
                        let trigger = CompactTrigger::Manual { focus: focus.clone() };
                        if request_generation != generation || compaction_suspended {
                            emit_compaction_interrupted(
                                &runtime_event_tx,
                                trigger,
                                CompactionInterruption::RuntimeReconfigured,
                            );
                        } else if !agent_available {
                            emit_compaction_interrupted(
                                &runtime_event_tx,
                                trigger,
                                CompactionInterruption::RuntimeUnavailable,
                            );
                        } else if send_agent_command(&agent, AgentCommand::Compact { focus }) {
                            compactions.accepted_manual(trigger);
                        } else {
                            agent_available = false;
                            controls
                                .state
                                .store(
                                    runtime_phase_state(generation, RuntimePhase::Failed),
                                    Ordering::Release,
                                );
                            emit_compaction_interrupted(
                                &runtime_event_tx,
                                trigger,
                                CompactionInterruption::RuntimeUnavailable,
                            );
                        }
                    }
                    Some(CodingRuntimeControl::Submit {
                        generation: request_generation,
                        mut input,
                        urgent,
                        done,
                    }) => {
                        if !native_protocol || request_generation != generation {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        }
                        if !agent_available {
                            let error = provider_unavailable_reason
                                .map(RuntimeError::ProviderUnavailable)
                                .unwrap_or(RuntimeError::Unavailable);
                            let _ = done.send(Err(error));
                            continue;
                        }
                        if cancel_pending {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        // A persistent goal (paused at its round cap, OR already
                        // satisfied) re-engages on the next user message: resume it
                        // into Pursuing so the follow-up advances the goal and the
                        // badge shows `◎ <cond> · round 1` again rather than a stale
                        // "已达成". Only `/goal clear` (or a superseding `/goal`, or an
                        // error) removes it. Ended/Pursuing are untouched.
                        //
                        // Reuse the budget already derived at goal-START time (stored
                        // in state.max_rounds): the 5h rolling window can't meaningfully
                        // change between keypresses, and the extra network round-trip
                        // (~3 s) blocked the event loop.
                        // Decide whether/how to re-engage a persistent goal on this
                        // user message. PausedAtCap (not yet done) always continues its
                        // original condition. For a Satisfied (done) goal, ask the model
                        // whether the follow-up CONTINUES it, is a NEW goal, or is just
                        // chit-chat (NotAGoal → don't re-engage). `decision`: None = leave
                        // the goal as-is; Some(None) = resume keeping the condition;
                        // Some(Some(text)) = resume RE-TASKED to the new message.
                        let mut recovery_context = None;
                        let reengage_decision: Option<Option<String>> = match goal
                            .as_ref()
                            .map(|state| state.phase)
                        {
                            // PausedAtCap intentionally resumes even on an empty submit:
                            // it isn't done, so any nudge should let it keep going. The
                            // Satisfied arm below deliberately does NOT — a done goal must
                            // not be re-tasked by an empty message.
                            Some(GoalPhase::Paused | GoalPhase::PausedAtCap) => Some(None),
                            Some(GoalPhase::Satisfied) if input.text.trim().is_empty() => {
                                // Fast-path: an empty / whitespace-only submit obviously
                                // isn't a new goal — don't spend a classifier call (or
                                // block the loop) on it; leave the goal Satisfied.
                                None
                            }
                            Some(GoalPhase::Satisfied) => {
                                let condition =
                                    goal.as_ref().map(|s| s.condition.clone()).unwrap_or_default();
                                let cancel = goal.as_ref().map(|s| s.cancel.clone());
                                let provider = resources.as_ref().and_then(|runtime| {
                                    let session_id = runtime
                                        .parts
                                        .session
                                        .as_ref()
                                        .map(|binding| binding.id.as_str());
                                    build_goal_evaluator_provider(
                                        &runtime.provider_factory,
                                        &runtime.config,
                                        session_id,
                                    )
                                    .ok()
                                });
                                match (provider, cancel) {
                                    (Some(p), Some(c)) => {
                                        // Awaited inline, so bound it tightly (the classify
                                        // is a short reply); any timeout/failure resolves to
                                        // Continuation so a hiccup never drops the goal.
                                        let classified = tokio::time::timeout(
                                            std::time::Duration::from_secs(4),
                                            classify_followup(p, condition, input.text.clone(), c),
                                        )
                                        .await
                                        .unwrap_or(FollowupClass::Continuation);
                                        match classified {
                                            FollowupClass::Continuation => Some(None),
                                            FollowupClass::NewGoal => Some(Some(input.text.clone())),
                                            FollowupClass::NotAGoal => None,
                                        }
                                    }
                                    _ => Some(None),
                                }
                            }
                            _ => None,
                        };
                        if let Some(new_condition) = reengage_decision {
                            if let Some(state) = goal.as_mut() {
                                let was_user_paused = state.phase == GoalPhase::Paused;
                                // Recovery context belongs only to continuing the same
                                // goal. A substantive new condition is a retask and must
                                // not inherit progress/tool output from the old goal.
                                if new_condition.is_none() {
                                    recovery_context = state.recovery_context();
                                }
                                if let Some(condition) = new_condition {
                                    state.retask(condition);
                                }
                                if was_user_paused {
                                    state.resume_paused();
                                } else {
                                    let keep = state.max_rounds.unwrap_or(0);
                                    state.resume(keep);
                                }
                                let _ = runtime_event_tx
                                    .send(CodingRuntimeEvent::GoalChanged(state.progress()));
                            }
                        }
                        if let Some(task) = next_prompt_task.take() {
                            task.abort();
                        }
                        // The real-user submit boundary owns per-turn execution intent.
                        // Update before forwarding (including steer) so a newly received
                        // "do not compile/run scripts" instruction blocks later Bash calls
                        // from an already-active turn without waiting for another LLM round.
                        // Skip an empty-text submit (e.g. an image-only steer): it carries no
                        // new intent and must not clear a restriction the user set earlier in
                        // this turn.
                        let explicit_input_display = input.display_text.clone();
                        let raw_display_text = explicit_input_display
                            .clone()
                            .unwrap_or_else(|| input.text.clone());
                        if let Some(runtime) = resources.as_ref() {
                            if !raw_display_text.trim().is_empty() {
                                runtime
                                    .parts
                                    .turn_execution_policy
                                    .update_from_user_text(&raw_display_text);
                            }
                        }
                        // First real user message commits a staged fresh session to
                        // disk immediately (catalog-visible + provisional title from
                        // raw input). Wrap happens later in the kernel hooks; the
                        // title/seed never includes wrap boilerplate. Protocol
                        // `user` titles stay pinned via user_renamed.
                        let starting_new_turn = active_turn.is_none();
                        if starting_new_turn {
                            active_turn_root_message_id = input.id.clone();
                        }
                        let title_seed_text = raw_display_text.clone();
                        let mut is_fresh_staged_session = false;
                        if let Some(runtime) = resources.as_mut() {
                            let seed_input = (!title_seed_text.trim().is_empty())
                                .then_some(title_seed_text.as_str());
                            match runtime.parts.publish_staged_session_with_first_input(
                                seed_input,
                                input.id.as_deref(),
                            ) {
                                Ok(Some(name)) => {
                                    is_fresh_staged_session = true;
                                    let _ = runtime_event_tx.send(
                                        CodingRuntimeEvent::SessionTitleSeeded { name },
                                    );
                                }
                                Ok(None) => {}
                                Err(error) => {
                                    let _ = done.send(Err(RuntimeError::ReconfigureFailed(
                                        format!("failed to persist staged session: {error}"),
                                    )));
                                    continue;
                                }
                            }
                        }
                        // Kick AI naming as soon as the first turn starts — do not
                        // wait for the model reply. Per-session flight gate ensures
                        // /chat early spawn, live, and TUI never overlap.
                        let is_session_opening = is_fresh_staged_session
                            || resources.as_ref().is_some_and(|runtime| {
                                runtime.parts.session.as_ref().is_some_and(|binding| {
                                    binding
                                        .manager
                                        .read_meta(&binding.id)
                                        .map(|meta| {
                                            crate::session_title::should_accept_ai_name(
                                                meta.user_renamed,
                                                meta.ai_named,
                                            ) && (meta.turn_count == 0
                                                || jeikcode_capabilities::session::SessionMeta::name_needs_fallback(
                                                    &meta.name, &meta.id,
                                                ))
                                        })
                                        .unwrap_or(false)
                                })
                            });
                        if starting_new_turn && is_session_opening {
                            if let Some(conversation) = resources.as_ref().and_then(|runtime| {
                                user_prompt_title_conversation(
                                    runtime.config.working_dir.as_path(),
                                    &title_seed_text,
                                )
                            }) {
                                let _ = try_spawn_ai_session_title(
                                    &resources,
                                    &session_name_tx,
                                    generation,
                                    conversation,
                                );
                            }
                        }
                        let was_held_turn = held_turn.take(&runtime_event_tx).is_some();
                        let mut merged_context = recovery_context;
                        let mut context_system_event = None;
                        let mut extra_context_system_events: Vec<VisibleSystemEventInput> =
                            Vec::new();
                        if was_held_turn {
                            terminal_reason = None;
                            let mut drained = resources
                                .as_ref()
                                .map(|r| r.parts.task_coordinator.clear_held_turn_and_drain())
                                .unwrap_or_default();
                            if !drained
                                .iter()
                                .any(|ev| ev.event_kind == SystemEventKind::ProgressPulse)
                            {
                                if let Some(runtime) = resources.as_ref() {
                                    let due_tasks = runtime
                                        .parts
                                        .task_coordinator
                                        .claim_due_pulse_tasks();
                                    if !due_tasks.is_empty() {
                                        let pulses = sample_progress_pulse_events(
                                            &runtime.parts.task_coordinator,
                                            &runtime.parts.bash_runtime,
                                            due_tasks,
                                        )
                                        .await;
                                        drained.extend(pulses);
                                    }
                                }
                            }
                            merge_interrupts_into_user_context(
                                &drained,
                                &mut merged_context,
                                &mut context_system_event,
                                &mut extra_context_system_events,
                            );
                        } else if active_turn.is_none() {
                            if let Some(runtime) = resources.as_ref() {
                                if !runtime
                                    .parts
                                    .task_coordinator
                                    .has_pending_progress_pulse()
                                {
                                    let due_tasks = runtime
                                        .parts
                                        .task_coordinator
                                        .claim_due_pulse_tasks();
                                    if !due_tasks.is_empty() {
                                        let pulses = sample_progress_pulse_events(
                                            &runtime.parts.task_coordinator,
                                            &runtime.parts.bash_runtime,
                                            due_tasks,
                                        )
                                        .await;
                                        merge_interrupts_into_user_context(
                                            &pulses,
                                            &mut merged_context,
                                            &mut context_system_event,
                                            &mut extra_context_system_events,
                                        );
                                    }
                                }
                            }
                        }
                        if starting_new_turn && !was_held_turn {
                            if let Some(runtime) = resources.as_ref() {
                                if let Some((ledger_path, boot_id)) =
                                    runtime.parts.bash_runtime.task_ledger_binding()
                                {
                                    let _ =
                                        jeikcode_capabilities::session::reconcile_daemon_restart_at(
                                            &ledger_path,
                                            &boot_id,
                                        );
                                    if let Ok((closed, dropped)) =
                                        jeikcode_capabilities::session::take_pending_closures_at(
                                            &ledger_path,
                                        )
                                    {
                                        if !closed.is_empty() {
                                            let events = jeikcode_capabilities::session::format_closed_records_as_interrupt_events(
                                                &closed,
                                                dropped,
                                            );
                                            merge_interrupts_into_user_context(
                                                &events,
                                                &mut merged_context,
                                                &mut context_system_event,
                                                &mut extra_context_system_events,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        let is_steer = active_turn.is_some();
                        let receipt = if let Some(turn_id) = active_turn {
                            SubmitReceipt::Steered { generation, turn_id }
                        } else {
                            next_turn_id = next_turn_id.wrapping_add(1);
                            active_turn = Some(next_turn_id);
                            turn_stats = RuntimeTurnStats::default();
                            controls.state.store(
                                runtime_phase_state(generation, RuntimePhase::InTurn),
                                Ordering::Release,
                            );
                            SubmitReceipt::Started {
                                generation,
                                turn_id: next_turn_id,
                            }
                        };
                        if is_steer {
                            let supports_vision = resources
                                .as_ref()
                                .map(|r| r.config.supports_vision)
                                .unwrap_or(false);
                            if !supports_vision {
                                // 纯文本模型：直接剥离多模态图片的嵌入载荷，直接丢弃图片
                                input.images.clear();
                            }
                            // 无论来自哪种协议的 steer，统一包裹 <user-query> 与英文轻量提示词
                            if !crate::steer_prompt::is_steer_wrapped(&input.text) {
                                input.text = crate::steer_prompt::compose_steer_text(&input.text);
                            }
                        }
                        if !pending_local_context.is_empty() {
                            let prefix = pending_local_context.drain(..).collect::<Vec<_>>().join("\n\n");
                            input.text = if input.text.is_empty() {
                                prefix
                            } else {
                                format!("{prefix}\n\n{}", input.text)
                            };
                        }
                        // Vision (VL) preprocessing: when the turn carries images and a
                        // preprocessor is installed, rewrite `(text, images)` before the
                        // kernel turn — a non-vision model gets a VL text description with
                        // images cleared; a vision model passes through. Awaited HERE (turn
                        // already marked in-progress above, spinner showing) so the
                        // multi-second VL call never blocks the caller. `None` preprocessor
                        // (or empty images) is a no-op.
                        if !input.images.is_empty() {
                            if let Some(pp) =
                                resources.as_ref().and_then(|r| r.image_preprocessor.clone())
                            {
                                // Authoritative active-turn model / vision flag /
                                // session id come from the runtime's own resolved
                                // resources (updated on `/model` reassemble), not
                                // a re-read config default or a startup snapshot
                                // captured inside the preprocessor.
                                let (active_model, supports_vision) = resources
                                    .as_ref()
                                    .map(|r| (r.config.model.clone(), r.config.supports_vision))
                                    .unwrap_or_default();
                                let session_id = resources
                                    .as_ref()
                                    .and_then(|r| r.parts.session.as_ref())
                                    .map(|b| b.id.clone());
                                let (new_input, notice) = pp
                                    .preprocess(
                                        std::mem::take(&mut input.text),
                                        std::mem::take(&mut input.images),
                                        active_model,
                                        supports_vision,
                                        session_id,
                                    )
                                    .await;
                                // VL 预处理只换文本/图片，不得丢失调用方铸造的身份。
                                let message_id = input.id.take();
                                input = new_input;
                                input.id = message_id;
                                // Surface the outcome as a status line, emitted
                                // BEFORE SendMessage so it renders right under the
                                // user message, ahead of the assistant response.
                                match notice {
                                    Some(VisionNotice::Recognised { vl_model, char_count }) => {
                                        let _ = runtime_event_tx.send(
                                            CodingRuntimeEvent::VisionPreprocessSuccess {
                                                vl_model,
                                                char_count,
                                            },
                                        );
                                    }
                                    Some(VisionNotice::Failed { reason }) => {
                                        let _ = runtime_event_tx.send(
                                            CodingRuntimeEvent::VisionPreprocessFailed { reason },
                                        );
                                    }
                                    None => {}
                                }
                            }
                        }
                        if is_steer && !was_held_turn {
                            if let Some(runtime) = resources.as_ref() {
                                if urgent {
                                    runtime.parts.bash_runtime.early_promote_foreground();
                                }
                                if !runtime
                                    .parts
                                    .task_coordinator
                                    .has_pending_progress_pulse()
                                {
                                    let due_tasks = runtime
                                        .parts
                                        .task_coordinator
                                        .claim_due_pulse_tasks();
                                    if !due_tasks.is_empty() {
                                        let pulses = sample_progress_pulse_events(
                                            &runtime.parts.task_coordinator,
                                            &runtime.parts.bash_runtime,
                                            due_tasks,
                                        )
                                        .await;
                                        if !pulses.is_empty() {
                                            runtime
                                                .parts
                                                .task_coordinator
                                                .push_interrupts_for_active_turn(pulses)
                                                .await;
                                        }
                                    }
                                }
                            }
                        }
                        let command = if urgent && is_steer && !was_held_turn {
                            AgentCommand::UrgentSteer {
                                text: input.text,
                                images: input.images,
                                message_id: input.id,
                                display_text: Some(raw_display_text),
                                turn_root_message_id: active_turn_root_message_id.clone(),
                            }
                        } else if was_held_turn
                            || is_steer
                            || context_system_event.is_some()
                            || !extra_context_system_events.is_empty()
                            || explicit_input_display.is_some()
                            || input.text != raw_display_text
                        {
                            AgentCommand::SendUserPrompt {
                                text: input.text,
                                images: input.images,
                                message_id: input.id,
                                context: merged_context.take(),
                                context_system_event,
                                extra_context_system_events,
                                display_text: Some(raw_display_text),
                                is_steer,
                                turn_root_message_id: active_turn_root_message_id.clone(),
                            }
                        } else {
                            match (merged_context.take(), input.id.clone()) {
                                (Some(context), message_id) => {
                                    AgentCommand::SendMessageWithContext {
                                        text: input.text,
                                        images: input.images,
                                        context,
                                        message_id,
                                    }
                                }
                                // 身份契约：调用方给了 id 就用增量变体，内核原样落盘。
                                (None, Some(message_id)) => AgentCommand::SendMessageWithId {
                                    text: input.text,
                                    images: input.images,
                                    message_id,
                                },
                                (None, None) => AgentCommand::SendMessage {
                                    text: input.text,
                                    images: input.images,
                                },
                            }
                        };
                        if send_agent_command(&agent, command) {
                            if is_steer
                                && !was_held_turn
                                && (terminal_reason.is_some() || snapshot_in_flight)
                            {
                                queued_continuation_turns =
                                    queued_continuation_turns.saturating_add(1);
                            }
                            let _ = done.send(Ok((receipt, was_held_turn)));
                        } else {
                            agent_available = false;
                            active_turn = None;
                            active_turn_root_message_id = None;
                            controls.state.store(
                                runtime_phase_state(generation, RuntimePhase::Failed),
                                Ordering::Release,
                            );
                            let _ = done.send(Err(RuntimeError::DeliveryFailed));
                        }
                    }
                    Some(CodingRuntimeControl::Respond {
                        generation: request_generation,
                        id,
                        value,
                        done,
                    }) => {
                        if !native_protocol || request_generation != generation || !agent_available {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                        } else if pending_requests.remove(&id).is_none() {
                            let _ = done.send(Err(RuntimeError::StaleRequest { id }));
                        } else if !send_agent_command(&agent, AgentCommand::Respond { id, value }) {
                            agent_available = false;
                            controls.state.store(
                                runtime_phase_state(generation, RuntimePhase::Failed),
                                Ordering::Release,
                            );
                            let _ = done.send(Err(RuntimeError::DeliveryFailed));
                        } else {
                            if let Some(runtime) = resources.as_ref() {
                                if let Some(binding) = runtime.parts.session.as_ref() {
                                    binding.manager.clear_pending_permission(&binding.id);
                                }
                            }
                            if pending_requests.is_empty() {
                                if let Some(since) = turn_paused_since.take() {
                                    turn_paused_total =
                                        turn_paused_total.saturating_add(since.elapsed());
                                }
                                if let Some(hook) =
                                    resources.as_ref().and_then(|r| r.parts.snapshot_hook())
                                {
                                    hook.resume_turn_clock();
                                }
                                controls.state.store(
                                    runtime_phase_state(generation, RuntimePhase::InTurn),
                                    Ordering::Release,
                                );
                            }
                            let _ = done.send(Ok(()));
                        }
                    }
                    Some(CodingRuntimeControl::Snapshot {
                        generation: request_generation,
                        done,
                    }) => {
                        if !native_protocol || request_generation != generation || !agent_available {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                        } else {
                            snapshot_waiters.push(done);
                            if active_turn.is_none() && !snapshot_in_flight {
                                if send_agent_command(&agent, AgentCommand::Snapshot) {
                                    snapshot_in_flight = true;
                                } else {
                                    agent_available = false;
                                    let error = RuntimeError::DeliveryFailed;
                                    for waiter in snapshot_waiters.drain(..) {
                                        let _ = waiter.send(Err(error.clone()));
                                    }
                                    controls.state.store(
                                        runtime_phase_state(generation, RuntimePhase::Failed),
                                        Ordering::Release,
                                    );
                                }
                            }
                        }
                    }
                    Some(CodingRuntimeControl::RewindCatalog {
                        generation: request_generation,
                        done,
                    }) => {
                        if request_generation != generation
                            || active_turn.is_some()
                            || compaction_suspended
                            || compactions.is_active()
                        {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        let Some(runtime) = resources.as_ref() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        let Some(hook) = runtime.parts.snapshot_hook() else {
                            let _ = done.send(Ok(RewindCatalog {
                                generation: RuntimeGeneration(generation),
                                revision: conversation_revision,
                                points: Vec::new(),
                                code_unavailable: Some(
                                    "rewind requires a persistent session".into(),
                                ),
                            }));
                            continue;
                        };
                        if let Some(reason) = hook.rewind_transaction_unavailable() {
                            let _ = done.send(Err(RuntimeError::ReconfigureFailed(reason)));
                            continue;
                        }
                        let _ = done.send(Ok(RewindCatalog {
                            generation: RuntimeGeneration(generation),
                            revision: conversation_revision,
                            points: hook.rewind_points(),
                            code_unavailable: hook.code_rewind_unavailable(),
                        }));
                    }
                    Some(CodingRuntimeControl::BeginRewind {
                        generation: request_generation,
                        expected_revision,
                        point,
                        restore_code,
                        target_snapshot,
                        recovery_tx,
                        done,
                    }) => {
                        if request_generation != generation
                            || expected_revision != conversation_revision
                            || active_turn.is_some()
                            || compaction_suspended
                            || compactions.is_active()
                        {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        let Some(runtime) = resources.as_ref() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        let Some(hook) = runtime.parts.snapshot_hook() else {
                            let _ = done.send(Err(RuntimeError::CodeRewindUnavailable(
                                "rewind requires a persistent session".into(),
                            )));
                            continue;
                        };
                        if !hook
                            .rewind_points()
                            .iter()
                            .any(|candidate| candidate == &point)
                        {
                            let _ = done.send(Err(RuntimeError::RewindPointUnavailable {
                                turn_id: point.turn_id,
                            }));
                            continue;
                        }
                        if let Some(task) = next_prompt_task.take() {
                            task.abort();
                        }
                        controls.state.store(
                            runtime_phase_state(generation, RuntimePhase::Reconfiguring),
                            Ordering::Release,
                        );
                        let hook = Arc::clone(&hook);
                        let point = point.clone();
                        let receipt = match tokio::task::spawn_blocking(move || {
                            hook.begin_rewind(&point, restore_code, target_snapshot)
                        })
                        .await
                        {
                            Ok(Ok(receipt)) => receipt,
                            Ok(Err(error)) => {
                                let compensation_failed = matches!(
                                    &error,
                                    jeikcode_capabilities::session::WorkspaceCheckpointError::Compensation { .. }
                                );
                                if compensation_failed {
                                    controls.state.store(
                                        runtime_phase_state(generation, RuntimePhase::Failed),
                                        Ordering::Release,
                                    );
                                    agent_available = false;
                                    let _ = send_agent_command(&agent, AgentCommand::Shutdown);
                                    agent = None;
                                } else {
                                    controls.state.store(
                                        runtime_phase_state(generation, RuntimePhase::Ready),
                                        Ordering::Release,
                                    );
                                }
                                let error = if restore_code {
                                    RuntimeError::CodeRewindUnavailable(error.to_string())
                                } else {
                                    RuntimeError::ReconfigureFailed(format!(
                                        "rewind checkpoint update failed: {error}"
                                    ))
                                };
                                let _ = done.send(Err(error));
                                continue;
                            }
                            Err(error) => {
                                // A panicked blocking transaction may have
                                // mutated the worktree or ledger after writing
                                // its recovery journal. Do not claim Ready.
                                controls.state.store(
                                    runtime_phase_state(generation, RuntimePhase::Failed),
                                    Ordering::Release,
                                );
                                agent_available = false;
                                let _ = send_agent_command(&agent, AgentCommand::Shutdown);
                                agent = None;
                                let _ = done.send(Err(RuntimeError::CodeRewindUnavailable(
                                    format!("rewind checkpoint task failed: {error}"),
                                )));
                                continue;
                            }
                        };
                        // The guard is installed before crossing the oneshot
                        // boundary. If the receiver disappears before polling
                        // the delivered value, dropping the channel payload
                        // still queues Recover back to this owner.
                        let transaction =
                            RewindTransactionGuard::new(recovery_tx, generation, receipt);
                        let _ = done.send(Ok(transaction));
                    }
                    Some(CodingRuntimeControl::FinishRewind {
                        generation: request_generation,
                        receipt,
                        outcome,
                        done,
                    }) => {
                        if outcome != RewindFinalization::Recover
                            && request_generation != generation
                        {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        let Some(runtime) = resources.as_ref() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        let Some(hook) = runtime.parts.snapshot_hook() else {
                            controls.state.store(
                                runtime_phase_state(generation, RuntimePhase::Failed),
                                Ordering::Release,
                            );
                            agent_available = false;
                            let _ = send_agent_command(&agent, AgentCommand::Shutdown);
                            agent = None;
                            let _ = done.send(Err(RuntimeError::CodeRewindUnavailable(
                                "rewind finalization lost its session checkpoint".into(),
                            )));
                            continue;
                        };
                        let result = tokio::task::spawn_blocking(move || match outcome {
                            RewindFinalization::Commit => hook.commit_rewind(receipt),
                            RewindFinalization::Compensate => hook.compensate_rewind(receipt),
                            RewindFinalization::Recover => hook.recover_rewind(receipt),
                        })
                        .await;
                        if outcome == RewindFinalization::Commit && matches!(&result, Ok(Ok(()))) {
                            if let Some(binding) = runtime.parts.session.as_ref() {
                                if let Ok(snap) = binding.manager.load_snapshot(&binding.id) {
                                    jeikcode_capabilities::compaction::invalidate_active_precompute_for_session(
                                        &binding.id,
                                        &snap.messages,
                                    );
                                    if let Ok(pre_path) = binding.manager.precompact_path(&binding.id) {
                                        let arch = binding.manager.artifacts_dir(&binding.id).ok();
                                        jeikcode_capabilities::compaction::invalidate_precompute_sidecar_if_stale_at(
                                            &pre_path,
                                            arch.as_deref(),
                                            &snap.messages,
                                        );
                                    }
                                }
                            }
                        }
                        let failure = match result {
                            Ok(Ok(())) => None,
                            Ok(Err(error)) => Some(format!(
                                "rewind {} failed: {error}",
                                match outcome {
                                    RewindFinalization::Commit => "commit",
                                    RewindFinalization::Compensate => "compensation",
                                    RewindFinalization::Recover => "recovery",
                                }
                            )),
                            Err(error) => Some(format!(
                                "rewind {} task failed: {error}",
                                match outcome {
                                    RewindFinalization::Commit => "commit",
                                    RewindFinalization::Compensate => "compensation",
                                    RewindFinalization::Recover => "recovery",
                                }
                            )),
                        };
                        if let Some(message) = failure {
                            // The durable journal remains authoritative and will
                            // retry recovery on the next session open. This
                            // runtime must stop accepting work because its
                            // in-memory conversation/worktree relationship is
                            // no longer proven consistent.
                            controls.state.store(
                                runtime_phase_state(generation, RuntimePhase::Failed),
                                Ordering::Release,
                            );
                            agent_available = false;
                            let _ = send_agent_command(&agent, AgentCommand::Shutdown);
                            agent = None;
                            let _ = done.send(Err(RuntimeError::ReconfigureFailed(message)));
                            continue;
                        }
                        if controls.state.load(Ordering::Acquire)
                            == runtime_phase_state(generation, RuntimePhase::Reconfiguring)
                        {
                            controls.state.store(
                                runtime_phase_state(generation, RuntimePhase::Ready),
                                Ordering::Release,
                            );
                        }
                        let _ = done.send(Ok(()));
                    }
                    Some(CodingRuntimeControl::CancelSteer {
                        generation: request_generation,
                        text,
                        message_id,
                        done,
                    }) => {
                        if !native_protocol || request_generation != generation || !agent_available {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                        } else {
                            let _ = send_agent_command(
                                &agent,
                                AgentCommand::CancelSteer { text, message_id },
                            );
                            let _ = done.send(Ok(()));
                        }
                    }
                    Some(CodingRuntimeControl::Cancel {
                        generation: request_generation,
                        done,
                    }) => {
                        let outcome = execute_runtime_cancel(
                            &resources,
                            native_protocol,
                            request_generation,
                            generation,
                            &mut agent_available,
                            &mut held_turn,
                            &mut active_turn,
                            &mut active_turn_root_message_id,
                            &mut cancel_pending,
                            &mut cancel_deadline,
                            &mut snapshot_in_flight,
                            &mut queued_continuation_turns,
                            &mut goal,
                            &mut pending_requests,
                            &agent,
                            controls.state.as_ref(),
                            &runtime_event_tx,
                        );
                        let _ = done.send(outcome.map(|_| ()));
                    }
                    Some(CodingRuntimeControl::CancelWithTerminalCheck {
                        generation: request_generation,
                        done,
                    }) => {
                        let outcome = execute_runtime_cancel(
                            &resources,
                            native_protocol,
                            request_generation,
                            generation,
                            &mut agent_available,
                            &mut held_turn,
                            &mut active_turn,
                            &mut active_turn_root_message_id,
                            &mut cancel_pending,
                            &mut cancel_deadline,
                            &mut snapshot_in_flight,
                            &mut queued_continuation_turns,
                            &mut goal,
                            &mut pending_requests,
                            &agent,
                            controls.state.as_ref(),
                            &runtime_event_tx,
                        );
                        let _ = done.send(outcome);
                    }
                    Some(CodingRuntimeControl::PauseGoal {
                        generation: request_generation,
                        done,
                    }) => {
                        if !native_protocol || request_generation != generation || !agent_available {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        }
                        let Some(state) = goal.as_mut() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        state.pause("paused by user; continue the conversation to resume");
                        let _ = runtime_event_tx
                            .send(CodingRuntimeEvent::GoalChanged(state.progress()));

                        if let Some((turn_id, _, snapshot, stats)) =
                            held_turn.take(&runtime_event_tx)
                        {
                            if let Some(runtime) = resources.as_ref() {
                                runtime
                                    .parts
                                    .task_coordinator
                                    .clear_held_turn_and_discard_pulses();
                                runtime.parts.task_coordinator.set_turn_active(false);
                            }
                            active_turn = None;
                            active_turn_root_message_id = None;
                            cancel_pending = false;
                            cancel_deadline = None;
                            let _ = runtime_event_tx.send(CodingRuntimeEvent::TurnFinished(
                                TurnCompletion::Completed {
                                    turn_id,
                                    reason: StopReason::Cancelled,
                                    snapshot,
                                    stats,
                                },
                            ));
                            controls.state.store(
                                runtime_phase_state(generation, RuntimePhase::Ready),
                                Ordering::Release,
                            );
                            let _ = done.send(Ok(()));
                        } else if active_turn.is_none() {
                            cancel_pending = false;
                            let _ = done.send(Ok(()));
                        } else {
                            for id in pending_requests.keys().copied() {
                                let _ = send_agent_command(&agent, AgentCommand::Respond {
                                    id,
                                    value: serde_json::Value::Null,
                                });
                            }
                            pending_requests.clear();
                            if request_cancel_snapshot(&agent) {
                                cancel_pending = true;
                                cancel_deadline = Some(
                                    tokio::time::Instant::now()
                                        + std::time::Duration::from_secs(4),
                                );
                                snapshot_in_flight = true;
                                controls.state.store(
                                    runtime_phase_state(generation, RuntimePhase::InTurn),
                                    Ordering::Release,
                                );
                                let _ = done.send(Ok(()));
                            } else {
                                if let Some(mut state) = goal.take() {
                                    state.finish(
                                        GoalTerminal::Failed,
                                        "pause failed: cancel delivery failed",
                                    );
                                    let _ = runtime_event_tx.send(
                                        CodingRuntimeEvent::GoalChanged(state.progress()),
                                    );
                                }
                                agent_available = false;
                                controls.state.store(
                                    runtime_phase_state(generation, RuntimePhase::Failed),
                                    Ordering::Release,
                                );
                                let _ = done.send(Err(RuntimeError::DeliveryFailed));
                            }
                        }
                    }
                    Some(CodingRuntimeControl::SetMode {
                        generation: request_generation,
                        mode,
                        done,
                    }) => {
                        let Some(runtime) = resources.as_ref() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        if request_generation != generation || compaction_suspended {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        runtime.parts.plan_mode.store(
                            matches!(mode, RuntimeMode::Plan),
                            Ordering::Release,
                        );
                        runtime.parts.bypass_mode.store(
                            matches!(mode, RuntimeMode::Auto),
                            Ordering::Release,
                        );
                        runtime.parts.accept_edits.store(
                            matches!(mode, RuntimeMode::AcceptEdits),
                            Ordering::Release,
                        );
                        // Switching to Auto mid-turn must release already-parked
                        // tool approvals immediately; waiting until the next user
                        // message leaves the current turn stuck on a permission
                        // card. request_user_input stays parked.
                        if matches!(mode, RuntimeMode::Auto) && agent_available {
                            let approval_ids: Vec<RequestId> = pending_requests
                                .iter()
                                .filter(|(_, kind)| kind.as_str() == APPROVAL_KIND)
                                .map(|(id, _)| *id)
                                .collect();
                            if !approval_ids.is_empty() {
                                let value = serde_json::to_value(ApprovalResponse::allow())
                                    .unwrap_or(serde_json::Value::Null);
                                for id in approval_ids {
                                    pending_requests.remove(&id);
                                    let _ = send_agent_command(
                                        &agent,
                                        AgentCommand::Respond {
                                            id,
                                            value: value.clone(),
                                        },
                                    );
                                }
                                if pending_requests.is_empty() && active_turn.is_some() {
                                    controls.state.store(
                                        runtime_phase_state(generation, RuntimePhase::InTurn),
                                        Ordering::Release,
                                    );
                                }
                            }
                        }
                        let _ = runtime_event_tx.send(CodingRuntimeEvent::ModeChanged { mode });
                        let _ = done.send(Ok(()));
                    }
                    Some(CodingRuntimeControl::ContextStats {
                        generation: request_generation,
                        done,
                    }) => {
                        let Some(runtime) = resources.as_ref() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        if request_generation != generation {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        let used_tokens = observed_tokens
                            .unwrap_or_default()
                            .min(u32::MAX as usize) as u32;
                        let stats = crate::context::compute_runtime_context_stats(
                            &runtime.parts,
                            &runtime.config,
                            latest_snapshot.as_deref(),
                            used_tokens,
                        );
                        let _ = done.send(Ok(stats));
                    }
                    Some(CodingRuntimeControl::WaitMcpReady {
                        generation: request_generation,
                        timeout,
                        done,
                    }) => {
                        if request_generation != generation
                            || active_turn.is_some()
                            || compaction_suspended
                        {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        let Some(runtime) = resources.as_ref() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        let mut readiness = runtime.parts.mcp_readiness_receiver();
                        // Waiting for supplemental MCP readiness must not stop the
                        // runtime owner from processing cancel/reload/shutdown.
                        tokio::spawn(async move {
                            let mut ready = *readiness.borrow_and_update();
                            if !ready {
                                let wait = async {
                                    while !*readiness.borrow_and_update() {
                                        if readiness.changed().await.is_err() {
                                            break;
                                        }
                                    }
                                };
                                ready = tokio::time::timeout(timeout, wait).await.is_ok()
                                    && *readiness.borrow();
                            }
                            let _ = done.send(Ok(ready));
                        });
                    }
                    Some(CodingRuntimeControl::McpStatus {
                        generation: request_generation,
                        done,
                    }) => {
                        if request_generation != generation {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        let Some(runtime) = resources.as_ref() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        let servers = runtime.parts.mcp_statuses().await;
                        let _ = done.send(Ok(McpStatusSnapshot {
                            generation: RuntimeGeneration(generation),
                            servers,
                        }));
                    }
                    Some(CodingRuntimeControl::McpTools {
                        generation: request_generation,
                        server,
                        done,
                    }) => {
                        if request_generation != generation {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        let Some(runtime) = resources.as_ref() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        let tools = runtime.parts.mcp_tools_for_server(&server);
                        let status = runtime
                            .parts
                            .mcp_statuses()
                            .await
                            .into_iter()
                            .find_map(|(name, status)| (name == server).then_some(status));
                        let _ = done.send(Ok(McpToolsSnapshot {
                            generation: RuntimeGeneration(generation),
                            server,
                            status,
                            tools,
                        }));
                    }
                    Some(CodingRuntimeControl::WithdrawMcpTools {
                        generation: request_generation,
                        done,
                    }) => {
                        if request_generation != generation
                            || compaction_suspended
                            || active_turn.is_some()
                        {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        let Some(runtime) = resources.as_mut() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        runtime.parts.withdraw_mcp_tools().await;
                        let _ = done.send(Ok(()));
                    }
                    Some(CodingRuntimeControl::QueueLocalContext {
                        generation: request_generation,
                        input,
                        done,
                    }) => {
                        if request_generation != generation || compaction_suspended {
                            let _ = done.send(Err(RuntimeError::Busy));
                        } else {
                            if !input.content.is_empty() {
                                pending_local_context.push(input.content);
                            }
                            let _ = done.send(Ok(()));
                        }
                    }
                    Some(CodingRuntimeControl::ReassembleProvider {
                        generation: request_generation,
                        mut next,
                        done,
                    }) => {
                        if request_generation != generation || compaction_suspended {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        let Some(mut runtime) = resources.take() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        let routing = next
                            .subagent_config
                            .clone()
                            .or_else(|| runtime.config.subagent_config.clone());
                        next.subagent_config = routing.clone();
                        next.subagent_fast_provider = runtime.config.subagent_fast_provider.clone();
                        next.subagent_capable_provider =
                            runtime.config.subagent_capable_provider.clone();
                        let refresh_routing = if let Some(config) = routing {
                            if next.subagent_fast_provider.is_none()
                                && next.subagent_capable_provider.is_none()
                            {
                                crate::provider_factory::install_subagent_tiers(
                                    runtime.provider_factory.clone(),
                                    &mut next,
                                    config.as_ref(),
                                );
                                None
                            } else {
                                Some(config)
                            }
                        } else {
                            None
                        };
                        let session_id = runtime
                            .parts
                            .session
                            .as_ref()
                            .map(|binding| binding.id.as_str());
                        let candidate_provider = match runtime
                            .provider_factory
                            .build(&next, session_id)
                        {
                            Ok(provider) => provider,
                            Err(error) => {
                                resources = Some(runtime);
                                let _ = done.send(Err(RuntimeError::ReconfigureFailed(
                                    error.to_string(),
                                )));
                                continue;
                            }
                        };

                        if let Some(task) = next_prompt_task.take() {
                            task.abort();
                        }

                        controls.state.store(
                            runtime_phase_state(generation, RuntimePhase::Reconfiguring),
                            Ordering::Release,
                        );
                        let _ = runtime_event_tx.send(CodingRuntimeEvent::Reconfiguring {
                            operation: ReconfigureKind::Provider,
                        });
                        let had_active_agent = agent_available;
                        fail_close_pending_requests(
                            &agent,
                            &mut pending_requests,
                            active_turn.is_some(),
                        );
                        let had_active_turn = active_turn.is_some();
                        let stop_report = stop_current_agent(
                            &mut agent,
                            &mut compactions,
                            &mut observed_tokens,
                            &runtime_event_tx,
                            CompactionInterruption::RuntimeReconfigured,
                            runtime.parts.snapshot_persistence_status(),
                        )
                        .await;
                        if stop_report.forced
                            && had_active_turn
                            && !stop_report.has_verified_turn_terminal()
                        {
                            let message = "provider reconfiguration timed out while stopping the active agent; the latest conversation snapshot could not be verified".to_string();
                            fail_close_after_forced_provider_stop(
                                &message,
                                &mut goal,
                                &mut held_turn,
                                &mut active_turn,
                                &mut terminal_reason,
                                &mut turn_stats,
                                &mut conversation_revision,
                                &mut snapshot_waiters,
                                &mut agent_available,
                                controls.state.as_ref(),
                                generation,
                                &runtime_event_tx,
                            );
                            resources = Some(runtime);
                            let _ = done.send(Err(RuntimeError::ReconfigureFailed(message)));
                            continue;
                        }
                        finish_stopped_native_turn(
                            &stop_report,
                            Some(&runtime),
                            &mut active_turn,
                            &mut terminal_reason,
                            &mut turn_stats,
                            &mut conversation_revision,
                            &mut snapshot_waiters,
                            &runtime_event_tx,
                        );
                        if let Some(error) = fail_close_after_stopped_persistence(
                            &stop_report,
                            &mut goal,
                            &mut held_turn,
                            &mut active_turn,
                            &mut terminal_reason,
                            &mut turn_stats,
                            &mut conversation_revision,
                            &mut snapshot_waiters,
                            &mut agent_available,
                            controls.state.as_ref(),
                            generation,
                            &runtime_event_tx,
                        ) {
                            persistence_failure = stop_report.persistence_failure.clone();
                            resources = Some(runtime);
                            let _ = done.send(Err(error));
                            continue;
                        }
                        preserve_sessionless_snapshot(&mut runtime, &stop_report);

                        let old_config = runtime.config.clone();
                        match assemble(&mut runtime.parts, &next, candidate_provider) {
                            Ok(candidate) => {
                                if let (Some(swap), Some(tx)) = (
                                    runtime.parts.primary_provider_swap.as_ref(),
                                    swap_event_tx.as_ref(),
                                ) {
                                    swap.set_event_sender(tx.clone());
                                }
                                if let Some(config) = refresh_routing {
                                    crate::provider_factory::refresh_subagent_tiers(
                                        runtime.provider_factory.clone(),
                                        &next,
                                        config.as_ref(),
                                    );
                                }
                                runtime.config = next;
                                agent = Some(candidate.spawn());
                                generation = generation.wrapping_add(1);
                                event_generation.store(generation, Ordering::Release);
                                agent_available = true;
                                provider_unavailable_reason = None;
                                controls.provider_unavailable_reason.store(0, Ordering::Release);
                                // Reassembly restores the same conversation snapshot. Keep the
                                // last observed usage until the replacement provider reports a
                                // fresh value, otherwise callers briefly see an empty context and
                                // may mistake a model switch for conversation loss.
                                snapshot_in_flight = false;
                                cancel_pending = false;
                                compaction_suspended = false;
                                let provider = runtime.config.provider_name.clone();
                                let model = runtime.config.model.clone();
                                replay_pending_resume_prompt(
                                    &agent,
                                    Some(&mut runtime),
                                    controls.state.as_ref(),
                                    generation,
                                    &mut next_turn_id,
                                    &mut active_turn,
                                    &mut turn_stats,
                                    &mut agent_available,
                                );
                                resources = Some(runtime);
                                if active_turn.is_none() {
                                    controls.state.store(
                                        runtime_phase_state(generation, RuntimePhase::Ready),
                                        Ordering::Release,
                                    );
                                }
                                let _ = runtime_event_tx.send(
                                    CodingRuntimeEvent::ProviderChanged { provider, model },
                                );
                                let _ = runtime_event_tx.send(
                                    CodingRuntimeEvent::Reconfigured {
                                        operation: ReconfigureKind::Provider,
                                    },
                                );
                                let _ = done.send(Ok(RuntimeGeneration(generation)));
                            }
                            Err(candidate_error) => {
                                runtime.config = old_config;
                                match had_active_agent
                                    .then(|| assemble_runtime_resources(&mut runtime))
                                    .transpose()
                                {
                                    Ok(None) => {
                                        agent = None;
                                        agent_available = false;
                                        provider_unavailable_reason = None;
                                        controls
                                            .provider_unavailable_reason
                                            .store(0, Ordering::Release);
                                        controls.state.store(
                                            runtime_phase_state(generation, RuntimePhase::Failed),
                                            Ordering::Release,
                                        );
                                    }
                                    Ok(Some(rollback)) => {
                                        agent = Some(rollback);
                                        agent_available = true;
                                        provider_unavailable_reason = None;
                                        controls
                                            .provider_unavailable_reason
                                            .store(0, Ordering::Release);
                                        controls.state.store(
                                            runtime_phase_state(generation, RuntimePhase::Ready),
                                            Ordering::Release,
                                        );
                                    }
                                    Err(rollback_error) => {
                                        agent = None;
                                        agent_available = false;
                                        provider_unavailable_reason = None;
                                        controls
                                            .provider_unavailable_reason
                                            .store(0, Ordering::Release);
                                        controls.state.store(
                                            runtime_phase_state(generation, RuntimePhase::Failed),
                                            Ordering::Release,
                                        );
                                        let _ = runtime_event_tx.send(
                                            CodingRuntimeEvent::Agent(AgentEvent::Error {
                                                message: format!(
                                                    "provider reconfigure rollback failed: {rollback_error}"
                                                ),
                                                http_status: None,
                                                code: None,
                                            }),
                                        );
                                    }
                                }
                                resources = Some(runtime);
                                let _ = done.send(Err(RuntimeError::ReconfigureFailed(
                                    candidate_error.to_string(),
                                )));
                            }
                        }
                    }
                    Some(CodingRuntimeControl::SwapProviderForNextRound {
                        generation: request_generation,
                        next,
                        provider_name,
                        model,
                        done,
                    }) => {
                        if request_generation != generation || compaction_suspended {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        let Some(runtime) = resources.as_mut() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        let session_id = runtime
                            .parts
                            .session
                            .as_ref()
                            .map(|binding| binding.id.as_str());
                        let candidate = match runtime
                            .provider_factory
                            .build(&next, session_id)
                        {
                            Ok(provider) => provider,
                            Err(error) => {
                                let _ = done.send(Err(RuntimeError::ReconfigureFailed(
                                    error.to_string(),
                                )));
                                continue;
                            }
                        };
                        let Some(swap) = runtime.parts.primary_provider_swap.clone() else {
                            let _ = done.send(Err(RuntimeError::ReconfigureFailed(
                                "provider hot-swap slot is unavailable".into(),
                            )));
                            continue;
                        };
                        if let Some(tx) = swap_event_tx.as_ref() {
                            swap.set_event_sender(tx.clone());
                        }
                        let (snapshot_hook, trace_hook, summary_usage_provider, compaction_strategy) =
                            runtime.parts.clone_attribution_hooks();
                        // 仅持有 Weak：避免 SwappableProvider.pending.on_applied 与 UsageRecordingProvider /
                        // OverflowCompaction 形成 Arc 强引用环，同时防止关闭后后台预压缩任务反向拖住 SessionLease。
                        let snapshot_hook = snapshot_hook.as_ref().map(Arc::downgrade);
                        let trace_hook = trace_hook.as_ref().map(Arc::downgrade);
                        let summary_usage_provider =
                            summary_usage_provider.as_ref().map(Arc::downgrade);
                        let compaction_strategy = compaction_strategy.as_ref().map(Arc::downgrade);
                        let supports_vision = Arc::clone(&runtime.parts.supports_vision);
                        let shared_context_window = Arc::clone(&runtime.parts.context_window);
                        let next_supports_vision = next.supports_vision;
                        let next_chat_options = next.chat_options.clone();
                        let next_window = next.context_window;
                        let next_thinking_budget = next.thinking_budget;
                        let attr_provider = provider_name.clone();
                        let attr_model = model.clone();
                        let attr_pricing = next.pricing;
                        let requested_at = swap.swap_pending_with_meta_and_hook(
                            candidate,
                            provider_name,
                            model,
                            Some(next_chat_options),
                            next_thinking_budget,
                            Some(Box::new(move || {
                                supports_vision.store(
                                    next_supports_vision,
                                    std::sync::atomic::Ordering::Release,
                                );
                                shared_context_window.store(
                                    next_window,
                                    std::sync::atomic::Ordering::Release,
                                );
                                if let Some(hook) = snapshot_hook.and_then(|weak| weak.upgrade()) {
                                    hook.set_model_attribution(
                                        &attr_provider,
                                        &attr_model,
                                        attr_pricing,
                                    );
                                }
                                if let Some(hook) = trace_hook.and_then(|weak| weak.upgrade()) {
                                    hook.set_model_attribution(&attr_provider, &attr_model);
                                }
                                if let Some(usage) =
                                    summary_usage_provider.and_then(|weak| weak.upgrade())
                                {
                                    usage.set_model_attribution(
                                        &attr_provider,
                                        &attr_model,
                                        attr_pricing,
                                    );
                                }
                                if let Some(strat) =
                                    compaction_strategy.and_then(|weak| weak.upgrade())
                                {
                                    let new_budget =
                                        jeikcode_kernel::agent::input_watermark_budget(next_window);
                                    strat.on_model_switched(new_budget, &[]);
                                }
                            })),
                        );
                        // Keep the runtime's provider projection in sync for the next
                        // status/telemetry pass without rebuilding the agent or the
                        // active turn's tool/persona graph.
                        runtime.config.provider_name = next.provider_name;
                        runtime.config.provider_id = next.provider_id;
                        runtime.config.endpoint_id = next.endpoint_id;
                        runtime.config.provider_type = next.provider_type;
                        runtime.config.model = next.model;
                        runtime.config.base_url = next.base_url;
                        runtime.config.api_key = next.api_key;
                        runtime.config.pricing = next.pricing;
                        runtime.config.context_window = next.context_window;
                        runtime.config.supports_vision = next.supports_vision;
                        runtime.config.chat_options = next.chat_options;
                        runtime.config.reasoning_history = next.reasoning_history;
                        runtime.config.thinking_enabled = next.thinking_enabled;
                        runtime.config.thinking_budget = next.thinking_budget;
                        runtime.config.thinking_type = next.thinking_type;
                        runtime.config.thinking_keep = next.thinking_keep;
                        runtime.config.reasoning_model = next.reasoning_model;
                        runtime.config.compat = next.compat;
                        runtime.config.timeouts = next.timeouts;
                        runtime.config.first_token_timeout_retries =
                            next.first_token_timeout_retries;
                        let _ = done.send(Ok(requested_at));
                    }
                    Some(CodingRuntimeControl::DeactivateProvider {
                        generation: request_generation,
                        reason,
                        done,
                    }) => {
                        if request_generation != generation || compaction_suspended {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        if !agent_available && provider_unavailable_reason == Some(reason) {
                            let _ = done.send(Ok(RuntimeGeneration(generation)));
                            continue;
                        }

                        if let Some(task) = next_prompt_task.take() {
                            task.abort();
                        }

                        controls.state.store(
                            runtime_phase_state(generation, RuntimePhase::Reconfiguring),
                            Ordering::Release,
                        );
                        let _ = runtime_event_tx.send(CodingRuntimeEvent::Reconfiguring {
                            operation: ReconfigureKind::Provider,
                        });
                        cancel_controllers_and_finish_held(
                            &mut goal,
                            &mut held_turn,
                            &mut active_turn,
                            &mut terminal_reason,
                            controls.state.as_ref(),
                            generation,
                            RuntimePhase::Reconfiguring,
                            &runtime_event_tx,
                            "provider deactivated",
                        );
                        fail_close_pending_requests(
                            &agent,
                            &mut pending_requests,
                            active_turn.is_some(),
                        );
                        let stop_report = stop_current_agent(
                            &mut agent,
                            &mut compactions,
                            &mut observed_tokens,
                            &runtime_event_tx,
                            CompactionInterruption::RuntimeReconfigured,
                            resources
                                .as_ref()
                                .and_then(|runtime| runtime.parts.snapshot_persistence_status()),
                        )
                        .await;
                        finish_stopped_native_turn(
                            &stop_report,
                            resources.as_ref(),
                            &mut active_turn,
                            &mut terminal_reason,
                            &mut turn_stats,
                            &mut conversation_revision,
                            &mut snapshot_waiters,
                            &runtime_event_tx,
                        );
                        if let Some(error) = fail_close_after_stopped_persistence(
                            &stop_report,
                            &mut goal,
                            &mut held_turn,
                            &mut active_turn,
                            &mut terminal_reason,
                            &mut turn_stats,
                            &mut conversation_revision,
                            &mut snapshot_waiters,
                            &mut agent_available,
                            controls.state.as_ref(),
                            generation,
                            &runtime_event_tx,
                        ) {
                            persistence_failure = stop_report.persistence_failure.clone();
                            let _ = done.send(Err(error));
                            continue;
                        }
                        if let Some(runtime) = resources.as_mut() {
                            preserve_sessionless_snapshot(runtime, &stop_report);
                            if let Some(provider) = runtime.config.subagent_fast_provider.as_ref() {
                                provider.reset(Arc::new(|| None));
                            }
                            if let Some(provider) =
                                runtime.config.subagent_capable_provider.as_ref()
                            {
                                provider.reset(Arc::new(|| None));
                            }
                        }
                        generation = generation.wrapping_add(1);
                        event_generation.store(generation, Ordering::Release);
                        agent_available = false;
                        provider_unavailable_reason = Some(reason);
                        controls.provider_unavailable_reason.store(
                            encode_provider_unavailable_reason(Some(reason)),
                            Ordering::Release,
                        );
                        observed_tokens = None;
                        snapshot_in_flight = false;
                        controls.state.store(
                            runtime_phase_state(generation, RuntimePhase::AwaitingProvider),
                            Ordering::Release,
                        );
                        let _ = runtime_event_tx.send(CodingRuntimeEvent::ProviderUnavailable {
                            reason,
                            forced: stop_report.forced,
                        });
                        let _ = done.send(Ok(RuntimeGeneration(generation)));
                    }
                    Some(CodingRuntimeControl::Reprepare {
                        generation: request_generation,
                        target,
                        done,
                    }) => {
                        if request_generation != generation || compaction_suspended {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        let Some(mut runtime) = resources.take() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        let withdraws_mcp = matches!(&target, ReprepareTarget::Reload { .. });
                        let resolved = match resolve_reprepare_input(&runtime, target) {
                            Ok(input) => input,
                            Err(error) => {
                                resources = Some(runtime);
                                let _ = done.send(Err(error));
                                continue;
                            }
                        };
                        // A same-directory ChangeDirectory resolves to no input: the current
                        // runtime remains authoritative, with no candidate session, generation
                        // advance, or reconfiguration events.
                        let Some((input, prepared_lease)) = resolved else {
                            let unchanged = session_changed(generation, &runtime);
                            resources = Some(runtime);
                            let _ = done.send(Ok(unchanged));
                            continue;
                        };
                        let operation = input.operation;
                        if withdraws_mcp {
                            // Config, trust, and auth are mutable security inputs.
                            // Remove the old scope before reading them so a failed
                            // replacement cannot leave revoked MCP authority mounted.
                            // Pool reload is owned by the driver (`/mcp reload`, daemon
                            // `POST /mcp/reload`, TUI `request_capability_reload`) so
                            // every runtime for one project shares a single shutdown/build
                            // cutover instead of racing duplicate reload_full calls.
                            runtime.parts.withdraw_mcp_tools().await;
                        }
                        let reuses_current_session = runtime
                            .parts
                            .session
                            .as_ref()
                            .zip(match &input.prepare.session {
                                crate::SessionMode::Resume(id)
                                | crate::SessionMode::ExternalSnapshot { id, .. }
                                | crate::SessionMode::Draft { id, .. } => Some(id),
                                crate::SessionMode::Fresh | crate::SessionMode::Disabled => None,
                            })
                            .is_some_and(|(current, target)| current.id == *target);
                        let changes_session = matches!(
                            operation,
                            ReconfigureKind::FreshSession
                                | ReconfigureKind::ResumeSession
                                | ReconfigureKind::ChangeDirectory
                        ) && !reuses_current_session;
                        if active_turn.is_some() && (reuses_current_session || changes_session) {
                            resources = Some(runtime);
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        if let Some(task) = next_prompt_task.take() {
                            task.abort();
                        }
                        let previous_phase = runtime_status(
                            controls.state.load(Ordering::Acquire),
                        )
                        .phase;
                        controls.state.store(
                            runtime_phase_state(generation, RuntimePhase::Reconfiguring),
                            Ordering::Release,
                        );
                        let _ = runtime_event_tx.send(CodingRuntimeEvent::Reconfiguring {
                            operation,
                        });

                        // Preflight the complete capability graph while the current agent is
                        // still alive. A prepare failure must leave the old runtime untouched.
                        let reuse_lease = prepared_lease.or_else(|| {
                            matching_session_lease(&runtime.parts, &input.prepare.session)
                        });
                        // Same-session reprepare keeps the bash registry so detached
                        // background jobs stay visible. A session/project transition gets a
                        // fresh state: the outgoing state's jobs belong to the OLD session and
                        // must never become cancellable through the new session's Stop.
                        let reuse_bash_runtime =
                            (operation == ReconfigureKind::Reprepare || reuses_current_session)
                                .then(|| Arc::clone(&runtime.parts.bash_runtime));
                        let candidate_parts = prepare_with_plugin_hook_source_reusing_lease(
                            &input.config,
                            input.prepare.clone(),
                            runtime.plugin_hooks.as_ref(),
                            reuse_lease,
                            true,
                            reuse_bash_runtime,
                        )
                        .await;
                        let mut candidate = match candidate_parts {
                            Ok(parts) => RuntimeResources {
                                config: input.config,
                                prepare: input.prepare,
                                provider_factory: runtime.provider_factory.clone(),
                                plugin_hooks: runtime.plugin_hooks.clone(),
                                parts,
                                // Preserve the injected VL hook across reprepare
                                // (/model swap, reconfigure).
                                image_preprocessor: runtime.image_preprocessor.clone(),
                            },
                            Err(error) => {
                                let error = runtime_prepare_error(error);
                                controls.state.store(
                                    runtime_phase_state(generation, previous_phase),
                                    Ordering::Release,
                                );
                                resources = Some(runtime);
                                let _ = done.send(Err(error));
                                continue;
                            }
                        };

                        if operation == ReconfigureKind::Reprepare || reuses_current_session {
                            candidate.parts.inherit_runtime_continuity(&runtime.parts);
                        } else {
                            candidate.parts.plan_mode.store(
                                runtime.parts.plan_mode.load(Ordering::Acquire),
                                Ordering::Release,
                            );
                            candidate.parts.bypass_mode.store(
                                runtime.parts.bypass_mode.load(Ordering::Acquire),
                                Ordering::Release,
                            );
                            candidate.parts.accept_edits.store(
                                runtime.parts.accept_edits.load(Ordering::Acquire),
                                Ordering::Release,
                            );
                        }

                        // Complete every fallible candidate build step before disturbing the
                        // current agent. A failed fresh/resume/cd transition must leave the
                        // previous runtime executable; rebuilding it as a rollback can fail for
                        // reasons (notably authentication) unrelated to the accepted operation.
                        let replacement = match assemble_runtime_resources(&mut candidate) {
                            Ok(replacement) => replacement,
                            Err(candidate_error) => {
                                let cleanup_error =
                                    discard_uncommitted_session(operation, &candidate).err();
                                controls.state.store(
                                    runtime_phase_state(generation, previous_phase),
                                    Ordering::Release,
                                );
                                resources = Some(runtime);
                                let candidate_error = match cleanup_error {
                                    Some(cleanup_error) => {
                                        format!("{candidate_error}; {cleanup_error}")
                                    }
                                    None => candidate_error,
                                };
                                let _ = done.send(Err(RuntimeError::ReconfigureFailed(
                                    candidate_error,
                                )));
                                continue;
                            }
                        };

                        // FreshSession stays staged until the first user Submit so
                        // /new drafts are not catalog-visible while empty. Other
                        // transitions still treat publish as the irrevocable commit.
                        let defer_fresh_persist = matches!(
                            operation,
                            ReconfigureKind::FreshSession
                        ) && candidate.parts.has_staged_fresh_session();
                        if !defer_fresh_persist {
                            if let Err(publish_error) = candidate.parts.publish_staged_session() {
                                let cleanup_error =
                                    discard_uncommitted_session(operation, &candidate).err();
                                controls.state.store(
                                    runtime_phase_state(generation, previous_phase),
                                    Ordering::Release,
                                );
                                resources = Some(runtime);
                                let publish_error = match cleanup_error {
                                    Some(cleanup_error) => {
                                        format!("{publish_error}; {cleanup_error}")
                                    }
                                    None => publish_error.to_string(),
                                };
                                let _ = done.send(Err(RuntimeError::ReconfigureFailed(
                                    publish_error,
                                )));
                                continue;
                            }
                        }

                        let controller_interrupted = cancel_controllers_and_finish_held(
                            &mut goal,
                            &mut held_turn,
                            &mut active_turn,
                            &mut terminal_reason,
                            controls.state.as_ref(),
                            generation,
                            RuntimePhase::Reconfiguring,
                            &runtime_event_tx,
                            "runtime reconfigured",
                        );
                        fail_close_pending_requests(
                            &agent,
                            &mut pending_requests,
                            active_turn.is_some(),
                        );
                        let mut stop_report = stop_current_agent(
                            &mut agent,
                            &mut compactions,
                            &mut observed_tokens,
                            &runtime_event_tx,
                            CompactionInterruption::RuntimeReconfigured,
                            runtime.parts.snapshot_persistence_status(),
                        )
                        .await;
                        if controller_interrupted {
                            stop_report.reason = Some(StopReason::Cancelled);
                        }
                        finish_stopped_native_turn(
                            &stop_report,
                            Some(&runtime),
                            &mut active_turn,
                            &mut terminal_reason,
                            &mut turn_stats,
                            &mut conversation_revision,
                            &mut snapshot_waiters,
                            &runtime_event_tx,
                        );
                        if let Some(error) = fail_close_after_stopped_persistence(
                            &stop_report,
                            &mut goal,
                            &mut held_turn,
                            &mut active_turn,
                            &mut terminal_reason,
                            &mut turn_stats,
                            &mut conversation_revision,
                            &mut snapshot_waiters,
                            &mut agent_available,
                            controls.state.as_ref(),
                            generation,
                            &runtime_event_tx,
                        ) {
                            persistence_failure = stop_report.persistence_failure.clone();
                            let _ = replacement.commands.send(AgentCommand::Shutdown);
                            let cleanup_error =
                                discard_uncommitted_session(operation, &candidate).err();
                            resources = Some(runtime);
                            let error = match cleanup_error {
                                Some(cleanup_error) => RuntimeError::ReconfigureFailed(format!(
                                    "{error}; candidate cleanup failed: {cleanup_error}"
                                )),
                                None => error,
                            };
                            if active_turn.is_none() {
                                active_turn_root_message_id = None;
                            }
                            let _ = done.send(Err(error));
                            continue;
                        }
                        if active_turn.is_none() {
                            active_turn_root_message_id = None;
                        }
                        preserve_sessionless_snapshot(&mut runtime, &stop_report);
                        if changes_session {
                            // 会话切换时取消切出回合的前台及前台托管任务，保留常驻 DetachedService 跨会话存活。
                            runtime
                                .parts
                                .bash_runtime
                                .cancel_tasks(CancelScope::TurnForegroundOnly);
                        }
                        runtime = candidate;
                        agent = Some(replacement);
                        generation = generation.wrapping_add(1);
                        event_generation.store(generation, Ordering::Release);
                        agent_available = true;
                        observed_tokens = None;
                        if changes_session {
                            latest_snapshot = None;
                        } else if let Some(snapshot) = stop_report.snapshot {
                            latest_snapshot = Some(Arc::new(snapshot));
                        }
                        snapshot_in_flight = false;
                        compaction_suspended = false;
                        let changed = session_changed(generation, &runtime);
                        let cwd = runtime.config.working_dir.clone();
                        resources = Some(runtime);
                        bind_and_spawn_pulse_scheduler(
                            &resources,
                            &task_wakeup_tx,
                            &mut pulse_scheduler_task,
                        );
                        controls.state.store(
                            runtime_phase_state(generation, RuntimePhase::Ready),
                            Ordering::Release,
                        );
                        let _ = runtime_event_tx
                            .send(CodingRuntimeEvent::SessionChanged(changed.clone()));
                        if operation == ReconfigureKind::ChangeDirectory {
                            let _ = runtime_event_tx
                                .send(CodingRuntimeEvent::WorkingDirectoryChanged(cwd));
                        }
                        let _ = runtime_event_tx
                            .send(CodingRuntimeEvent::Reconfigured { operation });
                        let _ = done.send(Ok(changed));
                    }
                    Some(CodingRuntimeControl::ApplyUndo {
                        generation: request_generation,
                        expected_revision,
                        original,
                        mut truncated,
                        restored_prompt,
                        target_n,
                        prompts_before,
                        done,
                    }) => {
                        if request_generation != generation
                            || expected_revision != conversation_revision
                            || compaction_suspended
                            || compactions.is_active()
                            || active_turn.is_some()
                        {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        let Some(mut runtime) = resources.take() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        if let Some(task) = next_prompt_task.take() {
                            task.abort();
                        }
                        let undo_sidecars = match persist_runtime_undo(
                            &mut runtime,
                            Some(original.as_ref()),
                            &mut truncated,
                        ) {
                            Ok(sidecars) => sidecars,
                            Err(error) => {
                                if error.is_snapshot_conflict() {
                                    resources = Some(runtime);
                                    let _ = done.send(Err(RuntimeError::Busy));
                                    continue;
                                }
                                let health_error = native_session_health_error(&runtime);
                                if error.requires_fail_close() || health_error.is_some() {
                                    let detail = health_error
                                        .as_deref()
                                        .map(|health| {
                                            format!(
                                                "; canonical native session health check failed: {health}"
                                            )
                                        })
                                        .unwrap_or_default();
                                    persistence_failure = Some(format!("{error}{detail}"));
                                    let _ = send_agent_command(&agent, AgentCommand::Shutdown);
                                    agent = None;
                                    agent_available = false;
                                    controls.state.store(
                                        runtime_phase_state(generation, RuntimePhase::Failed),
                                        Ordering::Release,
                                    );
                                    let _ = runtime_event_tx.send(CodingRuntimeEvent::Agent(
                                        AgentEvent::Error {
                                            message: format!(
                                                "undo persistence could not be proven safe; runtime stopped: {error}{detail}"
                                            ),
                                            http_status: None,
                                            code: None,
                                        },
                                    ));
                                }
                                resources = Some(runtime);
                                let _ = done.send(Err(RuntimeError::ReconfigureFailed(
                                    error.to_string(),
                                )));
                                continue;
                            }
                        };
                        controls.state.store(
                            runtime_phase_state(generation, RuntimePhase::Reconfiguring),
                            Ordering::Release,
                        );
                        let _ = runtime_event_tx.send(CodingRuntimeEvent::Reconfiguring {
                            operation: ReconfigureKind::Undo,
                        });
                        let stop_report = stop_current_agent(
                            &mut agent,
                            &mut compactions,
                            &mut observed_tokens,
                            &runtime_event_tx,
                            CompactionInterruption::RuntimeReconfigured,
                            runtime.parts.snapshot_persistence_status(),
                        )
                        .await;
                        if let Some(error) = fail_close_after_stopped_persistence(
                            &stop_report,
                            &mut goal,
                            &mut held_turn,
                            &mut active_turn,
                            &mut terminal_reason,
                            &mut turn_stats,
                            &mut conversation_revision,
                            &mut snapshot_waiters,
                            &mut agent_available,
                            controls.state.as_ref(),
                            generation,
                            &runtime_event_tx,
                        ) {
                            persistence_failure = stop_report.persistence_failure.clone();
                            resources = Some(runtime);
                            let _ = done.send(Err(error));
                            continue;
                        }
                        match assemble_runtime_resources(&mut runtime) {
                            Ok(replacement) => {
                                agent = Some(replacement);
                                generation = generation.wrapping_add(1);
                                event_generation.store(generation, Ordering::Release);
                                agent_available = true;
                                observed_tokens = None;
                                snapshot_in_flight = false;
                                let snapshot = Arc::new(truncated);
                                // 若旧快照未固化 display_text，利用真实 working_dir 剥离包装模板与注入尾部。
                                let undone_msg = original.messages.get(snapshot.messages.len());
                                let effective_restored_prompt = undone_msg
                                    .and_then(|msg| msg.display_text.clone())
                                    .or_else(|| {
                                        undone_msg.map(|msg| {
                                            jeikcode_capabilities::session::user_text_for_display(
                                                &runtime.config.working_dir,
                                                &msg.text,
                                            )
                                        })
                                    })
                                    .unwrap_or(restored_prompt);
                                if let Some(binding) = runtime.parts.session.as_ref() {
                                    let _ = binding.manager.sync_display_to_snapshot(
                                        &binding.id,
                                        &binding.id,
                                        original.as_ref(),
                                        snapshot.as_ref(),
                                    );
                                }
                                latest_snapshot = Some(snapshot.clone());
                                resources = Some(runtime);
                                controls.state.store(
                                    runtime_phase_state(generation, RuntimePhase::Ready),
                                    Ordering::Release,
                                );
                                let _ = runtime_event_tx.send(
                                    CodingRuntimeEvent::Reconfigured {
                                        operation: ReconfigureKind::Undo,
                                    },
                                );
                                let _ = done.send(Ok(UndoResult {
                                    generation: RuntimeGeneration(generation),
                                    snapshot,
                                    restored_prompt: effective_restored_prompt,
                                    target_n,
                                    prompts_before,
                                }));
                            }
                            Err(candidate_error) => {
                                let restore_error = restore_runtime_undo(
                                    &mut runtime,
                                    &truncated,
                                    original.as_ref(),
                                    undo_sidecars,
                                )
                                .err();
                                if let Some(error) = restore_error.as_ref() {
                                    persistence_failure = Some(format!(
                                        "undo rollback persistence failed: {error}"
                                    ));
                                    agent = None;
                                    agent_available = false;
                                    controls.state.store(
                                        runtime_phase_state(generation, RuntimePhase::Failed),
                                        Ordering::Release,
                                    );
                                    let _ = runtime_event_tx.send(CodingRuntimeEvent::Agent(
                                        AgentEvent::Error {
                                            message: format!(
                                                "undo rollback persistence failed; runtime stopped: {error}"
                                            ),
                                            http_status: None,
                                            code: None,
                                        },
                                    ));
                                } else {
                                    match assemble_runtime_resources(&mut runtime) {
                                        Ok(rollback) => {
                                            agent = Some(rollback);
                                            agent_available = true;
                                            controls.state.store(
                                                runtime_phase_state(
                                                    generation,
                                                    RuntimePhase::Ready,
                                                ),
                                                Ordering::Release,
                                            );
                                        }
                                        Err(rollback_error) => {
                                            agent = None;
                                            agent_available = false;
                                            controls.state.store(
                                                runtime_phase_state(
                                                    generation,
                                                    RuntimePhase::Failed,
                                                ),
                                                Ordering::Release,
                                            );
                                            let _ = runtime_event_tx.send(
                                                CodingRuntimeEvent::Agent(AgentEvent::Error {
                                                    message: format!(
                                                        "undo rollback failed: {rollback_error}"
                                                    ),
                                                    http_status: None,
                                                    code: None,
                                                }),
                                            );
                                        }
                                    }
                                }
                                resources = Some(runtime);
                                let detail = restore_error
                                    .map(|error| format!("; snapshot restore failed: {error}"))
                                    .unwrap_or_default();
                                let _ = done.send(Err(RuntimeError::ReconfigureFailed(format!(
                                    "{candidate_error}{detail}"
                                ))));
                            }
                        }
                    }
                    Some(CodingRuntimeControl::RestoreSnapshot {
                        generation: request_generation,
                        mut snapshot,
                        done,
                    }) => {
                        if request_generation != generation || compaction_suspended {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        let Some(mut runtime) = resources.take() else {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        };
                        if let Some(task) = next_prompt_task.take() {
                            task.abort();
                        }
                        controls.state.store(
                            runtime_phase_state(generation, RuntimePhase::Reconfiguring),
                            Ordering::Release,
                        );
                        let _ = runtime_event_tx.send(CodingRuntimeEvent::Reconfiguring {
                            operation: ReconfigureKind::RestoreSession,
                        });
                        fail_close_pending_requests(
                            &agent,
                            &mut pending_requests,
                            active_turn.is_some(),
                        );
                        let stop_report = stop_current_agent(
                            &mut agent,
                            &mut compactions,
                            &mut observed_tokens,
                            &runtime_event_tx,
                            CompactionInterruption::RuntimeReconfigured,
                            runtime.parts.snapshot_persistence_status(),
                        )
                        .await;
                        finish_stopped_native_turn(
                            &stop_report,
                            Some(&runtime),
                            &mut active_turn,
                            &mut terminal_reason,
                            &mut turn_stats,
                            &mut conversation_revision,
                            &mut snapshot_waiters,
                            &runtime_event_tx,
                        );
                        if let Some(error) = fail_close_after_stopped_persistence(
                            &stop_report,
                            &mut goal,
                            &mut held_turn,
                            &mut active_turn,
                            &mut terminal_reason,
                            &mut turn_stats,
                            &mut conversation_revision,
                            &mut snapshot_waiters,
                            &mut agent_available,
                            controls.state.as_ref(),
                            generation,
                            &runtime_event_tx,
                        ) {
                            persistence_failure = stop_report.persistence_failure.clone();
                            resources = Some(runtime);
                            let _ = done.send(Err(error));
                            continue;
                        }
                        preserve_sessionless_snapshot(&mut runtime, &stop_report);
                        let original = current_runtime_snapshot(&runtime)
                            .or_else(|| stop_report.snapshot.clone())
                            .or_else(|| runtime.parts.runtime_resume_snapshot());
                        let persisted = persist_runtime_undo(
                            &mut runtime,
                            original.as_ref(),
                            &mut snapshot,
                        );
                        let candidate = match persisted.as_ref() {
                            Ok(_) => assemble_runtime_resources(&mut runtime)
                                .map_err(NativePersistenceError::certain),
                            Err(error) => Err(error.clone()),
                        };
                        match candidate {
                            Ok(replacement) => {
                                agent = Some(replacement);
                                generation = generation.wrapping_add(1);
                                event_generation.store(generation, Ordering::Release);
                                agent_available = true;
                                observed_tokens = None;
                                latest_snapshot = None;
                                snapshot_in_flight = false;
                                let changed = session_changed(generation, &runtime);
                                resources = Some(runtime);
                                controls.state.store(
                                    runtime_phase_state(generation, RuntimePhase::Ready),
                                    Ordering::Release,
                                );
                                let _ = runtime_event_tx.send(
                                    CodingRuntimeEvent::SessionChanged(changed.clone()),
                                );
                                let _ = runtime_event_tx.send(
                                    CodingRuntimeEvent::Reconfigured {
                                        operation: ReconfigureKind::RestoreSession,
                                    },
                                );
                                let _ = done.send(Ok(changed));
                            }
                            Err(candidate_error) => {
                                let persistence_succeeded = persisted.is_ok();
                                let restore_error = if persistence_succeeded {
                                    original.as_ref().and_then(|original| {
                                        restore_runtime_undo(
                                            &mut runtime,
                                            &snapshot,
                                            original,
                                            persisted.ok().flatten(),
                                        )
                                        .err()
                                    })
                                } else {
                                    None
                                };
                                let fail_close_reason = persistence_fail_close_reason(
                                    &candidate_error,
                                    restore_error.as_ref(),
                                );
                                if let Some(reason) = fail_close_reason {
                                    persistence_failure = Some(reason.clone());
                                    agent = None;
                                    agent_available = false;
                                    controls.state.store(
                                        runtime_phase_state(generation, RuntimePhase::Failed),
                                        Ordering::Release,
                                    );
                                    let _ = runtime_event_tx.send(CodingRuntimeEvent::Agent(
                                        AgentEvent::Error {
                                            message: format!(
                                                "conversation restore persistence failed; runtime stopped: {reason}"
                                            ),
                                            http_status: None,
                                            code: None,
                                        },
                                    ));
                                } else {
                                    match assemble_runtime_resources(&mut runtime) {
                                        Ok(rollback) => {
                                            agent = Some(rollback);
                                            agent_available = true;
                                            controls.state.store(
                                                runtime_phase_state(
                                                    generation,
                                                    RuntimePhase::Ready,
                                                ),
                                                Ordering::Release,
                                            );
                                        }
                                        Err(rollback_error) => {
                                            agent = None;
                                            agent_available = false;
                                            controls.state.store(
                                                runtime_phase_state(
                                                    generation,
                                                    RuntimePhase::Failed,
                                                ),
                                                Ordering::Release,
                                            );
                                            let _ = runtime_event_tx.send(
                                                CodingRuntimeEvent::Agent(AgentEvent::Error {
                                                    message: format!(
                                                        "conversation restore rollback failed: {rollback_error}"
                                                    ),
                                                    http_status: None,
                                                    code: None,
                                                }),
                                            );
                                        }
                                    }
                                }
                                resources = Some(runtime);
                                let detail = restore_error
                                    .map(|error| format!("; snapshot restore failed: {error}"))
                                    .unwrap_or_default();
                                let _ = done.send(Err(RuntimeError::ReconfigureFailed(format!(
                                    "{candidate_error}{detail}"
                                ))));
                            }
                        }
                    }
                    Some(CodingRuntimeControl::StartGoal { generation: request_generation, condition, done, recovery_tx }) => {
                        if !native_protocol || request_generation != generation || compaction_suspended {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        if resources.is_none() {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        }
                        if active_turn.is_some() && held_turn.is_none() {
                            let _ = done.send(Err(RuntimeError::Busy));
                            continue;
                        }
                        cancel_controllers_and_finish_held(
                            &mut goal,
                            &mut held_turn,
                            &mut active_turn,
                            &mut terminal_reason,
                            controls.state.as_ref(),
                            generation,
                            RuntimePhase::Ready,
                            &runtime_event_tx,
                            "superseded by /goal",
                        );
                        if let Some(runtime) = resources.as_ref() {
                            next_controller_id = next_controller_id.wrapping_add(1);
                            let controller_id = next_controller_id;
                            // Start immediately on the configured default so goal start never
                            // blocks the owner loop on a network round-trip. The round budget
                            // scales per plan (Pro 1000 → 300, Lite 800 → 240) from the account's
                            // live request quota, resolved OFF the loop and applied via a self-sent
                            // AdjustGoalRounds; env override wins and any miss keeps the default.
                            let next = GoalState::new(
                                controller_id,
                                condition,
                                runtime.config.goal_max_rounds,
                                runtime.config.goal_max_duration_secs,
                            );
                            let progress = next.progress();
                            if let Some(binding) = runtime.parts.session.as_ref() {
                                let val = serde_json::json!({
                                    "active": progress.active,
                                    "terminal": progress.terminal.map(|t| format!("{t:?}")),
                                    "phase": format!("{:?}", progress.phase),
                                    "round": progress.round,
                                    "max_rounds": progress.max_rounds,
                                    "elapsed_secs": progress.elapsed_secs,
                                    "condition": progress.condition,
                                    "last_reason": progress.last_reason,
                                });
                                let _ = binding.manager.save_session_doc_json(
                                    &binding.id,
                                    "goal",
                                    &val,
                                );
                            }
                            let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(progress));
                            goal = Some(next);
                            let _ = done.send(Ok(()));
                            // Only spawn the quota fetch when it could actually change the cap:
                            // an env override short-circuits to the default, and with no live
                            // rate-limit source there is nothing to derive from.
                            if crate::config::goal_max_rounds_env().is_none() {
                                if let Some(source) = runtime.parts.rate_limit_source().cloned() {
                                    let default = runtime.config.goal_max_rounds;
                                    let tx = recovery_tx.clone();
                                    tokio::spawn(async move {
                                        let max_rounds = resolve_goal_round_cap(Some(&source), default).await;
                                        if max_rounds != default {
                                            let _ = tx.send(CodingRuntimeControl::AdjustGoalRounds {
                                                generation: request_generation,
                                                controller_id,
                                                max_rounds,
                                            });
                                        }
                                    });
                                }
                            }
                        }
                    }
                    Some(CodingRuntimeControl::AdjustGoalRounds { generation: request_generation, controller_id, max_rounds }) => {
                        // Apply the live per-plan round budget resolved off the loop. Ignore
                        // it if a newer generation took over, the goal is gone, a different
                        // controller now owns it, or it already stopped.
                        if request_generation == generation {
                            if let Some(state) = goal.as_mut() {
                                if state.id == controller_id && state.active {
                                    state.set_round_cap(max_rounds);
                                    let _ = runtime_event_tx
                                        .send(CodingRuntimeEvent::GoalChanged(state.progress()));
                                }
                            }
                        }
                    }
                    Some(CodingRuntimeControl::StopGoal { generation: request_generation, done }) => {
                        if !native_protocol || request_generation != generation {
                            let _ = done.send(Err(RuntimeError::Unavailable));
                            continue;
                        }
                        if let Some(mut current) = goal.take() {
                            current.cancel.cancel();
                            current.finish(GoalTerminal::Cancelled, "cleared by user");
                            let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(current.progress()));
                        }
                        if let Some((turn_id, _, snapshot, stats)) =
                            held_turn.take(&runtime_event_tx)
                        {
                            if let Some(runtime) = resources.as_ref() {
                                runtime
                                    .parts
                                    .task_coordinator
                                    .clear_held_turn_and_discard_pulses();
                                runtime.parts.task_coordinator.set_turn_active(false);
                            }
                            active_turn = None;
                            active_turn_root_message_id = None;
                            cancel_pending = false;
                            cancel_deadline = None;
                            let _ = runtime_event_tx.send(CodingRuntimeEvent::TurnFinished(TurnCompletion::Completed {
                                turn_id, reason: StopReason::Cancelled, snapshot, stats,
                            }));
                            controls.state.store(runtime_phase_state(generation, RuntimePhase::Ready), Ordering::Release);
                        } else if active_turn.is_some() {
                            if request_cancel_snapshot(&agent) {
                                cancel_pending = true;
                                cancel_deadline = Some(
                                    tokio::time::Instant::now()
                                        + std::time::Duration::from_secs(4),
                                );
                                snapshot_in_flight = true;
                            } else {
                                agent_available = false;
                                controls.state.store(runtime_phase_state(generation, RuntimePhase::Failed), Ordering::Release);
                                let _ = done.send(Err(RuntimeError::DeliveryFailed));
                                continue;
                            }
                        }
                        let _ = done.send(Ok(()));
                    }
                    Some(CodingRuntimeControl::Shutdown { generation: request_generation }) => {
                        if let Some(task) = pulse_scheduler_task.take() {
                            task.abort();
                        }
                        if let Some(runtime) = resources.as_ref() {
                            runtime.parts.task_coordinator.set_turn_active(false);
                            runtime
                                .parts
                                .task_coordinator
                                .clear_held_turn_and_discard_pulses();
                            runtime
                                .parts
                                .bash_runtime
                                .cancel_tasks(CancelScope::TurnForegroundOnly);
                            if let Some(sid) = runtime.parts.bash_runtime.session_id() {
                                jeikcode_capabilities::tools::bash_runtime::cancel_tasks_for_session(
                                    &sid,
                                    CancelScope::TurnForegroundOnly,
                                );
                            }
                        }
                        if let Some(task) = next_prompt_task.take() {
                            task.abort();
                        }
                        if request_generation == generation {
                            controls.state.store(
                                runtime_phase_state(generation, RuntimePhase::ShuttingDown),
                                Ordering::Release,
                            );
                        }
                        if native_protocol {
                            fail_close_pending_requests(
                                &agent,
                                &mut pending_requests,
                                active_turn.is_some(),
                            );
                        }
                        let stop_report = stop_current_agent(
                            &mut agent,
                            &mut compactions,
                            &mut observed_tokens,
                            &runtime_event_tx,
                            CompactionInterruption::RuntimeShutdown,
                            resources
                                .as_ref()
                                .and_then(|runtime| runtime.parts.snapshot_persistence_status()),
                        )
                        .await;
                        forced_shutdown = stop_report.forced;
                        if native_protocol {
                            finish_stopped_native_turn(
                                &stop_report,
                                resources.as_ref(),
                                &mut active_turn,
                                &mut terminal_reason,
                                &mut turn_stats,
                                &mut conversation_revision,
                                &mut snapshot_waiters,
                                &runtime_event_tx,
                            );
                        }
                        let _ = fail_close_after_stopped_persistence(
                            &stop_report,
                            &mut goal,
                            &mut held_turn,
                            &mut active_turn,
                            &mut terminal_reason,
                            &mut turn_stats,
                            &mut conversation_revision,
                            &mut snapshot_waiters,
                            &mut agent_available,
                            controls.state.as_ref(),
                            generation,
                            &runtime_event_tx,
                        );
                        interrupt_queued_controls(
                            &mut controls,
                            &runtime_event_tx,
                            CompactionInterruption::RuntimeShutdown,
                        );
                        shutdown_was_handled = true;
                        exit_reason = RuntimeExitReason::ShutdownRequested;
                        break;
                    }
                    None => controls_open = false,
                },
                command = kernel_command_rx.recv() => match command {
                    Some(command) => {
                        let _ = send_agent_command(&agent, command);
                    }
                    None => break,
                },
                event = receive_agent_event(&mut agent) => match event {
                    Some(event) => {
                        if let AgentEvent::Compacted {
                            committed: true,
                            snapshot: Some(snapshot),
                            ..
                        } = &event
                        {
                            if let Some(runtime) = resources.as_mut() {
                                if runtime.parts.session.is_none() {
                                    runtime.parts.set_runtime_resume(snapshot.clone());
                                }
                            }
                        }
                        if matches!(
                            &event,
                            AgentEvent::Compacted {
                                committed: true,
                                ..
                            }
                        ) {
                            conversation_revision = conversation_revision.wrapping_add(1);
                        }
                        let uncertain_compaction = matches!(
                            &event,
                            AgentEvent::CompactionFailed { .. }
                        )
                        .then(|| {
                            resources.as_ref().and_then(|runtime| {
                                runtime.parts.take_snapshot_persistence_uncertain()
                            })
                        })
                        .flatten();
                        if matches!(
                            &event,
                            AgentEvent::Compacted { .. } | AgentEvent::CompactionFailed { .. }
                        ) {
                            if let Some(warning) = resources.as_ref().and_then(|runtime| {
                                runtime.parts.take_cost_persistence_warning()
                            }) {
                                let _ = runtime_event_tx
                                    .send(CodingRuntimeEvent::ControllerWarning(warning));
                            }
                        }
                        observe_runtime_telemetry(
                            &event,
                            resources.as_ref(),
                            &mut output_accumulator,
                        );
                        let event = handle_compaction_event(
                            event,
                            &mut compactions,
                            &mut observed_tokens,
                            Some(&mut latest_snapshot),
                            &runtime_event_tx,
                        );
                        if let Some(error) = uncertain_compaction {
                            persistence_failure = Some(error.clone());
                            let message = format!(
                                "compaction persistence became uncertain; runtime stopped: {error}"
                            );
                            pending_requests.clear();
                            terminal_reason = None;
                            held_turn.clear(&runtime_event_tx);
                            if let Some(mut state) = goal.take() {
                                state.cancel.cancel();
                                state.finish(
                                    GoalTerminal::Failed,
                                    "ended: compaction persistence became uncertain",
                                );
                                let _ = runtime_event_tx
                                    .send(CodingRuntimeEvent::GoalChanged(state.progress()));
                            }
                            for waiter in snapshot_waiters.drain(..) {
                                let _ = waiter.send(Err(RuntimeError::SnapshotUnavailable(
                                    message.clone(),
                                )));
                            }
                            let _ = runtime_event_tx.send(CodingRuntimeEvent::Agent(
                                AgentEvent::Error {
                                    message: message.clone(),
                                    http_status: None,
                                    code: None,
                                },
                            ));
                            if let Some(turn_id) = active_turn.take() {
                                let _ = runtime_event_tx.send(
                                    CodingRuntimeEvent::TurnFinished(
                                        TurnCompletion::SnapshotUnavailable {
                                            turn_id,
                                            reason: StopReason::ProviderError,
                                            error: RuntimeSnapshotError { message },
                                            stats: std::mem::take(&mut turn_stats),
                                        },
                                    ),
                                );
                            } else {
                                turn_stats = RuntimeTurnStats::default();
                            }
                            snapshot_in_flight = false;
                            let _ = send_agent_command(&agent, AgentCommand::Shutdown);
                            agent = None;
                            agent_available = false;
                            controls.state.store(
                                runtime_phase_state(generation, RuntimePhase::Failed),
                                Ordering::Release,
                            );
                            continue;
                        }
                        match event {
                        Some(event) if native_protocol => match event {
                            AgentEvent::Usage(meta) => {
                                observed_tokens = Some(context_occupancy_tokens(&meta));
                                turn_stats.turn_count = turn_stats.turn_count.saturating_add(1);
                                turn_stats.last_usage = Some(meta.clone());
                                let request_id = meta.request_id;
                                let breakdown = resources
                                    .as_ref()
                                    .and_then(|runtime| runtime.parts.context_breakdown_hook())
                                    .and_then(|hook| hook.latest())
                                    .map(|estimate| {
                                        crate::context::normalize_breakdown(
                                            estimate,
                                            context_occupancy_tokens(&meta),
                                        )
                                    });
                                let _ = runtime_event_tx.send(CodingRuntimeEvent::Agent(
                                    AgentEvent::Usage(meta),
                                ));
                                if let Some(breakdown) = breakdown {
                                    let _ = runtime_event_tx.send(
                                        CodingRuntimeEvent::ContextBreakdown {
                                            request_id,
                                            breakdown,
                                        },
                                    );
                                }
                            }
                            AgentEvent::Request { id, kind, payload } => {
                                // Auto is a runtime-owned execution mode, so approval bypass
                                // belongs at this common request boundary rather than in each
                                // driver. Do not publish an approval that has already been
                                // answered: otherwise WebUI/TUI/ACP can briefly render a stale
                                // prompt. Non-approval requests (notably request_user_input)
                                // must still round-trip through the driver.
                                let bypass_approval = kind == APPROVAL_KIND
                                    && resources.as_ref().is_some_and(|runtime| {
                                        runtime.parts.bypass_mode.load(Ordering::Acquire)
                                    });
                                if bypass_approval {
                                    let value = serde_json::to_value(ApprovalResponse::allow())
                                        .unwrap_or(serde_json::Value::Null);
                                    if send_agent_command(
                                        &agent,
                                        AgentCommand::Respond { id, value },
                                    ) {
                                        continue;
                                    }
                                    // Preserve the request if delivery failed. Normal owner
                                    // teardown will fail it closed; never claim success for a
                                    // response that did not reach the kernel.
                                }
                                let was_empty = pending_requests.is_empty();
                                pending_requests.insert(id, kind.clone());
                                if was_empty {
                                    if turn_paused_since.is_none() {
                                        turn_paused_since = Some(std::time::Instant::now());
                                    }
                                    if let Some(hook) =
                                        resources.as_ref().and_then(|r| r.parts.snapshot_hook())
                                    {
                                        hook.pause_turn_clock();
                                    }
                                }
                                if kind == APPROVAL_KIND {
                                    if let Some(runtime) = resources.as_ref() {
                                        if let Some(binding) = runtime.parts.session.as_ref() {
                                            if let Ok(approval) =
                                                serde_json::from_value::<ApprovalRequest>(payload.clone())
                                            {
                                                let args_val = serde_json::from_str(&approval.args)
                                                    .unwrap_or_else(|_| {
                                                        serde_json::Value::String(approval.args.clone())
                                                    });
                                                let pending = PendingPermission {
                                                    session_id: binding.id.clone(),
                                                    call_id: approval.call_id.clone(),
                                                    tool_name: approval.tool.clone(),
                                                    reason: "Requires approval".into(),
                                                    arguments: args_val,
                                                    created_at: std::time::SystemTime::now()
                                                        .duration_since(std::time::UNIX_EPOCH)
                                                        .map(|d| d.as_millis() as i64)
                                                        .unwrap_or(0),
                                                };
                                                let _ = binding
                                                    .manager
                                                    .save_pending_permission(&binding.id, &pending);
                                            }
                                        }
                                    }
                                }
                                controls.state.store(
                                    runtime_phase_state(
                                        generation,
                                        RuntimePhase::WaitingApproval,
                                    ),
                                    Ordering::Release,
                                );
                                let _ = runtime_event_tx.send(CodingRuntimeEvent::Request(
                                    RuntimeRequest {
                                        id,
                                        kind,
                                        payload,
                                        snapshot: resources
                                            .as_ref()
                                            .and_then(current_runtime_snapshot)
                                            .map(Arc::new),
                                    },
                                ));
                            }
                            AgentEvent::TurnComplete { reason } => {
                                if let Some(runtime) = resources.as_ref() {
                                    if let Some(binding) = runtime.parts.session.as_ref() {
                                        binding.manager.clear_pending_permission(&binding.id);
                                    }
                                }
                                let persistence_status = resources.as_ref().and_then(|runtime| {
                                    runtime.parts.snapshot_persistence_status()
                                });
                                emit_terminal_persistence_warnings(
                                    persistence_status.as_ref(),
                                    &runtime_event_tx,
                                );
                                if let Some(since) = turn_paused_since.take() {
                                    turn_paused_total =
                                        turn_paused_total.saturating_add(since.elapsed());
                                }
                                turn_stats.duration = turn_started_at
                                    .take()
                                    .map(|started| started.elapsed().saturating_sub(turn_paused_total))
                                    .unwrap_or_default();
                                turn_paused_total = std::time::Duration::ZERO;
                                if let Some(error) = resources.as_ref().and_then(|runtime| {
                                    runtime.parts.take_snapshot_persistence_uncertain()
                                }) {
                                    persistence_failure = Some(error.clone());
                                    let turn_id = active_turn.take().unwrap_or_default();
                                    active_turn_root_message_id = None;
                                    terminal_reason = None;
                                    pending_requests.clear();
                                    if let Some(mut state) = goal.take() {
                                        state.cancel.cancel();
                                        state.finish(
                                            GoalTerminal::Failed,
                                            "ended: session persistence became uncertain",
                                        );
                                        let _ = runtime_event_tx.send(
                                            CodingRuntimeEvent::GoalChanged(state.progress()),
                                        );
                                    }
                                    let message = format!(
                                        "session persistence became uncertain; runtime stopped: {error}"
                                    );
                                    for waiter in snapshot_waiters.drain(..) {
                                        let _ = waiter.send(Err(RuntimeError::SnapshotUnavailable(
                                            message.clone(),
                                        )));
                                    }
                                    let _ = runtime_event_tx.send(CodingRuntimeEvent::Agent(
                                        AgentEvent::Error {
                                            message: message.clone(),
                                            http_status: None,
                                            code: None,
                                        },
                                    ));
                                    let _ = runtime_event_tx.send(
                                        CodingRuntimeEvent::TurnFinished(
                                            TurnCompletion::SnapshotUnavailable {
                                                turn_id,
                                                reason: StopReason::ProviderError,
                                                error: RuntimeSnapshotError { message },
                                                stats: std::mem::take(&mut turn_stats),
                                            },
                                        ),
                                    );
                                    snapshot_in_flight = false;
                                    let _ = send_agent_command(&agent, AgentCommand::Shutdown);
                                    agent = None;
                                    agent_available = false;
                                    controls.state.store(
                                        runtime_phase_state(generation, RuntimePhase::Failed),
                                        Ordering::Release,
                                    );
                                    continue;
                                }
                                terminal_reason = Some(reason);
                                if !snapshot_in_flight {
                                    if send_agent_command(&agent, AgentCommand::Snapshot) {
                                        snapshot_in_flight = true;
                                    } else {
                                        let turn_id = active_turn.take().unwrap_or_default();
                                        active_turn_root_message_id = None;
                                        terminal_reason = None;
                                        pending_requests.clear();
                                        if let Some(mut state) = goal.take() {
                                            state.cancel.cancel();
                                            state.finish(
                                                GoalTerminal::Failed,
                                                "ended: kernel snapshot command delivery failed",
                                            );
                                            let _ = runtime_event_tx.send(
                                                CodingRuntimeEvent::GoalChanged(state.progress()),
                                            );
                                        }
                                        let error = RuntimeSnapshotError {
                                            message: "kernel snapshot command delivery failed".into(),
                                        };
                                        let unavailable = RuntimeError::SnapshotUnavailable(
                                            error.message.clone(),
                                        );
                                        for waiter in snapshot_waiters.drain(..) {
                                            let _ = waiter.send(Err(unavailable.clone()));
                                        }
                                        let stats = std::mem::take(&mut turn_stats);
                                        let _ = runtime_event_tx.send(
                                            CodingRuntimeEvent::TurnFinished(
                                                TurnCompletion::SnapshotUnavailable {
                                                    turn_id,
                                                    reason: StopReason::ProviderError,
                                                    error,
                                                    stats,
                                                },
                                            ),
                                        );
                                        agent_available = false;
                                        controls.state.store(
                                            runtime_phase_state(
                                                generation,
                                                RuntimePhase::Failed,
                                            ),
                                            Ordering::Release,
                                        );
                                    }
                                }
                            }
                            AgentEvent::Snapshot { snapshot } => {
                                snapshot_in_flight = false;
                                if terminal_reason.is_some() || cancel_pending {
                                    conversation_revision = conversation_revision.wrapping_add(1);
                                }
                                if let Some(runtime) = resources.as_mut() {
                                    if runtime.parts.session.is_none() {
                                        runtime.parts.set_runtime_resume(snapshot.clone());
                                    }
                                }
                                let snapshot = Arc::new(snapshot);
                                latest_snapshot = Some(snapshot.clone());
                                let undo_snapshot = resources
                                    .as_ref()
                                    .and_then(current_runtime_snapshot)
                                    .map(Arc::new)
                                    .unwrap_or_else(|| snapshot.clone());
                                for waiter in snapshot_waiters.drain(..) {
                                    let _ = waiter.send(Ok(RuntimeSnapshotReceipt {
                                        snapshot: snapshot.clone(),
                                        undo_snapshot: undo_snapshot.clone(),
                                        revision: conversation_revision,
                                    }));
                                }
                                if let Some(reason) = terminal_reason
                                    .take()
                                    .or_else(|| cancel_pending.then_some(StopReason::Cancelled))
                                {
                                    cancel_pending = false;
                                    cancel_deadline = None;
                                    pending_requests.clear();
                                    let stats = std::mem::take(&mut turn_stats);
                                    let turn_id = active_turn.unwrap_or_default();
                                    let mut completion_reason = reason;
                                    // Retry only when the early (first-submit) attempt
                                    // already finished without setting ai_named. The
                                    // shared flight gate refuses overlapping tries.
                                    if reason != StopReason::Cancelled {
                                        let working_dir = resources
                                            .as_ref()
                                            .map(|runtime| runtime.config.working_dir.as_path())
                                            .unwrap_or_else(|| std::path::Path::new(""));
                                        if let Some(conversation) =
                                            crate::session_title::first_exchange_text_in(
                                                &snapshot.messages,
                                                working_dir,
                                            )
                                        {
                                            let _ = try_spawn_ai_session_title(
                                                &resources,
                                                &session_name_tx,
                                                generation,
                                                conversation,
                                            );
                                        }
                                    }
                                    if let Some(state) = goal.as_mut().filter(|state| state.active) {
                                        if let Some(meta) = stats.last_usage.as_ref() {
                                            state.tokens_used = state.tokens_used.saturating_add(
                                                (meta.tokens.prompt + meta.tokens.completion) as u64,
                                            );
                                        }
                                        // Keep one bounded runtime-owned recap. It survives
                                        // replacement of the conversation and is attached once
                                        // to a real recovery submit; it is deliberately not copied
                                        // into every synthetic continuation.
                                        state.update_progress_recap(summarize_for_goal(
                                            &snapshot.messages,
                                            state.last_reason.as_deref(),
                                        ));
                                        let stop_reason = state.cap_reached();
                                        let evaluate = matches!(
                                            reason,
                                            StopReason::Stopped
                                                | StopReason::MaxContinuations
                                                | StopReason::MaxRounds
                                        );
                                        let recoverable = matches!(
                                            reason,
                                            StopReason::Timeout | StopReason::ProviderError
                                        );
                                        let mut keep_goal_registered = false;
                                        if let Some(why) = stop_reason {
                                            // A cap fired (round budget, or the optional time cap).
                                            // This is "ran out of budget", NOT "the evaluator judged
                                            // the work unfinished" — the note names the budget and
                                            // how to continue, and never claims "goal not met".
                                            let note = goal_cap_stop_note(why, state.max_rounds);
                                            state.pause_at_cap(note.clone());
                                            keep_goal_registered = true;
                                            completion_reason = match why {
                                                "round limit" => StopReason::MaxRounds,
                                                "time limit" => StopReason::Timeout,
                                                _ => StopReason::ProviderError,
                                            };
                                            let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(state.progress()));
                                            let _ = runtime_event_tx.send(CodingRuntimeEvent::ControllerWarning(format!("goal {note}")));
                                        } else if evaluate {
                                            state.unproductive = 0;
                                            let condition = state.condition.clone();
                                            let controller_id = state.id;
                                            let cancel = state.cancel.clone();
                                            let summary = summarize_for_goal(
                                                &snapshot.messages,
                                                state.last_reason.as_deref(),
                                            );
                                            let provider = resources.as_ref().and_then(|runtime| {
                                                let session_id = runtime.parts.session.as_ref().map(|binding| binding.id.as_str());
                                                build_goal_evaluator_provider(
                                                    &runtime.provider_factory,
                                                    &runtime.config,
                                                    session_id,
                                                )
                                                .ok()
                                            });
                                            held_turn.enter_controller_hold(
                                                (turn_id, reason, snapshot.clone(), stats),
                                                &runtime_event_tx,
                                            );
                                            let tx = goal_eval_tx.clone();
                                            let eval_session_meta = resources.as_ref().and_then(|runtime| {
                                                let binding = runtime.parts.session.as_ref()?;
                                                Some((binding.manager.root().to_path_buf(), binding.id.clone()))
                                            });
                                            if let Some(provider) = provider {
                                                tokio::spawn(async move {
                                                    let eval_started = std::time::Instant::now();
                                                    let inner = tokio::spawn(async move {
                                                        evaluate_goal(generation, controller_id, provider, condition, summary, cancel).await
                                                    });
                                                    let outcome = match inner.await {
                                                        Ok(outcome) => outcome,
                                                        Err(_) => EvalOutcome {
                                                            generation,
                                                            controller_id,
                                                            result: GoalResult::Error(
                                                                "evaluator task failed".into(),
                                                            ),
                                                            usage: None,
                                                        },
                                                    };
                                                    if let Some((root, sid)) = eval_session_meta {
                                                        if let Ok(db) = jeikcode_capabilities::session::telemetry_db::TelemetryDb::for_sessions_root(&root) {
                                                            let (status, err) = match &outcome.result {
                                                                GoalResult::Met(_) => ("met", None),
                                                                GoalResult::NotMet(_) => ("not_met", None),
                                                                GoalResult::Error(e) => ("error", Some(e.clone())),
                                                            };
                                                            db.record_named_event(
                                                                &sid,
                                                                "goal_eval",
                                                                "evaluate",
                                                                status,
                                                                eval_started.elapsed().as_millis() as u64,
                                                                0,
                                                                None,
                                                                err,
                                                                serde_json::json!({
                                                                    "generation": outcome.generation,
                                                                    "controller_id": outcome.controller_id,
                                                                    "tokens_in": outcome.usage.map(|u| u.prompt),
                                                                    "tokens_out": outcome.usage.map(|u| u.completion),
                                                                }),
                                                            );
                                                        }
                                                    }
                                                    let _ = tx.send(outcome);
                                                });
                                                continue;
                                            }
                                            let _ = tx.send(EvalOutcome {
                                                generation,
                                                controller_id,
                                                result: GoalResult::Error("could not build evaluator provider".into()),
                                                usage: None,
                                            });
                                            continue;
                                        } else if recoverable {
                                            state.unproductive = state.unproductive.saturating_add(1);
                                            if state.unproductive < MAX_UNPRODUCTIVE {
                                                state.round = state.round.saturating_add(1);
                                                state.last_reason = Some(format!("round ended: {reason:?}"));
                                                let text = goal_continuation_message(
                                                    state.last_reason.as_deref().unwrap_or("round failed"),
                                                    &state.condition,
                                                );
                                                held_turn.clear(&runtime_event_tx);
                                                if send_agent_command(
                                                    &agent,
                                                    AgentCommand::SendSyntheticMessage {
                                                        text,
                                                        system_event: None,
                                                        turn_root_message_id: None,
                                                    },
                                                ) {
                                                    let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(state.progress()));
                                                    continue;
                                                }
                                                agent_available = false;
                                                state.cancel.cancel();
                                                state.finish(
                                                    GoalTerminal::Failed,
                                                    "continuation dispatch failed",
                                                );
                                                let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(state.progress()));
                                                let _ = runtime_event_tx.send(CodingRuntimeEvent::ControllerWarning(
                                                    "goal stopped: continuation dispatch failed".into(),
                                                ));
                                                goal = None;
                                                active_turn = None;
                                                active_turn_root_message_id = None;
                                                let _ = runtime_event_tx.send(
                                                    CodingRuntimeEvent::TurnFinished(
                                                        TurnCompletion::Completed {
                                                            turn_id,
                                                            reason: StopReason::ProviderError,
                                                            snapshot,
                                                            stats,
                                                        },
                                                    ),
                                                );
                                                controls.state.store(
                                                    runtime_phase_state(
                                                        generation,
                                                        RuntimePhase::Failed,
                                                    ),
                                                    Ordering::Release,
                                                );
                                                continue;
                                            } else {
                                                // The stop reason does not distinguish a full context
                                                // from network/provider failures. Preserve the goal and
                                                // describe both recovery paths instead of falsely
                                                // prescribing `/compact` for every provider outage.
                                                state.pause_for_recovery(
                                                    "paused after repeated provider/timeout failures; check provider/network status, or run /compact if the context is full, then send a message to continue",
                                                );
                                                keep_goal_registered = true;
                                                held_turn.clear(&runtime_event_tx);
                                                completion_reason = StopReason::ProviderError;
                                                let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(state.progress()));
                                                let _ = runtime_event_tx.send(CodingRuntimeEvent::ControllerWarning("goal paused after repeated provider/timeout failures — check provider/network status, or run /compact if context is full, then continue".into()));
                                            }
                                        } else {
                                            state.finish(
                                                GoalTerminal::Failed,
                                                format!("ended: {reason:?}"),
                                            );
                                            let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(state.progress()));
                                        }
                                        if !keep_goal_registered {
                                            goal = None;
                                        }
                                    }
                                    if completion_reason == StopReason::Stopped {
                                        if let Some(coord) = resources
                                            .as_ref()
                                            .map(|runtime| Arc::clone(&runtime.parts.task_coordinator))
                                        {
                                            if coord.has_running_waitable()
                                                || coord.has_pending_interrupts()
                                            {
                                                if active_turn_root_message_id.is_none() {
                                                    active_turn_root_message_id = snapshot
                                                        .messages
                                                        .iter()
                                                        .rev()
                                                        .filter(|m| {
                                                            matches!(m.role, Role::User)
                                                                && !m.synthetic
                                                                && m.system_event.is_none()
                                                        })
                                                        .find_map(|m| m.id.clone());
                                                }
                                                match coord.try_enter_held_turn() {
                                                    Ok(()) => {
                                                        held_turn.enter_sleep(
                                                            (turn_id, reason, snapshot.clone(), stats),
                                                            &runtime_event_tx,
                                                        );
                                                        continue;
                                                    }
                                                    Err(drained) if !drained.is_empty() => {
                                                        if let Some(cmd) =
                                                            build_system_events_command(
                                                                &drained,
                                                                active_turn_root_message_id.clone(),
                                                            )
                                                        {
                                                            if send_agent_command(&agent, cmd) {
                                                                held_turn.clear(&runtime_event_tx);
                                                                terminal_reason = None;
                                                                turn_stats =
                                                                    RuntimeTurnStats::default();
                                                                continue;
                                                            }
                                                        }
                                                        agent_available = false;
                                                        active_turn = None;
                                                        active_turn_root_message_id = None;
                                                        let _ = runtime_event_tx.send(
                                                            CodingRuntimeEvent::TurnFinished(
                                                                TurnCompletion::Completed {
                                                                    turn_id,
                                                                    reason: StopReason::ProviderError,
                                                                    snapshot,
                                                                    stats,
                                                                },
                                                            ),
                                                        );
                                                        controls.state.store(
                                                            runtime_phase_state(
                                                                generation,
                                                                RuntimePhase::Failed,
                                                            ),
                                                            Ordering::Release,
                                                        );
                                                        continue;
                                                    }
                                                    Err(_) => {}
                                                }
                                            }
                                        }
                                    }
                                    active_turn = None;
                                    active_turn_root_message_id = None;
                                    if completion_reason == StopReason::Stopped
                                        && resources.as_ref().is_some_and(|runtime| {
                                            runtime.config.next_prompt_suggestions
                                        })
                                    {
                                        if let Some(task) = next_prompt_task.take() {
                                            task.abort();
                                        }
                                        let provider = resources.as_ref().and_then(|runtime| {
                                            let session_id = runtime
                                                .parts
                                                .session
                                                .as_ref()
                                                .map(|binding| binding.id.as_str());
                                            runtime
                                                .provider_factory
                                                .build(&runtime.config, session_id)
                                                .ok()
                                        });
                                        if let Some(provider) = provider {
                                            let tx = next_prompt_tx.clone();
                                            let messages = snapshot.messages.clone();
                                            let suggestion_generation = generation;
                                            let suggestion_revision = conversation_revision;
                                            let suggestion_session_id = resources
                                                .as_ref()
                                                .and_then(|runtime| runtime.parts.session.as_ref())
                                                .map(|binding| binding.id.clone());
                                            next_prompt_task = Some(tokio::spawn(async move {
                                                if let Some(text) = crate::next_prompt_suggestion::generate_next_prompt_suggestion(
                                                    provider,
                                                    &messages,
                                                )
                                                .await
                                                {
                                                    let _ = tx.send(NextPromptSuggestionOutcome {
                                                        generation: suggestion_generation,
                                                        revision: suggestion_revision,
                                                        session_id: suggestion_session_id,
                                                        turn_id,
                                                        text,
                                                    });
                                                }
                                            }));
                                        }
                                    }
                                    if completion_reason == StopReason::Stopped
                                        && queued_continuation_turns > 0
                                    {
                                        queued_continuation_turns -= 1;
                                        let _ = runtime_event_tx.send(
                                            CodingRuntimeEvent::TurnContinuationPending {
                                                turn_id,
                                            },
                                        );
                                    } else {
                                        queued_continuation_turns = 0;
                                    }
                                    let _ = runtime_event_tx.send(
                                        CodingRuntimeEvent::TurnFinished(
                                            TurnCompletion::Completed {
                                                turn_id,
                                                reason: completion_reason,
                                                snapshot,
                                                stats,
                                            },
                                        ),
                                    );
                                    controls.state.store(
                                        runtime_phase_state(generation, RuntimePhase::Ready),
                                        Ordering::Release,
                                    );
                                }
                            }
                            AgentEvent::SteerContinuationQueued { count } => {
                                queued_continuation_turns =
                                    queued_continuation_turns.saturating_add(count);
                            }
                            AgentEvent::TurnStarted => {
                                turn_started_at = Some(std::time::Instant::now());
                                if active_turn.is_none() {
                                    next_turn_id = next_turn_id.wrapping_add(1);
                                    active_turn = Some(next_turn_id);
                                    turn_stats = RuntimeTurnStats::default();
                                    turn_paused_since = None;
                                    turn_paused_total = std::time::Duration::ZERO;
                                } else {
                                    queued_continuation_turns =
                                        queued_continuation_turns.saturating_sub(1);
                                }
                                controls.state.store(
                                    runtime_phase_state(generation, RuntimePhase::InTurn),
                                    Ordering::Release,
                                );
                                let _ = runtime_event_tx.send(CodingRuntimeEvent::Agent(
                                    AgentEvent::TurnStarted,
                                ));
                            }
                            event @ AgentEvent::UserMessage { .. } => {
                                if active_turn_root_message_id.is_none() {
                                    if let AgentEvent::UserMessage { ref message_id, .. } = event {
                                        active_turn_root_message_id = Some(message_id.clone());
                                    }
                                }
                                let _ = runtime_event_tx.send(CodingRuntimeEvent::Agent(event));
                            }
                            event @ AgentEvent::ToolStarted { .. } => {
                                turn_stats.tool_call_count =
                                    turn_stats.tool_call_count.saturating_add(1);
                                let _ = runtime_event_tx.send(CodingRuntimeEvent::Agent(event));
                            }
                            event => {
                                let _ = runtime_event_tx.send(CodingRuntimeEvent::Agent(event));
                            }
                        },
                        Some(event @ AgentEvent::Usage(_)) => {
                            let mut request_id = 0;
                            let mut breakdown = None;
                            if let AgentEvent::Usage(meta) = &event {
                                observed_tokens = Some(context_occupancy_tokens(meta));
                                request_id = meta.request_id;
                                breakdown = resources
                                    .as_ref()
                                    .and_then(|runtime| runtime.parts.context_breakdown_hook())
                                    .and_then(|hook| hook.latest())
                                    .map(|estimate| {
                                        crate::context::normalize_breakdown(
                                            estimate,
                                            context_occupancy_tokens(meta),
                                        )
                                    });
                            }
                            if kernel_event_tx.send(event).is_err() {
                                break;
                            }
                            if let Some(breakdown) = breakdown {
                                let _ = runtime_event_tx.send(
                                    CodingRuntimeEvent::ContextBreakdown {
                                        request_id,
                                        breakdown,
                                    },
                                );
                            }
                        }
                        Some(event) => {
                            if kernel_event_tx.send(event).is_err() {
                                break;
                            }
                        }
                            None => {}
                        }
                    },
                    None => {
                        if native_protocol {
                            let message = "kernel event stream closed before snapshot terminal";
                            let unavailable = RuntimeError::SnapshotUnavailable(message.into());
                            for waiter in snapshot_waiters.drain(..) {
                                let _ = waiter.send(Err(unavailable.clone()));
                            }
                            if let Some(mut state) = goal.take() {
                                state.cancel.cancel();
                                state.finish(
                                    GoalTerminal::Failed,
                                    "ended: kernel event stream closed",
                                );
                                let _ = runtime_event_tx
                                    .send(CodingRuntimeEvent::GoalChanged(state.progress()));
                            }
                            if let Some(turn_id) = active_turn.take() {
                                let reason = terminal_reason
                                    .take()
                                    .unwrap_or(StopReason::ProviderError);
                                let _ = runtime_event_tx.send(
                                    CodingRuntimeEvent::TurnFinished(
                                        TurnCompletion::SnapshotUnavailable {
                                            turn_id,
                                            reason,
                                            error: RuntimeSnapshotError {
                                                message: message.into(),
                                            },
                                            stats: std::mem::take(&mut turn_stats),
                                        },
                                    ),
                                );
                            }
                        }
                        break;
                    },
                },
            }
        }
        if let Some(task) = pulse_scheduler_task.take() {
            task.abort();
        }
        if let Some(task) = next_prompt_task.take() {
            task.abort();
        }
        controls.state.store(
            runtime_phase_state(generation, RuntimePhase::Stopped),
            Ordering::Release,
        );
        for waiter in snapshot_waiters.drain(..) {
            let _ = waiter.send(Err(RuntimeError::Unavailable));
        }
        interrupt_queued_controls(
            &mut controls,
            &runtime_event_tx,
            CompactionInterruption::RuntimeShutdown,
        );
        if !shutdown_was_handled {
            let stop_report = stop_current_agent(
                &mut agent,
                &mut compactions,
                &mut observed_tokens,
                &runtime_event_tx,
                CompactionInterruption::RuntimeShutdown,
                resources
                    .as_ref()
                    .and_then(|runtime| runtime.parts.snapshot_persistence_status()),
            )
            .await;
            forced_shutdown = stop_report.forced;
            let _ = fail_close_after_stopped_persistence(
                &stop_report,
                &mut goal,
                &mut held_turn,
                &mut active_turn,
                &mut terminal_reason,
                &mut turn_stats,
                &mut conversation_revision,
                &mut snapshot_waiters,
                &mut agent_available,
                controls.state.as_ref(),
                generation,
                &runtime_event_tx,
            );
            controls.state.store(
                runtime_phase_state(generation, RuntimePhase::Stopped),
                Ordering::Release,
            );
        }
        // Release the active-session lease before publishing the shutdown terminal,
        // so a caller may safely start a replacement immediately after `shutdown`.
        // 先清空尚未消费的热切换候选（不影响 self.current() 和后台预压缩），再释放会话租约。
        if let Some(swap) = resources
            .as_ref()
            .and_then(|runtime| runtime.parts.primary_provider_swap.as_ref())
        {
            swap.clear_pending();
        }
        drop(resources);
        controls.terminal_tx.send_replace(Some(RuntimeExit {
            reason: exit_reason,
            forced: forced_shutdown,
        }));
    });

    KernelRuntimeAdapter {
        commands: kernel_command_tx,
        events: kernel_event_rx,
        owner_tx,
        owner_task,
    }
}

fn emit_compaction_interrupted(
    runtime_event_tx: &RuntimeEventEmitter,
    trigger: CompactTrigger,
    reason: CompactionInterruption,
) {
    let _ = runtime_event_tx.send(CodingRuntimeEvent::CompactionFinished {
        completion: CompactionCompletion::Interrupted { trigger, reason },
    });
}

fn interrupt_queued_controls(
    controls: &mut CodingRuntimeControlReceiver,
    runtime_event_tx: &RuntimeEventEmitter,
    reason: CompactionInterruption,
) {
    // Closing first linearizes shutdown against a sender that read the previous
    // available generation but has not reached `send` yet: later sends fail, while
    // everything already accepted remains drainable here.
    controls.rx.close();
    while let Ok(control) = controls.rx.try_recv() {
        reject_runtime_control(control, runtime_event_tx, reason);
    }
}

fn reject_runtime_control(
    control: CodingRuntimeControl,
    runtime_event_tx: &RuntimeEventEmitter,
    reason: CompactionInterruption,
) {
    match control {
        CodingRuntimeControl::Compact { focus, .. } => {
            emit_compaction_interrupted(runtime_event_tx, CompactTrigger::Manual { focus }, reason)
        }
        CodingRuntimeControl::Shutdown { .. } => {}
        // Fire-and-forget self-send with no waiter: nothing to fail-close.
        CodingRuntimeControl::AdjustGoalRounds { .. } => {}
        CodingRuntimeControl::Submit { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::CancelWithTerminalCheck { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::Respond { done, .. }
        | CodingRuntimeControl::Cancel { done, .. }
        | CodingRuntimeControl::CancelSteer { done, .. }
        | CodingRuntimeControl::PauseGoal { done, .. }
        | CodingRuntimeControl::SetMode { done, .. }
        | CodingRuntimeControl::QueueLocalContext { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::WaitMcpReady { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::Snapshot { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::ContextStats { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::McpStatus { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::McpTools { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::WithdrawMcpTools { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::ReassembleProvider { done, .. }
        | CodingRuntimeControl::DeactivateProvider { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::SwapProviderForNextRound { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::Reprepare { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::ApplyUndo { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::RewindCatalog { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::BeginRewind { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::FinishRewind { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::RestoreSnapshot { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
        CodingRuntimeControl::StartGoal { done, .. }
        | CodingRuntimeControl::StopGoal { done, .. } => {
            let _ = done.send(Err(RuntimeError::Unavailable));
        }
    }
}

fn fail_close_pending_requests(
    agent: &Option<AgentHandle>,
    pending_requests: &mut BTreeMap<RequestId, String>,
    cancel_turn: bool,
) {
    if let Some(agent) = agent.as_ref() {
        for id in pending_requests.keys().copied() {
            let _ = agent.commands.send(AgentCommand::Respond {
                id,
                value: serde_json::Value::Null,
            });
        }
        if cancel_turn {
            let _ = agent.commands.send(AgentCommand::Cancel);
        }
    }
    pending_requests.clear();
}

fn send_agent_command(agent: &Option<AgentHandle>, command: AgentCommand) -> bool {
    agent
        .as_ref()
        .is_some_and(|agent| agent.commands.send(command).is_ok())
}

fn request_cancel_snapshot(agent: &Option<AgentHandle>) -> bool {
    send_agent_command(agent, AgentCommand::Cancel)
        && send_agent_command(agent, AgentCommand::Snapshot)
}

fn format_vitals_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn format_vitals_line(v: &jeikcode_capabilities::tools::PulseVitalsReport) -> String {
    let mut parts: Vec<String> = Vec::new();
    match v.cpu_busy_now {
        Some(true) => parts.push("CPU active".to_string()),
        Some(false) => parts.push("CPU idle (sleeping/waiting)".to_string()),
        None => parts.push(if v.alive {
            "process alive".to_string()
        } else {
            "process tree exited".to_string()
        }),
    }
    if let Some(cpu_ms) = v.interval_cpu_ms {
        parts.push(format!("interval CPU +{:.1}s", cpu_ms as f64 / 1000.0));
    }
    if let Some(io_bytes) = v.interval_io_bytes {
        parts.push(format!("interval I/O +{}", format_vitals_bytes(io_bytes)));
    }
    if let Some(procs) = v.active_processes {
        parts.push(format!("active processes: {procs}"));
    }
    parts.join(" | ")
}

const PULSE_TAIL_LINES: usize = 5;
const PULSE_OVERFLOW_LINE_THRESHOLD: u64 = 2000;
const PULSE_SUMMARY_MAX_BYTES: usize = 4096;
const PULSE_TAIL_LINE_MAX_CHARS: usize = 500;

fn truncate_chars(line: &str, max_chars: usize) -> String {
    if line.chars().count() <= max_chars {
        line.to_string()
    } else {
        let mut out: String = line.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn cap_pulse_summary_bytes(mut summary: String, max_bytes: usize) -> String {
    if summary.len() <= max_bytes {
        return summary;
    }
    const MARKER: &str =
        "\n  - [snapshot truncated to fit context budget; read log for full output]";
    let budget = max_bytes.saturating_sub(MARKER.len());
    let mut cut = budget;
    while cut > 0 && !summary.is_char_boundary(cut) {
        cut -= 1;
    }
    summary.truncate(cut);
    summary.push_str(MARKER);
    summary
}

fn format_pulse_progress_summary(
    task_id: &str,
    elapsed_secs: u64,
    pid: u32,
    log_path: Option<&str>,
    prev_line: u64,
    total_lines: u64,
    tail: &[String],
    vitals: Option<&jeikcode_capabilities::tools::PulseVitalsReport>,
) -> (String, String) {
    let elapsed_str = format_duration_compact(elapsed_secs);
    let log_display = log_path.unwrap_or("(in-memory log only)");
    let delta_count = total_lines.saturating_sub(prev_line);
    let vitals_suffix = vitals
        .map(|v| format!(" | {}", format_vitals_line(v)))
        .unwrap_or_default();
    let progress_summary = if delta_count == 0 {
        format!(
            "Task [{task_id}] running {elapsed_str} (PID {pid}), 0 new log lines (total lines {total_lines}){vitals_suffix}."
        )
    } else {
        format!(
            "Task [{task_id}] running {elapsed_str} (PID {pid}), {delta_count} new log lines (lines {}..{}){vitals_suffix}.",
            prev_line.saturating_add(1).min(total_lines),
            total_lines
        )
    };
    let mut summary =
        format!("- Task [{task_id}] | PID {pid} | Elapsed {elapsed_str} | Log: `{log_display}`\n");
    if let Some(v) = vitals {
        summary.push_str(&format!("  - Process Vitals: {}\n", format_vitals_line(v)));
    }
    if delta_count == 0 {
        summary.push_str(&format!(
            "  - Incremental Output: 0 new lines since last check (total lines: {total_lines})."
        ));
    } else {
        summary.push_str(&format!(
            "  - Incremental Output: {delta_count} new lines (showing last {}):\n",
            tail.len()
        ));
        if delta_count > PULSE_OVERFLOW_LINE_THRESHOLD {
            summary.push_str(&format!(
                "  - Overflow: {delta_count} new lines this cycle (> {PULSE_OVERFLOW_LINE_THRESHOLD}); only the latest {} are shown; read the log for the rest.\n",
                tail.len()
            ));
        }
        for line in tail {
            summary.push_str("    ");
            summary.push_str(&truncate_chars(line, PULSE_TAIL_LINE_MAX_CHARS));
            summary.push('\n');
        }
    }
    (
        progress_summary,
        cap_pulse_summary_bytes(summary.trim_end().to_string(), PULSE_SUMMARY_MAX_BYTES),
    )
}

#[cfg(test)]
mod pulse_summary_tests {
    use super::*;

    #[test]
    fn pulse_snapshot_marks_overflow_and_stays_within_budget() {
        let tail: Vec<String> = (0..PULSE_TAIL_LINES)
            .map(|i| format!("line-{i}-{}", "x".repeat(600)))
            .collect();
        let (_, summary) = format_pulse_progress_summary(
            "job_a",
            120,
            42,
            Some("/tmp/job_a.log"),
            100,
            4320,
            &tail,
            None,
        );
        assert!(summary.contains("Overflow: 4220"), "{summary}");
        assert!(summary.contains("showing last 5"), "{summary}");
        assert!(summary.len() <= PULSE_SUMMARY_MAX_BYTES);
        assert!(summary.len() <= 4096);
    }

    #[test]
    fn pulse_snapshot_reports_only_incremental_count() {
        let tail = vec!["new line".to_string()];
        let (progress, summary) =
            format_pulse_progress_summary("job_a", 120, 42, None, 100, 105, &tail, None);
        assert!(progress.contains("5 new log lines"), "{progress}");
        assert!(summary.contains("5 new lines"), "{summary}");
        assert!(summary.contains("new line"), "{summary}");
    }
}

fn spawn_pulse_scheduler(
    coord: Arc<TaskCoordinator>,
    bash_runtime: Arc<BashRuntimeState>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            // 在读取截止时刻前注册 notified，避免脉冲调度窗口内丢失唤醒通知。
            let notified = coord.scheduler_notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let pulse_deadline = coord.next_sleep_pulse_deadline();
            let held_now = coord.current_held_epoch().is_some();
            let running: Vec<_> = coord
                .running_promoted_snapshot()
                .into_iter()
                .filter(|t| !t.kill.is_cancelled())
                .collect();

            let warn_deadline = if held_now {
                running
                    .iter()
                    .filter(|t| !t.warning_sent && t.hard_limit_secs > 180)
                    .map(|t| {
                        t.started_at
                            + std::time::Duration::from_secs(t.hard_limit_secs.saturating_sub(120))
                    })
                    .min()
            } else {
                None
            };

            let kill_deadline = running
                .iter()
                .filter(|t| t.hard_limit_secs > 0)
                .map(|t| t.started_at + std::time::Duration::from_secs(t.hard_limit_secs))
                .min();

            let earliest = [pulse_deadline, warn_deadline, kill_deadline]
                .into_iter()
                .flatten()
                .min();

            let Some(deadline) = earliest else {
                notified.await;
                continue;
            };

            tokio::select! {
                _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {}
                _ = &mut notified => { continue; }
            }

            let snapshot_now: Vec<_> = coord
                .running_promoted_snapshot()
                .into_iter()
                .filter(|t| !t.kill.is_cancelled())
                .collect();

            // 1. 硬上限超时裁决（锁外标记并取消子进程）
            for t in &snapshot_now {
                let elapsed = t.started_at.elapsed().as_secs();
                if t.hard_limit_secs > 0 && elapsed >= t.hard_limit_secs {
                    if let Some(live) = bash_runtime.find_live_bash_by_task_id(&t.task_id) {
                        live.timed_out.store(true, Ordering::SeqCst);
                        live.kill.cancel();
                    }
                    t.kill.cancel();
                }
            }

            let mut pending_batch: Vec<InterruptEvent> = Vec::new();
            let active_held_epoch = coord.current_held_epoch();

            // 2. 仅在 `held_turn` 休眠态发射硬超时前 120s 一次性临界预警，绝不向已停/空闲会话误投中断
            if active_held_epoch.is_some() {
                for t in &snapshot_now {
                    if t.kill.is_cancelled() || t.warning_sent || t.hard_limit_secs <= 180 {
                        continue;
                    }
                    let elapsed = t.started_at.elapsed().as_secs();
                    if elapsed >= t.hard_limit_secs.saturating_sub(120)
                        && elapsed < t.hard_limit_secs
                        && coord.mark_warning_sent(&t.task_id)
                    {
                        let live = bash_runtime.find_live_bash_by_task_id(&t.task_id);
                        let log_path = live
                            .as_ref()
                            .and_then(|l| l.log_path())
                            .or_else(|| t.log_path.clone());
                        let tail = live.as_ref().map(|l| l.tail_logs(8)).unwrap_or_default();
                        let remaining = t.hard_limit_secs.saturating_sub(elapsed);
                        let mut summary = format!(
                            "- Task [{}] | PID {} | Elapsed {} | Remaining before hard timeout ({}): {}\n  - Log: `{}`",
                            t.task_id,
                            t.pid,
                            format_duration_compact(elapsed),
                            format_duration_compact(t.hard_limit_secs),
                            format_duration_compact(remaining),
                            log_path.as_deref().unwrap_or("(in-memory log only)")
                        );
                        if !tail.is_empty() {
                            summary.push_str("\n  - Recent Tail:\n");
                            for line in &tail {
                                summary.push_str("    ");
                                summary.push_str(line);
                                summary.push('\n');
                            }
                        }
                        pending_batch.push(InterruptEvent {
                            task_id: t.task_id.clone(),
                            kind: t.kind,
                            pty: t.pty,
                            input_owner: None,
                            event_kind: SystemEventKind::HardTimeoutWarning,
                            command: t.command.clone(),
                            exit_code: None,
                            duration_secs: elapsed,
                            log_path,
                            summary_text: summary.trim_end().to_string(),
                            error_snippet: None,
                            progress_summary: Some(format!(
                                "Task [{}] has {} remaining before hard timeout.",
                                t.task_id,
                                format_duration_compact(remaining)
                            )),
                            is_terminal: false,
                        });
                    }
                }
            }

            // 3. 120s -> 240s 梯度保活进度巡检（严格门控于当前休眠 epoch，提交时才原子推进时钟，避免并发唤醒丢脉冲）
            if let Some(ep) = active_held_epoch {
                let due_tasks = coord.due_pulse_tasks_for_sleep(ep);
                if !due_tasks.is_empty() {
                    let pulses =
                        sample_progress_pulse_events(&coord, &bash_runtime, due_tasks).await;
                    pending_batch.extend(pulses);
                }
                if !pending_batch.is_empty() {
                    coord
                        .push_sleep_pulse_batch_for_held_epoch(pending_batch, ep)
                        .await;
                }
            }
        }
    })
}

/// 并行采集各活跃 `PromotedForeground` 任务的日志增量与瞬时活性指标并生成 `ProgressPulse` 事件。
async fn sample_progress_pulse_events(
    coord: &TaskCoordinator,
    bash_runtime: &Arc<BashRuntimeState>,
    active_promoted: Vec<jeikcode_kernel::task_coordinator::TrackedTaskEntry>,
) -> Vec<InterruptEvent> {
    if active_promoted.is_empty() {
        return Vec::new();
    }
    let mut probes = tokio::task::JoinSet::new();
    for (idx, t) in active_promoted.into_iter().enumerate() {
        let bash_rt = Arc::clone(bash_runtime);
        probes.spawn(async move {
            let elapsed = t.started_at.elapsed().as_secs();
            let live = bash_rt.find_live_bash_by_task_id(&t.task_id);
            let log_path = live
                .as_ref()
                .and_then(|l| l.log_path())
                .or_else(|| t.log_path.clone());
            let vitals = bash_rt.sample_pulse_vitals(&t.task_id).await;
            let pty_summary =
                jeikcode_capabilities::tools::bash_pty::lookup(&t.task_id).and_then(|_| {
                    let vitals_line = vitals.as_ref().map(format_vitals_line);
                    bash_rt.sample_pty_progress_summary(
                        &t.task_id,
                        t.kind,
                        elapsed,
                        t.pid,
                        log_path.as_deref(),
                        vitals_line.as_deref(),
                    )
                });
            let pty_had_delta = pty_summary.as_ref().map(|(_, _, had_delta)| *had_delta);
            let (progress_summary, summary_text) = if let Some((progress, summary, _)) = pty_summary
            {
                (progress, summary)
            } else {
                let (prev_line, total_lines, tail) = live
                    .as_ref()
                    .map(|l| l.delta_tail_since_last_report(PULSE_TAIL_LINES))
                    .unwrap_or((0, 0, Vec::new()));
                format_pulse_progress_summary(
                    &t.task_id,
                    elapsed,
                    t.pid,
                    log_path.as_deref(),
                    prev_line,
                    total_lines,
                    &tail,
                    vitals.as_ref(),
                )
            };
            let pty_owner =
                jeikcode_capabilities::tools::bash_pty::lookup(&t.task_id).map(|session| {
                    if t.kind == jeikcode_kernel::tool::TaskKind::UserHandoff
                        || session.user_input_takeover()
                    {
                        "user".to_string()
                    } else {
                        "agent".to_string()
                    }
                });
            let ev = InterruptEvent {
                task_id: t.task_id.clone(),
                kind: t.kind,
                pty: t.pty,
                input_owner: pty_owner,
                event_kind: SystemEventKind::ProgressPulse,
                command: t.command.clone(),
                exit_code: None,
                duration_secs: elapsed,
                log_path,
                summary_text,
                error_snippet: None,
                progress_summary: Some(progress_summary),
                is_terminal: false,
            };
            (idx, t, ev, pty_had_delta)
        });
    }
    let mut sampled: Vec<(usize, InterruptEvent)> = Vec::new();
    while let Some(joined) = probes.join_next().await {
        if let Ok((idx, t, ev, pty_had_delta)) = joined {
            if !t.kill.is_cancelled() && coord.is_task_running(&t.task_id) {
                if let Some(had_delta) = pty_had_delta {
                    coord.record_pty_pulse_result(&t.task_id, had_delta);
                } else if t.pty {
                    coord.record_pty_pulse_result(&t.task_id, false);
                }
                sampled.push((idx, ev));
            }
        }
    }
    sampled.sort_by_key(|(idx, _)| *idx);
    sampled.into_iter().map(|(_, ev)| ev).collect()
}

fn build_system_events_command(
    events: &[InterruptEvent],
    turn_root_message_id: Option<String>,
) -> Option<AgentCommand> {
    let mut formatted = TaskCoordinator::format_interrupt_messages(events);
    match formatted.len() {
        0 => None,
        1 => {
            let (text, meta) = formatted.pop().unwrap();
            Some(AgentCommand::SendSyntheticMessage {
                text,
                system_event: Some(meta),
                turn_root_message_id,
            })
        }
        _ => Some(AgentCommand::SendSystemEvents {
            events: formatted
                .into_iter()
                .map(|(text, system_event)| VisibleSystemEventInput { text, system_event })
                .collect(),
            turn_root_message_id,
        }),
    }
}

fn merge_interrupts_into_user_context(
    events: &[InterruptEvent],
    merged_context: &mut Option<String>,
    context_system_event: &mut Option<jeikcode_kernel::task_coordinator::SystemEventMeta>,
    extra_context_system_events: &mut Vec<VisibleSystemEventInput>,
) {
    let mut formatted = TaskCoordinator::format_interrupt_messages(events);
    if formatted.is_empty() {
        return;
    }
    let (first_text, first_meta) = formatted.remove(0);
    *merged_context = Some(match merged_context.take() {
        Some(rc) if !rc.trim().is_empty() => format!("{rc}\n\n{first_text}"),
        _ => first_text,
    });
    *context_system_event = Some(first_meta);
    extra_context_system_events.extend(
        formatted
            .into_iter()
            .map(|(text, system_event)| VisibleSystemEventInput { text, system_event }),
    );
}

fn bind_and_spawn_pulse_scheduler(
    resources: &Option<RuntimeResources>,
    wakeup_tx: &mpsc::UnboundedSender<()>,
    slot: &mut Option<tokio::task::JoinHandle<()>>,
) {
    if let Some(prev) = slot.take() {
        prev.abort();
    }
    if let Some(runtime) = resources.as_ref() {
        let coord = Arc::clone(&runtime.parts.task_coordinator);
        let bash_runtime = Arc::clone(&runtime.parts.bash_runtime);
        coord.bind_wakeup_channel(wakeup_tx.clone());
        *slot = Some(spawn_pulse_scheduler(coord, bash_runtime));
    }
}

fn build_pending_resume_command(prompt: &Message) -> AgentCommand {
    match prompt.id.clone().filter(|id| !id.trim().is_empty()) {
        // 保留原始提问身份，避免恢复重放时内核重新铸造 `m-...` 导致展示账本重复并产生孤儿行。
        Some(message_id) => AgentCommand::SendMessageWithId {
            text: prompt.text.clone(),
            images: prompt.images.clone(),
            message_id,
        },
        None => AgentCommand::SendMessage {
            text: prompt.text.clone(),
            images: prompt.images.clone(),
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn replay_pending_resume_prompt(
    agent: &Option<AgentHandle>,
    resources: Option<&mut RuntimeResources>,
    runtime_state: &AtomicU64,
    generation: u64,
    next_turn_id: &mut u64,
    active_turn: &mut Option<u64>,
    turn_stats: &mut RuntimeTurnStats,
    agent_available: &mut bool,
) {
    let Some(runtime) = resources else {
        return;
    };
    let Some(binding) = runtime.parts.session.as_mut() else {
        return;
    };
    let Some(prompt) = binding.pending_resume_prompt.as_ref() else {
        return;
    };
    *next_turn_id = next_turn_id.wrapping_add(1);
    *active_turn = Some(*next_turn_id);
    *turn_stats = RuntimeTurnStats::default();
    runtime_state.store(
        runtime_phase_state(generation, RuntimePhase::InTurn),
        Ordering::Release,
    );
    let command = build_pending_resume_command(prompt);
    if send_agent_command(agent, command) {
        binding.pending_resume_prompt = None;
    } else {
        *agent_available = false;
        *active_turn = None;
        runtime_state.store(
            runtime_phase_state(generation, RuntimePhase::Failed),
            Ordering::Release,
        );
    }
}

async fn receive_agent_event(agent: &mut Option<AgentHandle>) -> Option<AgentEvent> {
    match agent.as_mut() {
        Some(agent) => agent.events.recv().await,
        None => std::future::pending().await,
    }
}

fn resolve_reprepare_input(
    runtime: &RuntimeResources,
    target: ReprepareTarget,
) -> Result<Option<(ReprepareInput, Option<SessionLease>)>, RuntimeError> {
    match target {
        ReprepareTarget::Exact(input) => Ok(Some((input, None))),
        ReprepareTarget::Reload {
            plugin_skill_dirs,
            refresh_config,
        } => {
            let mut prepare = runtime.prepare.clone();
            if let Some(plugin_skill_dirs) = plugin_skill_dirs {
                prepare.plugin_skill_dirs = plugin_skill_dirs;
            }
            prepare.session = match runtime.parts.session.as_ref() {
                Some(binding) => crate::SessionMode::Resume(binding.id.clone()),
                None => crate::SessionMode::Disabled,
            };
            let mut next_config = runtime.config.clone();
            if let Some(latest) = refresh_config {
                next_config.apply_runtime_settings_from_config(&latest);
            }
            Ok(Some((
                ReprepareInput {
                    config: next_config,
                    prepare,
                    operation: ReconfigureKind::Reprepare,
                },
                None,
            )))
        }
        ReprepareTarget::Fresh => {
            let mut prepare = runtime.prepare.clone();
            prepare.session = crate::SessionMode::Fresh;
            Ok(Some((
                ReprepareInput {
                    config: runtime.config.clone(),
                    prepare,
                    operation: ReconfigureKind::FreshSession,
                },
                None,
            )))
        }
        ReprepareTarget::Resume(id) => {
            let mut prepare = runtime.prepare.clone();
            prepare.session = crate::SessionMode::Resume(id);
            Ok(Some((
                ReprepareInput {
                    config: runtime.config.clone(),
                    prepare,
                    operation: ReconfigureKind::ResumeSession,
                },
                None,
            )))
        }
        ReprepareTarget::ResumeWithLease {
            id,
            working_dir,
            lease,
        } => {
            if lease.id() != id {
                return Err(RuntimeError::ReconfigureFailed(format!(
                    "prepared session lease is for {:?}, not {:?}",
                    lease.id(),
                    id
                )));
            }
            if !working_dir.is_absolute() {
                return Err(RuntimeError::InvalidWorkingDirectory(format!(
                    "session working directory is not absolute: {}",
                    working_dir.display()
                )));
            }
            if !working_dir.is_dir() {
                return Err(RuntimeError::InvalidWorkingDirectory(format!(
                    "session working directory is not a directory: {}",
                    working_dir.display()
                )));
            }
            let mut config = runtime.config.clone();
            // Do not canonicalize here. The persisted project bucket is keyed by
            // this exact path spelling (`/var` and `/private/var` differ on macOS),
            // and the transferred lease below is the authority that validates it.
            config.working_dir = working_dir;
            let mut prepare = runtime.prepare.clone();
            prepare.session = crate::SessionMode::Resume(id);
            Ok(Some((
                ReprepareInput {
                    config,
                    prepare,
                    operation: ReconfigureKind::ResumeSession,
                },
                Some(lease),
            )))
        }
        ReprepareTarget::ChangeDirectory(directory) => {
            let target = if directory.is_absolute() {
                directory
            } else {
                runtime.config.working_dir.join(directory)
            };
            let canonical =
                jeikcode_capabilities::pathnorm::canonicalize(&target).map_err(|e| {
                    RuntimeError::InvalidWorkingDirectory(format!(
                        "cannot change directory to {}: {e}",
                        target.display()
                    ))
                })?;
            if !canonical.is_dir() {
                return Err(RuntimeError::InvalidWorkingDirectory(format!(
                    "working directory is not a directory: {}",
                    canonical.display()
                )));
            }
            let current =
                jeikcode_capabilities::pathnorm::canonicalize(&runtime.config.working_dir)
                    .unwrap_or_else(|_| runtime.config.working_dir.clone());
            if jeikcode_capabilities::pathnorm::path_case_key(&canonical)
                == jeikcode_capabilities::pathnorm::path_case_key(&current)
            {
                return Ok(None);
            }
            let mut config = runtime.config.clone();
            config.working_dir = canonical;
            let mut prepare = runtime.prepare.clone();
            prepare.session = crate::SessionMode::Fresh;
            Ok(Some((
                ReprepareInput {
                    config,
                    prepare,
                    operation: ReconfigureKind::ChangeDirectory,
                },
                None,
            )))
        }
    }
}

fn matching_session_lease(
    parts: &crate::CodingParts,
    target: &crate::SessionMode,
) -> Option<SessionLease> {
    let target_id = match target {
        crate::SessionMode::Resume(id)
        | crate::SessionMode::ExternalSnapshot { id, .. }
        | crate::SessionMode::Draft { id, .. } => id,
        crate::SessionMode::Fresh | crate::SessionMode::Disabled => return None,
    };
    parts
        .session
        .as_ref()
        .filter(|binding| binding.id == *target_id)
        .map(|binding| binding.lease.clone())
}

fn discard_uncommitted_session(
    operation: ReconfigureKind,
    candidate: &RuntimeResources,
) -> Result<(), String> {
    if !matches!(
        operation,
        ReconfigureKind::FreshSession | ReconfigureKind::ChangeDirectory
    ) {
        return Ok(());
    }
    let Some(binding) = candidate.parts.session.as_ref() else {
        return Ok(());
    };
    binding.manager.delete(&binding.lease).map_err(|error| {
        format!(
            "failed to discard uncommitted session {}: {error}",
            binding.id
        )
    })
}

fn session_in_use_id(error: &io::Error) -> Option<String> {
    match error
        .get_ref()
        .and_then(|source| source.downcast_ref::<SessionStoreError>())
    {
        Some(SessionStoreError::SessionInUse { id, .. }) => Some(id.clone()),
        _ => None,
    }
}

fn runtime_start_prepare_error(error: io::Error) -> RuntimeStartError {
    match session_in_use_id(&error) {
        Some(id) => RuntimeStartError::SessionInUse { id },
        None => RuntimeStartError::Prepare(error),
    }
}

fn runtime_prepare_error(error: io::Error) -> RuntimeError {
    match session_in_use_id(&error) {
        Some(id) => RuntimeError::SessionInUse { id },
        None => RuntimeError::ReconfigureFailed(error.to_string()),
    }
}

fn build_goal_evaluator_provider(
    factory: &Arc<dyn CodingProviderFactory>,
    host: &CodingAgentConfig,
    session_id: Option<&str>,
) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
    if let Some(registry) = host.subagent_config.as_deref() {
        if let Some(key) = registry.evaluator_provider.as_deref() {
            // `evaluator_provider` is a model-selection id (a legacy provider name
            // still resolves via projection, §14.3). Resolve through the single
            // boundary so it works for both schemas.
            if let Ok(resolved) = registry.resolve_model(Some(key)) {
                let mut evaluator = host.clone();
                evaluator.provider_name = key.to_owned();
                evaluator.model = resolved.model.clone();
                evaluator.provider_type = resolved.provider_type.clone();
                evaluator.context_window = resolved.context_window as u32;
                evaluator.chat_options.max_tokens = resolved.max_tokens.map(|value| value as u32);
                evaluator.thinking_type = resolved.thinking_type.clone();
                evaluator.thinking_keep = resolved.thinking_keep.clone();
                evaluator.reasoning_history = resolved.reasoning_history.clone();
                evaluator.thinking_enabled = resolved.thinking_enabled;
                evaluator.user_agent = resolved.user_agent.clone();
                evaluator.skip_tls_verify = resolved.skip_tls_verify;
                evaluator.subagent_fast_provider = None;
                evaluator.subagent_capable_provider = None;
                evaluator.subagent_config = None;
                // An evaluator is an independent provider boundary. Never let a
                // missing target credential/endpoint inherit the host provider's
                // values: that could send the host API key to another base URL.
                evaluator.api_key = resolved.api_key.clone().unwrap_or_default();
                evaluator.base_url = resolved.base_url.clone().unwrap_or_default();
                if let Ok(provider) = factory.build(&evaluator, session_id) {
                    return Ok(provider);
                }
            }
        }
    }

    factory.build(host, session_id)
}

fn assemble_runtime_resources(runtime: &mut RuntimeResources) -> Result<AgentHandle, String> {
    let session_id = runtime
        .parts
        .session
        .as_ref()
        .map(|binding| binding.id.as_str());
    let provider = runtime
        .provider_factory
        .build(&runtime.config, session_id)
        .map_err(|error| error.to_string())?;
    assemble(&mut runtime.parts, &runtime.config, provider)
        .map(|agent| agent.spawn())
        .map_err(|error| error.to_string())
}

fn preserve_sessionless_snapshot(runtime: &mut RuntimeResources, report: &StopReport) {
    if runtime.parts.session.is_none() {
        if let Some(snapshot) = report.snapshot.clone() {
            runtime.parts.set_runtime_resume(snapshot);
        }
    }
}

fn session_changed(generation: u64, runtime: &RuntimeResources) -> SessionChanged {
    SessionChanged {
        generation: RuntimeGeneration(generation),
        session_id: runtime
            .parts
            .session
            .as_ref()
            .map(|binding| binding.id.clone()),
        working_dir: runtime.config.working_dir.clone(),
    }
}

struct NativeUndoSidecars {
    message_count: u32,
    turn_count: u32,
    turn_stats: Vec<TurnStat>,
    archived_turn_stats: Vec<TurnStat>,
    removed_presentation: Vec<(usize, PresentationEntry)>,
}

#[derive(Clone, Debug)]
struct NativePersistenceError {
    message: String,
    uncertain_commit: bool,
    snapshot_conflict: bool,
}

impl NativePersistenceError {
    fn certain(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            uncertain_commit: false,
            snapshot_conflict: false,
        }
    }

    fn snapshot_conflict(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            uncertain_commit: false,
            snapshot_conflict: true,
        }
    }

    fn requires_fail_close(&self) -> bool {
        self.uncertain_commit
    }

    fn is_snapshot_conflict(&self) -> bool {
        self.snapshot_conflict
    }
}

impl From<SessionStoreError> for NativePersistenceError {
    fn from(error: SessionStoreError) -> Self {
        let uncertain_commit = error.is_uncertain_commit();
        Self {
            message: error.to_string(),
            uncertain_commit,
            snapshot_conflict: false,
        }
    }
}

impl std::fmt::Display for NativePersistenceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

fn persistence_fail_close_reason(
    candidate_error: &NativePersistenceError,
    restore_error: Option<&NativePersistenceError>,
) -> Option<String> {
    if candidate_error.requires_fail_close() {
        Some(candidate_error.to_string())
    } else {
        restore_error.map(|error| format!("snapshot rollback persistence failed: {error}"))
    }
}

/// A rewind/undo truncates messages, but it must NEVER move the id counters
/// backwards: turn ids are the transcript/display identity and a reused id makes
/// the display append path (and turn_stats) collide. Clamp to the persisted
/// snapshot + the metadata's turn high-water before committing the truncation.
fn clamp_snapshot_counters(
    snapshot: &mut SessionSnapshot,
    current: Option<&SessionSnapshot>,
    meta_high_turn: u64,
) {
    if let Some(current) = current {
        let (turn, request) = SessionSnapshot::derive_counters(&current.messages);
        snapshot.turn_counter = snapshot.turn_counter.max(current.turn_counter).max(turn);
        snapshot.request_counter = snapshot
            .request_counter
            .max(current.request_counter)
            .max(request);
    }
    snapshot.turn_counter = snapshot.turn_counter.max(meta_high_turn);
}

fn persist_runtime_undo(
    runtime: &mut RuntimeResources,
    expected_snapshot: Option<&SessionSnapshot>,
    snapshot: &mut SessionSnapshot,
) -> Result<Option<NativeUndoSidecars>, NativePersistenceError> {
    let Some(binding) = runtime.parts.session.as_ref() else {
        runtime.parts.set_runtime_resume(snapshot.clone());
        return Ok(None);
    };
    // The undo snapshot can be the stale persisted one (restart mid-turn), while
    // the metadata still carries the true turn high-water. Clamp both sources.
    let current = binding.manager.load_snapshot(&binding.id).ok();
    let meta_high_turn = binding
        .manager
        .read_meta(&binding.id)
        .ok()
        .map(|meta| {
            meta.turn_stats
                .iter()
                .filter(|stat| stat.position_valid && stat.turn_id != 0)
                .map(|stat| stat.turn_id)
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0);
    clamp_snapshot_counters(snapshot, current.as_ref(), meta_high_turn);
    let message_count = u32::try_from(snapshot.messages.len()).map_err(|_| {
        NativePersistenceError::certain("snapshot message count exceeds native metadata")
    })?;
    let mut snapshot_conflict = false;
    let sidecars = binding
        .manager
        .commit_native_runtime_mutation(
            &binding.lease,
            &*snapshot,
            |current_snapshot, meta, presentation| {
                if expected_snapshot.is_some_and(|expected| current_snapshot != expected) {
                    snapshot_conflict = true;
                    return Err(SessionStoreError::Corrupt {
                        kind: "session mutation conflict",
                        message: "canonical snapshot changed before undo commit".into(),
                    });
                }
                let mut sidecars = NativeUndoSidecars {
                    message_count: meta.message_count,
                    turn_count: meta.turn_count,
                    turn_stats: meta.turn_stats.clone(),
                    archived_turn_stats: Vec::new(),
                    removed_presentation: Vec::new(),
                };
                sidecars.archived_turn_stats = meta.archive_turn_stats_where(|stat| {
                    stat.position_valid && stat.after_message > snapshot.messages.len()
                });
                let surviving_turn_ids: BTreeSet<_> = meta
                    .turn_stats
                    .iter()
                    .filter_map(|stat| {
                        (stat.position_valid && stat.turn_id != 0).then_some(stat.turn_id)
                    })
                    .collect();
                let original_entries = std::mem::take(&mut presentation.entries);
                for (index, entry) in original_entries.into_iter().enumerate() {
                    let keep = match entry.anchor {
                        DisplayAnchor::AtStart => true,
                        DisplayAnchor::AfterTurn { turn_id } => {
                            surviving_turn_ids.contains(&turn_id)
                        }
                    };
                    if keep {
                        presentation.entries.push(entry);
                    } else {
                        sidecars.removed_presentation.push((index, entry));
                    }
                }
                meta.message_count = message_count;
                meta.turn_count = u32::try_from(meta.turn_stats.len()).map_err(|_| {
                    SessionStoreError::Corrupt {
                        kind: "session mutation",
                        message: "turn count exceeds native metadata".into(),
                    }
                })?;
                meta.updated_at = jeikcode_capabilities::session::now_ms();
                Ok(sidecars)
            },
        )
        .map_err(|error| {
            if snapshot_conflict {
                NativePersistenceError::snapshot_conflict(error.to_string())
            } else {
                NativePersistenceError::from(error)
            }
        })?;
    let _ = binding.manager.update_telemetry(&binding.id, |telemetry| {
        telemetry.prompt = 0;
        telemetry.completion = 0;
        telemetry.cached = 0;
        telemetry.ctx_window = 0;
        telemetry.turn_id = 0;
        telemetry.request_id = None;
        telemetry.ttft_ms = None;
        telemetry.output_tps = None;
        telemetry.context_breakdown = None;
        telemetry.turn_output = None;
        telemetry.compacted_context_tokens = None;
    });
    jeikcode_capabilities::compaction::invalidate_active_precompute_for_session(
        &binding.id,
        &snapshot.messages,
    );
    if let Ok(pre_path) = binding.manager.precompact_path(&binding.id) {
        let arch = binding.manager.artifacts_dir(&binding.id).ok();
        jeikcode_capabilities::compaction::invalidate_precompute_sidecar_if_stale_at(
            &pre_path,
            arch.as_deref(),
            &snapshot.messages,
        );
    }
    Ok(Some(sidecars))
}

fn restore_runtime_undo(
    runtime: &mut RuntimeResources,
    expected_current_snapshot: &SessionSnapshot,
    snapshot: &SessionSnapshot,
    sidecars: Option<NativeUndoSidecars>,
) -> Result<(), NativePersistenceError> {
    let Some(sidecars) = sidecars else {
        return persist_runtime_snapshot(runtime, snapshot);
    };
    let binding = runtime.parts.session.as_ref().ok_or_else(|| {
        NativePersistenceError::certain("native undo rollback lost its session binding")
    })?;
    let NativeUndoSidecars {
        message_count,
        turn_count,
        turn_stats,
        archived_turn_stats,
        removed_presentation,
    } = sidecars;
    let mut snapshot_conflict = false;
    binding
        .manager
        .commit_native_runtime_mutation(
            &binding.lease,
            snapshot,
            |current_snapshot, meta, presentation| {
                if current_snapshot != expected_current_snapshot {
                    snapshot_conflict = true;
                    return Err(SessionStoreError::Corrupt {
                        kind: "session mutation conflict",
                        message: "canonical snapshot changed before undo rollback".into(),
                    });
                }
                meta.message_count = message_count;
                meta.turn_count = turn_count;
                meta.remove_archived_turn_usage(&archived_turn_stats);
                meta.turn_stats = turn_stats;
                for (original_index, entry) in removed_presentation {
                    presentation
                        .entries
                        .insert(original_index.min(presentation.entries.len()), entry);
                }
                meta.updated_at = jeikcode_capabilities::session::now_ms();
                Ok(())
            },
        )
        .map_err(|error| {
            if snapshot_conflict {
                NativePersistenceError::snapshot_conflict(error.to_string())
            } else {
                NativePersistenceError::from(error)
            }
        })
}

fn persist_runtime_snapshot(
    runtime: &mut RuntimeResources,
    snapshot: &SessionSnapshot,
) -> Result<(), NativePersistenceError> {
    if let Some(binding) = runtime.parts.session.as_ref() {
        binding
            .manager
            .commit_native_runtime_mutation(
                &binding.lease,
                snapshot,
                |_current_snapshot, _meta, _presentation| Ok(()),
            )
            .map_err(NativePersistenceError::from)
    } else {
        runtime.parts.set_runtime_resume(snapshot.clone());
        Ok(())
    }
}

fn current_runtime_snapshot(runtime: &RuntimeResources) -> Option<SessionSnapshot> {
    crate::context::current_parts_snapshot(&runtime.parts)
}

fn native_session_health_error(runtime: &RuntimeResources) -> Option<String> {
    let binding = runtime.parts.session.as_ref()?;
    binding
        .manager
        .load_native_session(&binding.id)
        .err()
        .map(|error| error.to_string())
}

struct RuntimeUndoPlan {
    truncated: Vec<Message>,
    restored_prompt: String,
    target_n: usize,
    prompts_before: usize,
}

pub fn undo_snapshot_to_prompt(
    snapshot: &SessionSnapshot,
    nth: Option<usize>,
) -> Result<SnapshotUndoResult, RuntimeError> {
    let plan = compute_runtime_undo(&snapshot.messages, nth)?;
    let mut truncated = snapshot.clone();
    truncated.messages = plan.truncated;
    Ok(SnapshotUndoResult {
        snapshot: truncated,
        restored_prompt: plan.restored_prompt,
        target_n: plan.target_n,
        prompts_before: plan.prompts_before,
    })
}

fn compute_runtime_undo(
    messages: &[Message],
    nth: Option<usize>,
) -> Result<RuntimeUndoPlan, RuntimeError> {
    let prompt_indices: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| {
            message.role == jeikcode_kernel::message::Role::User && !message.synthetic
        })
        .map(|(index, _)| index)
        .collect();
    let available = prompt_indices.len();
    let target = nth.unwrap_or(available);
    let Some(index) = target
        .checked_sub(1)
        .and_then(|index| prompt_indices.get(index))
        .copied()
    else {
        return Err(RuntimeError::UndoOutOfRange {
            requested: target,
            available,
        });
    };
    Ok(RuntimeUndoPlan {
        truncated: messages[..index].to_vec(),
        restored_prompt: messages[index].display_text.clone().unwrap_or_else(|| {
            jeikcode_capabilities::session::user_text_for_display(
                std::path::Path::new(""),
                &messages[index].text,
            )
        }),
        target_n: target,
        prompts_before: available,
    })
}

fn handle_compaction_event(
    event: AgentEvent,
    compactions: &mut CompactionTracker,
    observed_tokens: &mut Option<usize>,
    latest_snapshot: Option<&mut Option<Arc<SessionSnapshot>>>,
    runtime_event_tx: &RuntimeEventEmitter,
) -> Option<AgentEvent> {
    match event {
        AgentEvent::CompactionStarted { trigger } => {
            compactions.started(&trigger);
            let _ = runtime_event_tx.send(CodingRuntimeEvent::CompactionStarted { trigger });
            None
        }
        AgentEvent::Compacted {
            trigger,
            epoch,
            removed,
            bytes_before,
            bytes_after,
            estimated_tokens_before,
            estimated_tokens_after,
            committed,
            snapshot,
            metrics,
        } => {
            compactions.finished(&trigger);
            let mut outcome = CompactionOutcome::from_kernel_with_after(
                trigger,
                epoch,
                removed,
                bytes_before,
                bytes_after,
                committed,
                estimated_tokens_before.or(*observed_tokens),
                estimated_tokens_after,
            );
            outcome.fold_reason = metrics.and_then(|metrics| metrics.fold_reason);
            outcome.committed_snapshot = snapshot.map(Arc::new);
            if committed {
                *observed_tokens = Some(outcome.estimated_tokens_after);
                if let (Some(slot), Some(committed_snap)) =
                    (latest_snapshot, outcome.committed_snapshot.as_ref())
                {
                    *slot = Some(committed_snap.clone());
                }
            }
            let _ = runtime_event_tx.send(CodingRuntimeEvent::CompactionFinished {
                completion: CompactionCompletion::Completed(outcome),
            });
            None
        }
        AgentEvent::CompactionFailed { trigger, error } => {
            compactions.finished(&trigger);
            let _ = runtime_event_tx.send(CodingRuntimeEvent::CompactionFinished {
                completion: CompactionCompletion::Failed { trigger, error },
            });
            None
        }
        event => Some(event),
    }
}

#[derive(Default)]
struct StopReport {
    forced: bool,
    reason: Option<StopReason>,
    snapshot: Option<SessionSnapshot>,
    snapshot_after_turn_terminal: bool,
    conversation_changed: bool,
    persistence_failure: Option<String>,
}

impl StopReport {
    fn has_verified_turn_terminal(&self) -> bool {
        self.reason.is_some() && self.snapshot_after_turn_terminal
    }
}

fn record_stopped_conversation_event(report: &mut StopReport, event: &AgentEvent) {
    match event {
        AgentEvent::TurnComplete { .. } => report.conversation_changed = true,
        AgentEvent::Compacted {
            committed: true,
            snapshot,
            ..
        } => {
            report.conversation_changed = true;
            if let Some(snapshot) = snapshot {
                report.snapshot = Some(snapshot.clone());
            }
        }
        _ => {}
    }
}

async fn stop_current_agent(
    agent: &mut Option<AgentHandle>,
    compactions: &mut CompactionTracker,
    observed_tokens: &mut Option<usize>,
    runtime_event_tx: &RuntimeEventEmitter,
    reason: CompactionInterruption,
    persistence_status: Option<SnapshotPersistenceStatus>,
) -> StopReport {
    let Some(mut agent) = agent.take() else {
        compactions.interrupt_all(reason, runtime_event_tx);
        emit_terminal_persistence_warnings(persistence_status.as_ref(), runtime_event_tx);
        return StopReport {
            persistence_failure: persistence_status
                .and_then(|status| status.take_uncertain_commit()),
            ..StopReport::default()
        };
    };
    let _ = agent.commands.send(AgentCommand::Shutdown);
    let timeout = tokio::time::sleep(std::time::Duration::from_secs(5));
    tokio::pin!(timeout);
    let mut events_open = true;
    let mut report = StopReport::default();
    loop {
        tokio::select! {
            result = &mut agent.task => {
                let _ = result;
                break;
            }
            event = agent.events.recv(), if events_open => match event {
                Some(event) => {
                    record_stopped_conversation_event(&mut report, &event);
                    match handle_compaction_event(
                        event,
                        compactions,
                        observed_tokens,
                        None,
                        runtime_event_tx,
                    ) {
                        Some(AgentEvent::Usage(meta)) => {
                            *observed_tokens = Some(context_occupancy_tokens(&meta));
                        }
                        Some(AgentEvent::TurnComplete { reason }) => {
                            report.reason = Some(reason);
                        }
                        Some(AgentEvent::Snapshot { snapshot }) => {
                            report.snapshot = Some(snapshot);
                            report.snapshot_after_turn_terminal = report.reason.is_some();
                        }
                        _ => {}
                    }
                }
                None => events_open = false,
            },
            () = &mut timeout => {
                agent.task.abort();
                let _ = (&mut agent.task).await;
                report.forced = true;
                break;
            }
        }
    }

    while let Ok(event) = agent.events.try_recv() {
        record_stopped_conversation_event(&mut report, &event);
        match handle_compaction_event(event, compactions, observed_tokens, None, runtime_event_tx) {
            Some(AgentEvent::Usage(meta)) => {
                *observed_tokens = Some(context_occupancy_tokens(&meta));
            }
            Some(AgentEvent::TurnComplete { reason }) => report.reason = Some(reason),
            Some(AgentEvent::Snapshot { snapshot }) => {
                report.snapshot = Some(snapshot);
                report.snapshot_after_turn_terminal = report.reason.is_some();
            }
            _ => {}
        }
    }
    compactions.interrupt_all(reason, runtime_event_tx);
    emit_terminal_persistence_warnings(persistence_status.as_ref(), runtime_event_tx);
    report.persistence_failure =
        persistence_status.and_then(|status| status.take_uncertain_commit());
    report
}

fn emit_terminal_persistence_warnings(
    persistence_status: Option<&SnapshotPersistenceStatus>,
    runtime_event_tx: &RuntimeEventEmitter,
) {
    let Some(status) = persistence_status else {
        return;
    };
    if let Some(warning) = status.take_auxiliary_warning() {
        let _ = runtime_event_tx.send(CodingRuntimeEvent::PersistenceWarning(warning));
    }
    if let Some(warning) = status.take_cost_warning() {
        let _ = runtime_event_tx.send(CodingRuntimeEvent::ControllerWarning(warning));
    }
}

fn finish_stopped_native_turn(
    report: &StopReport,
    resources: Option<&RuntimeResources>,
    active_turn: &mut Option<u64>,
    terminal_reason: &mut Option<StopReason>,
    turn_stats: &mut RuntimeTurnStats,
    conversation_revision: &mut u64,
    snapshot_waiters: &mut Vec<RuntimeSnapshotWaiter>,
    runtime_event_tx: &RuntimeEventEmitter,
) {
    if report.conversation_changed || active_turn.is_some() {
        *conversation_revision = (*conversation_revision).wrapping_add(1);
    }
    if let Some(error) = report.persistence_failure.as_ref() {
        let message = format!(
            "session persistence became uncertain while stopping the current agent: {error}"
        );
        for waiter in snapshot_waiters.drain(..) {
            let _ = waiter.send(Err(RuntimeError::SnapshotUnavailable(message.clone())));
        }
        if let Some(turn_id) = active_turn.take() {
            let _ = runtime_event_tx.send(CodingRuntimeEvent::TurnFinished(
                TurnCompletion::SnapshotUnavailable {
                    turn_id,
                    reason: StopReason::ProviderError,
                    error: RuntimeSnapshotError { message },
                    stats: std::mem::take(turn_stats),
                },
            ));
        }
        *terminal_reason = None;
        return;
    }
    let snapshot = report.snapshot.clone().or_else(|| {
        let binding = resources?.parts.session.as_ref()?;
        binding.manager.load_snapshot(&binding.id).ok()
    });
    if let Some(snapshot) = snapshot {
        let snapshot = Arc::new(snapshot);
        let undo_snapshot = resources
            .and_then(current_runtime_snapshot)
            .map(Arc::new)
            .unwrap_or_else(|| snapshot.clone());
        for waiter in snapshot_waiters.drain(..) {
            let _ = waiter.send(Ok(RuntimeSnapshotReceipt {
                snapshot: snapshot.clone(),
                undo_snapshot: undo_snapshot.clone(),
                revision: *conversation_revision,
            }));
        }
        if let Some(turn_id) = active_turn.take() {
            let _ = runtime_event_tx.send(CodingRuntimeEvent::TurnFinished(
                TurnCompletion::Completed {
                    turn_id,
                    reason: report
                        .reason
                        .or_else(|| terminal_reason.take())
                        .unwrap_or(StopReason::Cancelled),
                    snapshot,
                    stats: std::mem::take(turn_stats),
                },
            ));
        }
    } else {
        let message = "runtime stopped before a canonical snapshot was available".to_string();
        for waiter in snapshot_waiters.drain(..) {
            let _ = waiter.send(Err(RuntimeError::SnapshotUnavailable(message.clone())));
        }
        if let Some(turn_id) = active_turn.take() {
            let _ = runtime_event_tx.send(CodingRuntimeEvent::TurnFinished(
                TurnCompletion::SnapshotUnavailable {
                    turn_id,
                    reason: report
                        .reason
                        .or_else(|| terminal_reason.take())
                        .unwrap_or(StopReason::Cancelled),
                    error: RuntimeSnapshotError { message },
                    stats: std::mem::take(turn_stats),
                },
            ));
        }
    }
    *terminal_reason = None;
}

#[derive(Default)]
struct HeldTurnSlot {
    inner: Option<(u64, StopReason, Arc<SessionSnapshot>, RuntimeTurnStats)>,
    sleeping: bool,
    sleeping_flag: Option<Arc<AtomicBool>>,
}

impl HeldTurnSlot {
    fn bind_sleeping_flag(&mut self, flag: Arc<AtomicBool>) {
        self.sleeping_flag = Some(flag);
    }

    fn is_some(&self) -> bool {
        self.inner.is_some()
    }

    fn is_none(&self) -> bool {
        self.inner.is_none()
    }

    fn as_ref(&self) -> Option<&(u64, StopReason, Arc<SessionSnapshot>, RuntimeTurnStats)> {
        self.inner.as_ref()
    }

    fn set_sleeping(&mut self, sleeping: bool, tx: &RuntimeEventEmitter) {
        if let Some(flag) = &self.sleeping_flag {
            flag.store(sleeping, Ordering::Release);
        }
        if self.sleeping != sleeping {
            self.sleeping = sleeping;
            let _ = tx.send(CodingRuntimeEvent::TurnSleepChanged { sleeping });
        }
    }

    fn enter_sleep(
        &mut self,
        value: (u64, StopReason, Arc<SessionSnapshot>, RuntimeTurnStats),
        tx: &RuntimeEventEmitter,
    ) {
        self.inner = Some(value);
        self.set_sleeping(true, tx);
    }

    /// Hold turn for `/goal` evaluation without emitting task-sleep UI state.
    fn enter_controller_hold(
        &mut self,
        value: (u64, StopReason, Arc<SessionSnapshot>, RuntimeTurnStats),
        tx: &RuntimeEventEmitter,
    ) {
        self.set_sleeping(false, tx);
        self.inner = Some(value);
    }

    fn take(
        &mut self,
        tx: &RuntimeEventEmitter,
    ) -> Option<(u64, StopReason, Arc<SessionSnapshot>, RuntimeTurnStats)> {
        self.set_sleeping(false, tx);
        self.inner.take()
    }

    fn clear(&mut self, tx: &RuntimeEventEmitter) {
        self.set_sleeping(false, tx);
        self.inner = None;
    }
}

/// 执行单次取消操作并返回是否仍有尚未发射的 `TurnFinished` 将异步到达（`Ok(false)` 表示空闲无需等待终态）。
#[allow(clippy::too_many_arguments)]
fn execute_runtime_cancel(
    resources: &Option<RuntimeResources>,
    native_protocol: bool,
    request_generation: u64,
    generation: u64,
    agent_available: &mut bool,
    held_turn: &mut HeldTurnSlot,
    active_turn: &mut Option<u64>,
    active_turn_root_message_id: &mut Option<String>,
    cancel_pending: &mut bool,
    cancel_deadline: &mut Option<tokio::time::Instant>,
    snapshot_in_flight: &mut bool,
    queued_continuation_turns: &mut usize,
    goal: &mut Option<GoalState>,
    pending_requests: &mut BTreeMap<RequestId, String>,
    agent: &Option<AgentHandle>,
    controls_state: &AtomicU64,
    runtime_event_tx: &RuntimeEventEmitter,
) -> Result<bool, RuntimeError> {
    if let Some(runtime) = resources.as_ref() {
        runtime
            .parts
            .bash_runtime
            .cancel_tasks(CancelScope::TurnForegroundOnly);
        if let Some(sid) = runtime.parts.bash_runtime.session_id() {
            jeikcode_capabilities::tools::bash_runtime::cancel_tasks_for_session(
                &sid,
                CancelScope::TurnForegroundOnly,
            );
        }
    }
    if !native_protocol || request_generation != generation || !*agent_available {
        return Err(RuntimeError::Unavailable);
    }
    *queued_continuation_turns = 0;
    if let Some((turn_id, _, snapshot, stats)) = held_turn.take(runtime_event_tx) {
        if let Some(runtime) = resources.as_ref() {
            let drained = runtime
                .parts
                .task_coordinator
                .clear_held_turn_and_discard_pulses();
            if !drained.is_empty() {
                if let Some((ledger_path, _)) = runtime.parts.bash_runtime.task_ledger_binding() {
                    let closed_at_ms =
                        u64::try_from(jeikcode_capabilities::session::now_ms().max(0)).unwrap_or(0);
                    for ev in drained.into_iter().filter(|e| e.is_terminal) {
                        let close_reason = match ev.event_kind {
                            SystemEventKind::UserTerminated => {
                                jeikcode_capabilities::session::CloseReason::UserStopTurn
                            }
                            _ => jeikcode_capabilities::session::CloseReason::Killed,
                        };
                        let _ = jeikcode_capabilities::session::record_closed_task_at(
                            &ledger_path,
                            jeikcode_capabilities::session::ClosedTaskRecord {
                                task_id: ev.task_id,
                                kind: ev.kind,
                                command: ev.command,
                                close_reason,
                                duration_secs: ev.duration_secs,
                                log_path: ev.log_path.unwrap_or_default(),
                                incremental_tail: ev.error_snippet.unwrap_or(ev.summary_text),
                                closed_at_ms,
                                pty: ev.pty,
                                input_owner: ev.input_owner,
                                input_bytes: 0,
                            },
                        );
                    }
                }
            }
            runtime.parts.task_coordinator.set_turn_active(false);
        }
        if let Some(mut state) = goal.take() {
            state.cancel.cancel();
            state.finish(GoalTerminal::Cancelled, "cancelled by user");
            let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(state.progress()));
        }
        *active_turn = None;
        *active_turn_root_message_id = None;
        *cancel_pending = false;
        *cancel_deadline = None;
        let _ = runtime_event_tx.send(CodingRuntimeEvent::TurnFinished(
            TurnCompletion::Completed {
                turn_id,
                reason: StopReason::Cancelled,
                snapshot,
                stats,
            },
        ));
        controls_state.store(
            runtime_phase_state(generation, RuntimePhase::Ready),
            Ordering::Release,
        );
        return Ok(true);
    }
    if active_turn.is_none() {
        if let Some(mut state) = goal.take() {
            state.cancel.cancel();
            state.finish(GoalTerminal::Cancelled, "cancelled by user");
            let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(state.progress()));
        }
        *cancel_pending = false;
        *cancel_deadline = None;
        return Ok(false);
    }
    if let Some(mut state) = goal.take() {
        state.cancel.cancel();
        state.finish(GoalTerminal::Cancelled, "cancelled by user");
        let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(state.progress()));
    }
    for id in pending_requests.keys().copied() {
        let _ = send_agent_command(
            agent,
            AgentCommand::Respond {
                id,
                value: serde_json::Value::Null,
            },
        );
    }
    pending_requests.clear();
    // Queue Snapshot immediately after Cancel. Mid-turn the kernel
    // drains it after the cancelled turn; if Cancel races with an
    // already-idle kernel, Snapshot still supplies the terminal
    // acknowledgement that the runtime needs to leave InTurn.
    if request_cancel_snapshot(agent) {
        *cancel_pending = true;
        *cancel_deadline = Some(tokio::time::Instant::now() + std::time::Duration::from_secs(4));
        *snapshot_in_flight = true;
        controls_state.store(
            runtime_phase_state(generation, RuntimePhase::InTurn),
            Ordering::Release,
        );
        Ok(true)
    } else {
        *agent_available = false;
        controls_state.store(
            runtime_phase_state(generation, RuntimePhase::Failed),
            Ordering::Release,
        );
        Err(RuntimeError::DeliveryFailed)
    }
}

#[allow(clippy::too_many_arguments)]
fn fail_close_after_stopped_persistence(
    report: &StopReport,
    goal: &mut Option<GoalState>,
    held_turn: &mut HeldTurnSlot,
    active_turn: &mut Option<u64>,
    terminal_reason: &mut Option<StopReason>,
    turn_stats: &mut RuntimeTurnStats,
    conversation_revision: &mut u64,
    snapshot_waiters: &mut Vec<RuntimeSnapshotWaiter>,
    agent_available: &mut bool,
    state: &AtomicU64,
    generation: u64,
    runtime_event_tx: &RuntimeEventEmitter,
) -> Option<RuntimeError> {
    let error = report.persistence_failure.as_ref()?;
    held_turn.clear(runtime_event_tx);
    finish_stopped_native_turn(
        report,
        None,
        active_turn,
        terminal_reason,
        turn_stats,
        conversation_revision,
        snapshot_waiters,
        runtime_event_tx,
    );
    if let Some(mut current) = goal.take() {
        current.cancel.cancel();
        current.finish(
            GoalTerminal::Failed,
            "ended: session persistence became uncertain",
        );
        let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(current.progress()));
    }
    *active_turn = None;
    *terminal_reason = None;
    *agent_available = false;
    state.store(
        runtime_phase_state(generation, RuntimePhase::Failed),
        Ordering::Release,
    );
    let message = format!(
        "session persistence became uncertain while stopping the current agent; runtime stopped: {error}"
    );
    let _ = runtime_event_tx.send(CodingRuntimeEvent::Agent(AgentEvent::Error {
        message: message.clone(),
        http_status: None,
        code: None,
    }));
    Some(RuntimeError::ReconfigureFailed(message))
}

#[allow(clippy::too_many_arguments)]
fn fail_close_after_forced_provider_stop(
    message: &str,
    goal: &mut Option<GoalState>,
    held_turn: &mut HeldTurnSlot,
    active_turn: &mut Option<u64>,
    terminal_reason: &mut Option<StopReason>,
    turn_stats: &mut RuntimeTurnStats,
    conversation_revision: &mut u64,
    snapshot_waiters: &mut Vec<RuntimeSnapshotWaiter>,
    agent_available: &mut bool,
    state: &AtomicU64,
    generation: u64,
    runtime_event_tx: &RuntimeEventEmitter,
) {
    *conversation_revision =
        (*conversation_revision).wrapping_add(u64::from(active_turn.is_some()));
    held_turn.clear(runtime_event_tx);
    let unavailable = RuntimeError::SnapshotUnavailable(message.to_string());
    for waiter in snapshot_waiters.drain(..) {
        let _ = waiter.send(Err(unavailable.clone()));
    }
    let emitted_snapshot_unavailable = if let Some(turn_id) = active_turn.take() {
        let _ = runtime_event_tx.send(CodingRuntimeEvent::TurnFinished(
            TurnCompletion::SnapshotUnavailable {
                turn_id,
                reason: StopReason::ProviderError,
                error: RuntimeSnapshotError {
                    message: message.to_string(),
                },
                stats: std::mem::take(turn_stats),
            },
        ));
        true
    } else {
        false
    };
    if let Some(mut current) = goal.take() {
        current.cancel.cancel();
        current.finish(
            GoalTerminal::Failed,
            "ended: active agent did not stop safely",
        );
        let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(current.progress()));
    }
    *terminal_reason = None;
    *agent_available = false;
    state.store(
        runtime_phase_state(generation, RuntimePhase::Failed),
        Ordering::Release,
    );
    if !emitted_snapshot_unavailable {
        let _ = runtime_event_tx.send(CodingRuntimeEvent::Agent(AgentEvent::Error {
            message: message.to_string(),
            http_status: None,
            code: None,
        }));
    }
}

#[allow(clippy::too_many_arguments)]
fn cancel_controllers_and_finish_held(
    goal: &mut Option<GoalState>,
    held_turn: &mut HeldTurnSlot,
    active_turn: &mut Option<u64>,
    terminal_reason: &mut Option<StopReason>,
    state: &AtomicU64,
    generation: u64,
    phase_after_held: RuntimePhase,
    runtime_event_tx: &RuntimeEventEmitter,
    detail: &str,
) -> bool {
    let had_controller = goal.is_some();
    if let Some(mut current) = goal.take() {
        current.cancel.cancel();
        current.finish(GoalTerminal::Failed, detail);
        let _ = runtime_event_tx.send(CodingRuntimeEvent::GoalChanged(current.progress()));
    }
    if let Some((turn_id, _, snapshot, stats)) = held_turn.take(runtime_event_tx) {
        *active_turn = None;
        *terminal_reason = None;
        let _ = runtime_event_tx.send(CodingRuntimeEvent::TurnFinished(
            TurnCompletion::Completed {
                turn_id,
                reason: StopReason::Cancelled,
                snapshot,
                stats,
            },
        ));
        state.store(
            runtime_phase_state(generation, phase_after_held),
            Ordering::Release,
        );
    }
    had_controller
}

#[doc(hidden)]
pub fn noop_agent_handle() -> AgentHandle {
    let (commands, mut command_rx) = mpsc::unbounded_channel();
    let (event_tx, events) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        while let Some(command) = command_rx.recv().await {
            match command {
                AgentCommand::Compact { focus } => {
                    let _ = event_tx.send(AgentEvent::Compacted {
                        trigger: CompactTrigger::Manual { focus },
                        epoch: 0,
                        removed: 0,
                        bytes_before: 0,
                        bytes_after: 0,
                        estimated_tokens_before: None,
                        estimated_tokens_after: None,
                        committed: false,
                        snapshot: None,
                        metrics: None,
                    });
                }
                AgentCommand::Shutdown => break,
                _ => {}
            }
        }
    });
    AgentHandle {
        commands,
        events,
        task,
    }
}

/// The runtime owner has stopped and can no longer accept controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeUnavailable;

impl fmt::Display for RuntimeUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("coding runtime is unavailable")
    }
}

impl Error for RuntimeUnavailable {}

/// Resolve the `/goal` round cap at goal start. An explicit `JEIKCODE_GOAL_MAX_ROUNDS`
/// wins and skips the network (its value is already baked into `config_default`).
/// Otherwise size the budget from the account's live request quota — a share of the
/// tightest rolling window's `call_limit` — fetched best-effort through the host
/// source with a short timeout. Any miss (no source, fetch error/timeout, no usable
/// window, non-CodingPlan user) falls back to `config_default` so `/goal` never blocks.
async fn resolve_goal_round_cap(
    rate_limit_source: Option<&Arc<dyn crate::rate_limit::RateLimitWindowSource>>,
    config_default: u32,
) -> u32 {
    if crate::config::goal_max_rounds_env().is_some() {
        return config_default;
    }
    let call_limit = match rate_limit_source {
        Some(source) => {
            match tokio::time::timeout(std::time::Duration::from_secs(3), source.fetch_windows())
                .await
            {
                Ok(Ok(windows)) => crate::rate_limit::binding_window_call_limit(&windows),
                _ => None,
            }
        }
        None => None,
    };
    match call_limit {
        Some(limit) => crate::config::derive_goal_max_rounds(None, Some(limit)),
        None => config_default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct FakeQuotaSource {
        result: Result<Vec<crate::rate_limit::RateLimitWindow>, String>,
    }

    #[async_trait::async_trait]
    impl crate::rate_limit::RateLimitWindowSource for FakeQuotaSource {
        fn applies_to(&self, _base_url: &str) -> bool {
            true
        }
        async fn fetch_windows(&self) -> Result<Vec<crate::rate_limit::RateLimitWindow>, String> {
            self.result.clone()
        }
    }

    #[test]
    fn merge_interrupts_into_user_context_keeps_multiple_handoff_blocks() {
        use jeikcode_kernel::task_coordinator::{InterruptEvent, SystemEventKind};
        let events = vec![
            InterruptEvent {
                task_id: "job_h_ok".into(),
                kind: jeikcode_kernel::tool::TaskKind::UserHandoff,
                pty: false,
                input_owner: None,
                event_kind: SystemEventKind::TaskCompleted,
                command: "installer-a".into(),
                exit_code: Some(0),
                duration_secs: 2,
                log_path: None,
                summary_text: String::new(),
                error_snippet: None,
                progress_summary: None,
                is_terminal: true,
            },
            InterruptEvent {
                task_id: "job_h_fail".into(),
                kind: jeikcode_kernel::tool::TaskKind::UserHandoff,
                pty: false,
                input_owner: None,
                event_kind: SystemEventKind::TaskFailed,
                command: "installer-b".into(),
                exit_code: Some(1),
                duration_secs: 3,
                log_path: None,
                summary_text: String::new(),
                error_snippet: None,
                progress_summary: None,
                is_terminal: true,
            },
        ];
        let mut merged = Some("existing user context".to_string());
        let mut meta = None;
        let mut extra = Vec::new();
        merge_interrupts_into_user_context(&events, &mut merged, &mut meta, &mut extra);
        let merged = merged.expect("merged context");
        let mut all_text = merged.clone();
        for event in &extra {
            all_text.push_str(&event.text);
        }
        assert!(merged.contains("existing user context"));
        assert!(all_text.contains("job_h_ok"), "{all_text}");
        assert!(all_text.contains("job_h_fail"), "{all_text}");
        assert_eq!(extra.len(), 1, "two different terminal kinds => two blocks");
        let first = meta.expect("first system meta");
        assert!(first
            .tasks
            .iter()
            .all(|t| t.owner.as_deref() == Some("user")));
        assert!(extra[0]
            .system_event
            .tasks
            .iter()
            .all(|t| t.owner.as_deref() == Some("user")));
    }

    fn quota_window(call_limit: i64) -> crate::rate_limit::RateLimitWindow {
        crate::rate_limit::RateLimitWindow {
            window_size_seconds: 18_000,
            quota_exhausted: false,
            reset_at_display: "18:09".into(),
            seconds_until_reset: 7200,
            reset_label: "5h".into(),
            call_limit,
        }
    }

    // NOTE: assumes JEIKCODE_GOAL_MAX_ROUNDS is unset (same assumption as
    // `config::tests::round_caps_have_generous_defaults`); an env override would
    // short-circuit to the config default.
    #[tokio::test]
    async fn goal_round_cap_stays_unbounded_for_plan_quota_without_override() {
        // Without explicit JEIKCODE_GOAL_MAX_ROUNDS, live Pro/Lite quotas do not
        // impose a 240/300 hard round cutoff (0 = unbounded).
        let pro: Arc<dyn crate::rate_limit::RateLimitWindowSource> = Arc::new(FakeQuotaSource {
            result: Ok(vec![quota_window(1000)]),
        });
        assert_eq!(resolve_goal_round_cap(Some(&pro), 777).await, 0);
        let lite: Arc<dyn crate::rate_limit::RateLimitWindowSource> = Arc::new(FakeQuotaSource {
            result: Ok(vec![quota_window(800)]),
        });
        assert_eq!(resolve_goal_round_cap(Some(&lite), 777).await, 0);
    }

    #[tokio::test]
    async fn goal_round_cap_falls_back_when_quota_unavailable() {
        // No source, a fetch error, and empty windows all fall back to the config
        // default instead of blocking /goal or inventing a number.
        assert_eq!(resolve_goal_round_cap(None, 777).await, 777);
        let err: Arc<dyn crate::rate_limit::RateLimitWindowSource> = Arc::new(FakeQuotaSource {
            result: Err("status_v2 unavailable".into()),
        });
        assert_eq!(resolve_goal_round_cap(Some(&err), 777).await, 777);
        let empty: Arc<dyn crate::rate_limit::RateLimitWindowSource> =
            Arc::new(FakeQuotaSource { result: Ok(vec![]) });
        assert_eq!(resolve_goal_round_cap(Some(&empty), 777).await, 777);
    }

    #[test]
    fn terminal_persistence_warnings_are_emitted_once() {
        let status = SnapshotPersistenceStatus::default();
        status.report_auxiliary_warning("transcript write failed");
        status.report_cost_warning("cost write failed");
        let (raw, mut events) = mpsc::unbounded_channel();
        let event_tx = RuntimeEventEmitter {
            raw,
            tagged: None,
            generation: Arc::new(AtomicU64::new(0)),
        };

        emit_terminal_persistence_warnings(Some(&status), &event_tx);
        emit_terminal_persistence_warnings(Some(&status), &event_tx);

        assert!(matches!(
            events.try_recv(),
            Ok(CodingRuntimeEvent::PersistenceWarning(message))
                if message == "transcript write failed"
        ));
        assert!(matches!(
            events.try_recv(),
            Ok(CodingRuntimeEvent::ControllerWarning(message)) if message == "cost write failed"
        ));
        assert!(events.try_recv().is_err());
    }

    struct TestProviderFactory {
        fail: bool,
    }

    struct MutatingProviderFactory {
        path: std::path::PathBuf,
        fail_second_build: bool,
        builds: std::sync::atomic::AtomicUsize,
    }

    struct MutatingProvider {
        path: std::path::PathBuf,
    }

    #[async_trait::async_trait]
    impl LlmProvider for MutatingProvider {
        fn model_name(&self) -> &str {
            "mutating-test-provider"
        }

        async fn chat_stream(
            &self,
            _messages: &[Message],
            _tools: &[jeikcode_kernel::tool::ToolDef],
            _options: &jeikcode_kernel::provider::ChatOptions,
        ) -> Result<
            futures::stream::BoxStream<'static, jeikcode_kernel::stream::StreamEvent>,
            jeikcode_kernel::stream::ProviderError,
        > {
            std::fs::write(&self.path, "generated by the agent\n").unwrap();
            use jeikcode_kernel::stream::StreamEvent;
            Ok(Box::pin(futures::stream::iter(vec![
                StreamEvent::TextDelta("answer".into()),
                StreamEvent::Done { truncated: false },
            ])))
        }
    }

    impl CodingProviderFactory for MutatingProviderFactory {
        fn build(
            &self,
            _config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            let build = self.builds.fetch_add(1, Ordering::AcqRel);
            if self.fail_second_build && build == 1 {
                return Err(crate::ProviderBuildError::Adapter(
                    "candidate provider failed".into(),
                ));
            }
            Ok(Arc::new(MutatingProvider {
                path: self.path.clone(),
            }))
        }
    }

    struct UsageProvider {
        model: String,
    }

    #[async_trait::async_trait]
    impl LlmProvider for UsageProvider {
        fn model_name(&self) -> &str {
            &self.model
        }

        async fn chat_stream(
            &self,
            _messages: &[Message],
            _tools: &[jeikcode_kernel::tool::ToolDef],
            _options: &jeikcode_kernel::provider::ChatOptions,
        ) -> Result<
            futures::stream::BoxStream<'static, jeikcode_kernel::stream::StreamEvent>,
            jeikcode_kernel::stream::ProviderError,
        > {
            use jeikcode_kernel::stream::{StreamEvent, TokenUsage};
            Ok(Box::pin(futures::stream::iter(vec![
                StreamEvent::TextDelta("answer".into()),
                StreamEvent::Usage(TokenUsage {
                    prompt: 100,
                    completion: 10,
                    cached: 0,
                }),
                StreamEvent::Done { truncated: false },
            ])))
        }
    }

    #[derive(Default)]
    struct UsageProviderFactory {
        fail_model: std::sync::Mutex<Option<String>>,
    }

    impl CodingProviderFactory for UsageProviderFactory {
        fn build(
            &self,
            config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            if self.fail_model.lock().unwrap().as_deref() == Some(config.model.as_str()) {
                return Err(crate::ProviderBuildError::Adapter(
                    "expected usage-provider reload failure".into(),
                ));
            }
            Ok(Arc::new(UsageProvider {
                model: config.model.clone(),
            }))
        }
    }

    struct RecoverableAuthFactory {
        fail: std::sync::atomic::AtomicBool,
    }

    struct SourceBuildGatewayFactory;

    struct FailAfterFirstBuildFactory {
        builds: std::sync::atomic::AtomicUsize,
    }

    struct FailSecondBuildFactory {
        builds: std::sync::atomic::AtomicUsize,
    }

    struct BlockAndFailSecondBuildFactory {
        builds: std::sync::atomic::AtomicUsize,
        entered: Arc<std::sync::Barrier>,
        release: Arc<std::sync::Barrier>,
    }

    struct DeletePresentationAndFailSecondBuildFactory {
        builds: std::sync::atomic::AtomicUsize,
        presentation_path: std::path::PathBuf,
    }

    impl CodingProviderFactory for RecoverableAuthFactory {
        fn build(
            &self,
            _config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            if self.fail.load(Ordering::Acquire) {
                Err(crate::ProviderBuildError::Authentication(
                    "login required".into(),
                ))
            } else {
                Ok(Arc::new(jeikcode_kernel::testkit::MockProvider::new(
                    vec![],
                )))
            }
        }
    }

    impl CodingProviderFactory for SourceBuildGatewayFactory {
        fn build(
            &self,
            config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            if config
                .base_url
                .contains("llm-api.github.com/JeikCode/JeikCode")
            {
                Err(crate::ProviderBuildError::SourceBuildGatewayUnsupported {
                    base_url: config.base_url.clone(),
                })
            } else {
                Ok(Arc::new(jeikcode_kernel::testkit::MockProvider::new(
                    vec![],
                )))
            }
        }
    }

    impl CodingProviderFactory for FailAfterFirstBuildFactory {
        fn build(
            &self,
            _config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            if self.builds.fetch_add(1, Ordering::AcqRel) == 0 {
                Ok(Arc::new(jeikcode_kernel::testkit::MockProvider::new(vec![
                    vec![
                        jeikcode_kernel::stream::StreamEvent::TextDelta("answer".into()),
                        jeikcode_kernel::stream::StreamEvent::Done { truncated: false },
                    ],
                ])))
            } else {
                Err(crate::ProviderBuildError::Adapter(
                    "candidate provider failed".into(),
                ))
            }
        }
    }

    impl CodingProviderFactory for FailSecondBuildFactory {
        fn build(
            &self,
            _config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            if self.builds.fetch_add(1, Ordering::AcqRel) == 1 {
                Err(crate::ProviderBuildError::Adapter(
                    "candidate provider failed".into(),
                ))
            } else {
                Ok(Arc::new(jeikcode_kernel::testkit::MockProvider::new(vec![
                    vec![
                        jeikcode_kernel::stream::StreamEvent::TextDelta("answer".into()),
                        jeikcode_kernel::stream::StreamEvent::Done { truncated: false },
                    ],
                ])))
            }
        }
    }

    impl CodingProviderFactory for BlockAndFailSecondBuildFactory {
        fn build(
            &self,
            _config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            if self.builds.fetch_add(1, Ordering::AcqRel) == 0 {
                return Ok(Arc::new(jeikcode_kernel::testkit::MockProvider::new(vec![
                    vec![
                        jeikcode_kernel::stream::StreamEvent::TextDelta("answer".into()),
                        jeikcode_kernel::stream::StreamEvent::Done { truncated: false },
                    ],
                ])));
            }
            self.entered.wait();
            self.release.wait();
            Err(crate::ProviderBuildError::Adapter(
                "blocked candidate failed".into(),
            ))
        }
    }

    impl CodingProviderFactory for DeletePresentationAndFailSecondBuildFactory {
        fn build(
            &self,
            _config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            if self.builds.fetch_add(1, Ordering::AcqRel) == 0 {
                return Ok(Arc::new(jeikcode_kernel::testkit::MockProvider::new(
                    vec![],
                )));
            }
            std::fs::remove_file(&self.presentation_path).map_err(|error| {
                crate::ProviderBuildError::Adapter(format!(
                    "could not arrange rollback persistence failure: {error}"
                ))
            })?;
            Err(crate::ProviderBuildError::Adapter(
                "candidate provider failed after presentation removal".into(),
            ))
        }
    }

    impl CodingProviderFactory for TestProviderFactory {
        fn build(
            &self,
            _config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            if self.fail {
                Err(crate::ProviderBuildError::Adapter(
                    "expected failure".into(),
                ))
            } else {
                Ok(Arc::new(jeikcode_kernel::testkit::MockProvider::new(vec![
                    vec![
                        jeikcode_kernel::stream::StreamEvent::TextDelta("answer".into()),
                        jeikcode_kernel::stream::StreamEvent::Done { truncated: false },
                    ],
                ])))
            }
        }
    }

    struct PendingProvider;

    #[async_trait::async_trait]
    impl LlmProvider for PendingProvider {
        fn model_name(&self) -> &str {
            "pending"
        }

        async fn chat_stream(
            &self,
            _messages: &[Message],
            _tools: &[jeikcode_kernel::tool::ToolDef],
            _options: &jeikcode_kernel::provider::ChatOptions,
        ) -> Result<
            futures::stream::BoxStream<'static, jeikcode_kernel::stream::StreamEvent>,
            jeikcode_kernel::stream::ProviderError,
        > {
            Ok(Box::pin(futures::stream::pending()))
        }
    }

    struct PendingProviderFactory;

    impl CodingProviderFactory for PendingProviderFactory {
        fn build(
            &self,
            _config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            Ok(Arc::new(PendingProvider))
        }
    }

    #[derive(Default)]
    struct TierRecordingFactory {
        models: std::sync::Mutex<Vec<String>>,
        provider_inputs: std::sync::Mutex<Vec<(String, String, String, Option<String>)>>,
        host_fast_cell: std::sync::Mutex<Option<Arc<crate::TierProvider>>>,
        fail_model: std::sync::Mutex<Option<String>>,
    }

    #[derive(Default)]
    struct CountingProviderFactory {
        builds: std::sync::atomic::AtomicUsize,
    }

    #[derive(Default)]
    struct GoalNotMetProviderFactory {
        builds: std::sync::atomic::AtomicUsize,
    }

    struct GoalMetProviderFactory;

    impl CodingProviderFactory for CountingProviderFactory {
        fn build(
            &self,
            _config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            self.builds.fetch_add(1, Ordering::SeqCst);
            Ok(Arc::new(jeikcode_kernel::testkit::MockProvider::new(
                Vec::new(),
            )))
        }
    }

    impl CodingProviderFactory for GoalNotMetProviderFactory {
        fn build(
            &self,
            _config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            self.builds.fetch_add(1, Ordering::SeqCst);
            Ok(Arc::new(jeikcode_kernel::testkit::MockProvider::new(vec![
                vec![
                    jeikcode_kernel::stream::StreamEvent::TextDelta(
                        "Verdict: no needs more work".into(),
                    ),
                    jeikcode_kernel::stream::StreamEvent::Done { truncated: false },
                ],
            ])))
        }
    }

    impl CodingProviderFactory for GoalMetProviderFactory {
        fn build(
            &self,
            _config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            Ok(Arc::new(jeikcode_kernel::testkit::MockProvider::new(vec![
                vec![
                    jeikcode_kernel::stream::StreamEvent::TextDelta("Verdict: yes goal met".into()),
                    jeikcode_kernel::stream::StreamEvent::Done { truncated: false },
                ],
            ])))
        }
    }

    /// A provider that answers the goal EVALUATOR with `Verdict: yes` (so a goal reaches
    /// Satisfied) but the follow-up CLASSIFIER with a configured `Class:` line —
    /// distinguished by the system prompt. Lets a test drive to Satisfied and then
    /// exercise a specific classifier verdict on the next submit.
    struct ClassifierProvider {
        class_line: &'static str,
    }
    #[async_trait::async_trait]
    impl LlmProvider for ClassifierProvider {
        fn model_name(&self) -> &str {
            "classifier-test-provider"
        }
        async fn chat_stream(
            &self,
            messages: &[Message],
            _tools: &[jeikcode_kernel::tool::ToolDef],
            _options: &jeikcode_kernel::provider::ChatOptions,
        ) -> Result<
            futures::stream::BoxStream<'static, jeikcode_kernel::stream::StreamEvent>,
            jeikcode_kernel::stream::ProviderError,
        > {
            use jeikcode_kernel::stream::StreamEvent;
            let is_classifier = messages
                .first()
                .map(|m| m.text.contains("classify"))
                .unwrap_or(false);
            let reply = if is_classifier {
                self.class_line
            } else {
                "Verdict: yes goal met"
            };
            Ok(Box::pin(futures::stream::iter(vec![
                StreamEvent::TextDelta(reply.into()),
                StreamEvent::Done { truncated: false },
            ])))
        }
    }
    struct ClassifierProviderFactory {
        class_line: &'static str,
    }
    impl CodingProviderFactory for ClassifierProviderFactory {
        fn build(
            &self,
            _config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            Ok(Arc::new(ClassifierProvider {
                class_line: self.class_line,
            }))
        }
    }

    impl CodingProviderFactory for TierRecordingFactory {
        fn build(
            &self,
            config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            self.models.lock().unwrap().push(config.model.clone());
            self.provider_inputs.lock().unwrap().push((
                config.provider_name.clone(),
                config.base_url.clone(),
                config.api_key.clone(),
                _session_id.map(str::to_owned),
            ));
            if let Some(cell) = config.subagent_fast_provider.clone() {
                *self.host_fast_cell.lock().unwrap() = Some(cell);
            }
            if self.fail_model.lock().unwrap().as_deref() == Some(config.model.as_str()) {
                return Err(crate::ProviderBuildError::Adapter(
                    "expected tier reload failure".into(),
                ));
            }
            if config.model == "host" {
                let _ = config
                    .subagent_fast_provider
                    .as_ref()
                    .and_then(|cell| cell.get());
                let _ = config
                    .subagent_capable_provider
                    .as_ref()
                    .and_then(|cell| cell.get());
            }
            Ok(Arc::new(jeikcode_kernel::testkit::MockProvider::new(
                Vec::new(),
            )))
        }
    }

    fn tier_provider(model: &str, rank: i64) -> jeikcode_config::config::provider::ProviderConfig {
        jeikcode_config::config::provider::ProviderConfig {
            provider_type: "openai".into(),
            api_key: Some("key".into()),
            model: model.into(),
            base_url: Some("https://example.test/v1".into()),
            system_prompt: None,
            user_agent: None,
            context_window: 64_000,
            max_tokens: None,
            thinking_type: None,
            thinking_keep: None,
            reasoning_history: None,
            reasoning_effort: None,
            reasoning_levels: None,
            thinking_enabled: None,
            thinking_budget: None,
            skip_tls_verify: false,
            ephemeral: false,
            capable_model: Some(rank),
            compat: Default::default(),
            pricing: None,
            supports_vision: None,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: None,
        }
    }

    #[test]
    fn goal_evaluator_uses_configured_provider() {
        let mut registry = jeikcode_config::config::Config::default();
        registry.evaluator_provider = Some("judge".into());
        registry
            .providers
            .insert("judge".into(), tier_provider("judge-model", 0));

        let factory = Arc::new(TierRecordingFactory::default());
        let mut host = native_start(false).agent;
        host.model = "host-model".into();
        host.subagent_config = Some(Arc::new(registry));

        build_goal_evaluator_provider(
            &(factory.clone() as Arc<dyn CodingProviderFactory>),
            &host,
            Some("session-1"),
        )
        .unwrap();

        assert_eq!(factory.models.lock().unwrap().as_slice(), ["judge-model"]);
    }

    #[test]
    fn goal_evaluator_falls_back_to_host_when_configured_provider_fails() {
        let mut registry = jeikcode_config::config::Config::default();
        registry.evaluator_provider = Some("judge".into());
        registry
            .providers
            .insert("judge".into(), tier_provider("judge-model", 0));

        let factory = Arc::new(TierRecordingFactory::default());
        *factory.fail_model.lock().unwrap() = Some("judge-model".into());
        let mut host = native_start(false).agent;
        host.model = "host-model".into();
        host.subagent_config = Some(Arc::new(registry));

        build_goal_evaluator_provider(
            &(factory.clone() as Arc<dyn CodingProviderFactory>),
            &host,
            Some("session-1"),
        )
        .unwrap();

        assert_eq!(
            factory.models.lock().unwrap().as_slice(),
            ["judge-model", "host-model"]
        );
    }

    #[test]
    fn goal_evaluator_never_inherits_host_endpoint_or_credentials() {
        let mut registry = jeikcode_config::config::Config::default();
        registry.evaluator_provider = Some("judge".into());
        let mut judge = tier_provider("judge-model", 0);
        judge.base_url = Some("https://judge.example/v1".into());
        judge.api_key = None;
        registry.providers.insert("judge".into(), judge);

        let factory = Arc::new(TierRecordingFactory::default());
        let mut host = native_start(false).agent;
        host.model = "host-model".into();
        host.base_url = "https://host.example/v1".into();
        host.api_key = "host-secret".into();
        host.subagent_config = Some(Arc::new(registry));

        build_goal_evaluator_provider(
            &(factory.clone() as Arc<dyn CodingProviderFactory>),
            &host,
            Some("session-1"),
        )
        .unwrap();

        assert_eq!(
            factory.provider_inputs.lock().unwrap().as_slice(),
            [(
                "judge".into(),
                "https://judge.example/v1".into(),
                String::new(),
                Some("session-1".into())
            )]
        );
    }

    #[tokio::test]
    async fn runtime_start_installs_configured_subagent_tiers() {
        let mut routing = jeikcode_config::config::Config::default();
        routing
            .providers
            .insert("fast".into(), tier_provider("fast-model", 0));
        routing
            .providers
            .insert("host".into(), tier_provider("host", 1));
        routing
            .providers
            .insert("capable".into(), tier_provider("capable-model", 2));

        let factory = Arc::new(TierRecordingFactory::default());
        let mut start = native_start(false);
        start.agent.model = "host".into();
        start.agent.subagent_config = Some(Arc::new(routing));
        start.provider_factory = factory.clone();

        let runtime = CodingRuntime::start(start).await.unwrap();
        let models = factory.models.lock().unwrap().clone();
        assert_eq!(models, vec!["host", "fast-model", "capable-model"]);
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn failed_provider_reload_does_not_mutate_live_subagent_tiers() {
        let mut routing = jeikcode_config::config::Config::default();
        routing
            .providers
            .insert("fast".into(), tier_provider("fast-model", 0));
        routing
            .providers
            .insert("host".into(), tier_provider("host", 1));
        routing
            .providers
            .insert("capable".into(), tier_provider("capable-model", 2));
        let routing = Arc::new(routing);

        let factory = Arc::new(TierRecordingFactory::default());
        let mut start = native_start(false);
        start.agent.model = "host".into();
        start.agent.subagent_config = Some(routing.clone());
        start.provider_factory = factory.clone();
        let runtime = CodingRuntime::start(start).await.unwrap();
        let fast_cell = factory
            .host_fast_cell
            .lock()
            .unwrap()
            .clone()
            .expect("runtime host config must expose fast tier cell");
        assert!(fast_cell.get().is_some());

        *factory.fail_model.lock().unwrap() = Some("fast-model".into());
        let mut next = CodingAgentConfig::new("key", "https://example.test/v1", "fast-model", ".");
        next.subagent_config = Some(routing);
        assert!(runtime.handle.reassemble_provider(next).await.is_err());

        assert!(
            fast_cell.get().is_some(),
            "failed reload must leave the live runtime's tier cache and routing intact"
        );
        runtime.handle.shutdown().await.unwrap();
    }

    fn native_start(fail_provider: bool) -> CodingRuntimeStart {
        CodingRuntimeStart {
            agent: CodingAgentConfig::new("key", "https://example.test/v1", "test", "."),
            prepare: PrepareOptions {
                request_user_input: true,
                session: crate::SessionMode::Disabled,
                skill_dirs: Some(Vec::new()),
                plugin_skill_dirs: Vec::new(),
                shared_mcp_registry: None,
                mcp: false,
                memory: false,
                web: false,
                review: false,
                rate_limit_source: None,
                ..Default::default()
            },
            provider_factory: Arc::new(TestProviderFactory {
                fail: fail_provider,
            }),
            plugin_hooks: Arc::new(crate::StaticPluginHookSource::default()),
            image_preprocessor: None,
        }
    }

    async fn wait_for_turn_finished(runtime: &mut CodingRuntime) {
        loop {
            if matches!(
                runtime.events.recv().await.unwrap().event,
                CodingRuntimeEvent::TurnFinished(_)
            ) {
                break;
            }
        }
    }

    fn persist_native_session(
        manager: &jeikcode_capabilities::session::SessionManager,
        id: &str,
        working_dir: &std::path::Path,
        snapshot: &SessionSnapshot,
    ) {
        let lease = manager.acquire_lease(id).unwrap();
        let mut meta = SessionMeta::new(id, working_dir.to_string_lossy(), 1);
        meta.owner = StorageOwner::Native;
        meta.message_count = u32::try_from(snapshot.messages.len()).unwrap();
        manager
            .commit_native_import(
                &lease,
                Some(snapshot),
                Some(&PresentationFile::default()),
                &meta,
            )
            .unwrap();
    }

    async fn next_native_event(runtime: &mut CodingRuntime) -> CodingRuntimeEvent {
        tokio::time::timeout(std::time::Duration::from_secs(2), runtime.events.recv())
            .await
            .expect("runtime event timeout")
            .expect("runtime event stream closed")
            .event
    }

    fn fake_agent() -> (
        AgentHandle,
        mpsc::UnboundedReceiver<AgentCommand>,
        mpsc::UnboundedSender<AgentEvent>,
    ) {
        let (commands, command_rx) = mpsc::unbounded_channel();
        let (event_tx, events) = mpsc::unbounded_channel();
        let task = tokio::spawn(async {});
        (
            AgentHandle {
                commands,
                events,
                task,
            },
            command_rx,
            event_tx,
        )
    }

    async fn controller_test_runtime(
        provider_factory: Arc<dyn CodingProviderFactory>,
    ) -> (
        CodingRuntimeHandle,
        mpsc::UnboundedReceiver<AgentCommand>,
        mpsc::UnboundedSender<AgentEvent>,
        mpsc::UnboundedReceiver<CodingRuntimeEvent>,
        KernelRuntimeAdapter,
    ) {
        let config = native_start(false).agent;
        controller_test_runtime_with_config(provider_factory, config).await
    }

    async fn controller_test_runtime_with_config(
        provider_factory: Arc<dyn CodingProviderFactory>,
        config: CodingAgentConfig,
    ) -> (
        CodingRuntimeHandle,
        mpsc::UnboundedReceiver<AgentCommand>,
        mpsc::UnboundedSender<AgentEvent>,
        mpsc::UnboundedReceiver<CodingRuntimeEvent>,
        KernelRuntimeAdapter,
    ) {
        let (agent, kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, runtime_events) = mpsc::unbounded_channel();
        let CodingRuntimeStart {
            prepare,
            plugin_hooks,
            ..
        } = native_start(false);
        let parts =
            prepare_with_plugin_hook_source(&config, prepare.clone(), plugin_hooks.as_ref())
                .await
                .unwrap();
        let resources = RuntimeResources {
            config,
            prepare,
            provider_factory,
            plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );
        (
            handle,
            kernel_commands,
            kernel_events,
            runtime_events,
            adapter,
        )
    }

    #[derive(Clone, Copy)]
    enum ShutdownPersistenceTerminal {
        TurnComplete,
        CompactionFailed,
    }

    fn persistence_failing_on_shutdown_agent(
        status: SnapshotPersistenceStatus,
        terminal: ShutdownPersistenceTerminal,
    ) -> AgentHandle {
        let (commands, mut command_rx) = mpsc::unbounded_channel();
        let (event_tx, events) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            while let Some(command) = command_rx.recv().await {
                if matches!(command, AgentCommand::Shutdown) {
                    status.report_uncertain_commit(
                        "shutdown checkpoint failed and rollback was incomplete",
                    );
                    let event = match terminal {
                        ShutdownPersistenceTerminal::TurnComplete => AgentEvent::TurnComplete {
                            reason: StopReason::Cancelled,
                        },
                        ShutdownPersistenceTerminal::CompactionFailed => {
                            AgentEvent::CompactionFailed {
                                trigger: CompactTrigger::Manual { focus: None },
                                error: CompactionCheckpointError::new("checkpoint failed"),
                            }
                        }
                    };
                    let _ = event_tx.send(event);
                    break;
                }
            }
        });
        AgentHandle {
            commands,
            events,
            task,
        }
    }

    async fn reconfigure_persistence_race_runtime(
        terminal: ShutdownPersistenceTerminal,
    ) -> (
        CodingRuntimeHandle,
        mpsc::UnboundedReceiver<CodingRuntimeEvent>,
        KernelRuntimeAdapter,
        tempfile::TempDir,
        tempfile::TempDir,
    ) {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, runtime_events) = mpsc::unbounded_channel();
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Fresh;
        let parts = prepare_with_plugin_hook_source(
            &start.agent,
            start.prepare.clone(),
            start.plugin_hooks.as_ref(),
        )
        .await
        .unwrap();
        let status = parts
            .snapshot_persistence_status()
            .expect("persistent parts must expose snapshot persistence status");
        let agent = persistence_failing_on_shutdown_agent(status, terminal);
        let resources = RuntimeResources {
            config: start.agent,
            prepare: start.prepare,
            provider_factory: start.provider_factory,
            plugin_hooks: start.plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );
        (handle, runtime_events, adapter, home, project)
    }

    fn assert_failed_reconfigure_events(
        runtime_events: &mut mpsc::UnboundedReceiver<CodingRuntimeEvent>,
        expect_turn_terminal: bool,
        expect_compaction_terminal: bool,
    ) {
        let mut saw_error = false;
        let mut saw_turn_terminal = false;
        let mut saw_compaction_terminal = false;
        while let Ok(event) = runtime_events.try_recv() {
            match event {
                CodingRuntimeEvent::Agent(AgentEvent::Error { message, .. }) => {
                    saw_error |= message.contains("persistence became uncertain");
                }
                CodingRuntimeEvent::TurnFinished(TurnCompletion::SnapshotUnavailable {
                    reason: StopReason::ProviderError,
                    ..
                }) => saw_turn_terminal = true,
                CodingRuntimeEvent::CompactionFinished {
                    completion: CompactionCompletion::Failed { .. },
                } => saw_compaction_terminal = true,
                CodingRuntimeEvent::ProviderChanged { .. }
                | CodingRuntimeEvent::SessionChanged(_)
                | CodingRuntimeEvent::Reconfigured { .. } => {
                    panic!("uncertain persistence must not publish reconfigure success")
                }
                _ => {}
            }
        }
        assert!(saw_error, "uncertain persistence must emit an agent error");
        assert_eq!(saw_turn_terminal, expect_turn_terminal);
        assert_eq!(saw_compaction_terminal, expect_compaction_terminal);
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn provider_reconfigure_fails_when_stop_drains_an_uncertain_turn_commit() {
        let (handle, mut runtime_events, _adapter, _home, project) =
            reconfigure_persistence_race_runtime(ShutdownPersistenceTerminal::TurnComplete).await;
        handle.submit(UserInput::from("active turn")).await.unwrap();
        let next = CodingAgentConfig::new(
            "key",
            "https://example.test/v1",
            "next-model",
            project.path(),
        );

        assert!(matches!(
            handle.reassemble_provider(next.clone()).await,
            Err(RuntimeError::ReconfigureFailed(message))
                if message.contains("persistence became uncertain")
        ));
        assert_eq!(
            handle.status(),
            RuntimeStatus {
                generation: 0,
                phase: RuntimePhase::Failed,
            }
        );
        assert_failed_reconfigure_events(&mut runtime_events, true, false);
        assert_eq!(
            handle.reassemble_provider(next).await,
            Err(RuntimeError::Unavailable),
            "fail-close must remain sticky for this owner"
        );
        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn provider_reconfigure_fails_when_stop_drains_an_uncertain_compaction() {
        let (handle, mut runtime_events, _adapter, _home, project) =
            reconfigure_persistence_race_runtime(ShutdownPersistenceTerminal::CompactionFailed)
                .await;
        handle.compact(None).unwrap();
        let next = CodingAgentConfig::new(
            "key",
            "https://example.test/v1",
            "next-model",
            project.path(),
        );

        assert!(matches!(
            handle.reassemble_provider(next).await,
            Err(RuntimeError::ReconfigureFailed(message))
                if message.contains("persistence became uncertain")
        ));
        assert_eq!(
            handle.status(),
            RuntimeStatus {
                generation: 0,
                phase: RuntimePhase::Failed,
            }
        );
        assert_failed_reconfigure_events(&mut runtime_events, false, true);
        assert_eq!(
            handle.submit(UserInput::from("must fail")).await,
            Err(RuntimeError::Unavailable)
        );
        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn uncertain_snapshot_hook_commit_fail_closes_the_completed_turn() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let (agent, mut kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_events) = mpsc::unbounded_channel();
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Fresh;
        let mut parts = prepare_with_plugin_hook_source(
            &start.agent,
            start.prepare.clone(),
            start.plugin_hooks.as_ref(),
        )
        .await
        .unwrap();
        parts.report_snapshot_persistence_uncertain(
            "session commit failed and rollback was incomplete",
        );
        let resources = RuntimeResources {
            config: start.agent,
            prepare: start.prepare,
            provider_factory: start.provider_factory,
            plugin_hooks: start.plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let _adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );

        handle.submit(UserInput::from("turn")).await.unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();

        let mut saw_error = false;
        let completion = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::Agent(AgentEvent::Error { message, .. })) => {
                        saw_error = message.contains("persistence became uncertain")
                    }
                    Some(CodingRuntimeEvent::TurnFinished(completion)) => break completion,
                    Some(_) => {}
                    None => panic!("runtime events closed before the turn terminal"),
                }
            }
        })
        .await
        .expect("uncertain snapshot commit lost the turn terminal");
        assert!(saw_error);
        assert!(matches!(
            completion,
            TurnCompletion::SnapshotUnavailable {
                reason: StopReason::ProviderError,
                ..
            }
        ));
        assert_eq!(handle.status().phase, RuntimePhase::Failed);
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Shutdown)
        ));
        assert_eq!(
            handle.submit(UserInput::from("must fail")).await,
            Err(RuntimeError::Unavailable)
        );
        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn uncertain_compaction_checkpoint_fail_closes_the_runtime() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let (agent, mut kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_events) = mpsc::unbounded_channel();
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Fresh;
        let mut parts = prepare_with_plugin_hook_source(
            &start.agent,
            start.prepare.clone(),
            start.plugin_hooks.as_ref(),
        )
        .await
        .unwrap();
        parts.report_snapshot_persistence_uncertain(
            "compaction commit failed and rollback was incomplete",
        );
        let resources = RuntimeResources {
            config: start.agent,
            prepare: start.prepare,
            provider_factory: start.provider_factory,
            plugin_hooks: start.plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let _adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );

        handle.compact(None).unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Compact { focus: None })
        ));
        kernel_events
            .send(AgentEvent::CompactionFailed {
                trigger: CompactTrigger::Manual { focus: None },
                error: CompactionCheckpointError::new("checkpoint failed"),
            })
            .unwrap();

        let mut saw_failed_compaction = false;
        let error_message = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::CompactionFinished {
                        completion: CompactionCompletion::Failed { .. },
                    }) => saw_failed_compaction = true,
                    Some(CodingRuntimeEvent::Agent(AgentEvent::Error { message, .. })) => {
                        break message
                    }
                    Some(_) => {}
                    None => panic!("runtime events closed before persistence failure"),
                }
            }
        })
        .await
        .expect("uncertain compaction failure was not propagated");
        assert!(saw_failed_compaction);
        assert!(error_message.contains("compaction persistence became uncertain"));
        assert_eq!(handle.status().phase, RuntimePhase::Failed);
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Shutdown)
        ));
        assert_eq!(
            handle.submit(UserInput::from("must fail")).await,
            Err(RuntimeError::Unavailable)
        );
        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn met_goal_overrides_held_max_rounds_terminal() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime(Arc::new(GoalMetProviderFactory)).await;

        handle.start_goal("tests pass").await.unwrap();
        let _ = runtime_events.recv().await;
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::MaxRounds,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("done", vec![])]),
            })
            .unwrap();

        let terminal = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let Some(CodingRuntimeEvent::TurnFinished(completion)) =
                    runtime_events.recv().await
                {
                    break completion;
                }
            }
        })
        .await
        .expect("met goal lost its held turn terminal");
        assert!(matches!(
            terminal,
            TurnCompletion::Completed {
                reason: StopReason::Stopped,
                ..
            }
        ));

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn cancel_waits_for_snapshot_and_rejects_a_racing_submit() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime(Arc::new(TestProviderFactory { fail: false })).await;

        handle.start_goal("finish the task").await.unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                active: true,
                ..
            }))
        ));
        handle
            .submit(UserInput::from("long running goal"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));

        handle.cancel().await.unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Cancel)
        ));
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        assert_eq!(
            handle
                .submit(UserInput::from("must not become a lost steer"))
                .await,
            Err(RuntimeError::Busy)
        );

        let retained = SessionSnapshot::new(vec![
            Message::user("long running goal"),
            Message::assistant("completed work before interruption", vec![]),
        ]);
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: retained.clone(),
            })
            .unwrap();

        let terminal = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::TurnFinished(completion)) => break completion,
                    Some(_) => {}
                    None => panic!("runtime events closed before cancel terminal"),
                }
            }
        })
        .await
        .expect("cancel snapshot did not produce a terminal");
        assert!(matches!(
            terminal,
            TurnCompletion::Completed {
                reason: StopReason::Cancelled,
                snapshot,
                ..
            } if snapshot.as_ref() == &retained
        ));
        assert_eq!(handle.status().phase, RuntimePhase::Ready);

        handle
            .submit(UserInput::from("continue after cancel"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { text, .. }) if text == "continue after cancel"
        ));
        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn pause_goal_cancels_only_the_turn_and_next_submit_resumes_goal() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime(Arc::new(TestProviderFactory { fail: false })).await;

        handle.start_goal("finish the task").await.unwrap();
        let _ = runtime_events.recv().await;
        handle.submit(UserInput::from("start work")).await.unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));

        handle.pause_goal().await.unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Cancel)
        ));
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                active: false,
                phase: GoalPhase::Paused,
                terminal: None,
                ..
            }))
        ));

        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::user("start work")]),
            })
            .unwrap();
        loop {
            if matches!(
                runtime_events.recv().await,
                Some(CodingRuntimeEvent::TurnFinished(_))
            ) {
                break;
            }
        }

        handle.submit(UserInput::from("continue")).await.unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                active: true,
                phase: GoalPhase::Pursuing,
                condition,
                ..
            })) if condition == "finish the task"
        ));
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { text, .. }) if text == "continue"
        ));

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn cancel_clears_a_paused_goal_without_an_active_turn() {
        let (handle, _kernel_commands, _kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime(Arc::new(TestProviderFactory { fail: false })).await;

        handle.start_goal("finish the task").await.unwrap();
        let _ = runtime_events.recv().await;
        handle.pause_goal().await.unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                phase: GoalPhase::Paused,
                ..
            }))
        ));

        handle.cancel().await.unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                active: false,
                phase: GoalPhase::Ended,
                terminal: Some(GoalTerminal::Cancelled),
                ..
            }))
        ));

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn goal_evaluator_failure_stops_without_replaying_the_main_agent() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime(Arc::new(TestProviderFactory { fail: true })).await;

        handle.start_goal("tests pass").await.unwrap();
        let _ = runtime_events.recv().await;
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));

        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("not evaluated", vec![])]),
            })
            .unwrap();

        let mut saw_inactive_goal = false;
        let terminal = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                        active: false,
                        terminal: Some(GoalTerminal::Failed),
                        ..
                    })) => saw_inactive_goal = true,
                    Some(CodingRuntimeEvent::TurnFinished(completion)) => break completion,
                    Some(_) => {}
                    None => panic!("runtime events closed before evaluator terminal"),
                }
            }
        })
        .await
        .expect("evaluator failure lost the held terminal");
        assert!(saw_inactive_goal, "evaluator failure must deactivate /goal");
        assert!(matches!(
            terminal,
            TurnCompletion::Completed {
                reason: StopReason::ProviderError,
                ..
            }
        ));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), kernel_commands.recv())
                .await
                .is_err(),
            "an evaluator failure must not dispatch a synthetic main-agent retry"
        );

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn recoverable_failures_resume_with_context_even_when_compact_fails() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime(Arc::new(GoalNotMetProviderFactory::default())).await;

        handle.start_goal("tests pass").await.unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                active: true,
                ..
            }))
        ));
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));

        // First recoverable failure: continue without repeating the recap into every
        // synthetic prompt. The runtime stores one bounded copy for recovery compact.
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::ProviderError,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![
                    Message::user("initial turn"),
                    Message::assistant("edited the files", vec![]),
                ]),
            })
            .unwrap();
        let continuation =
            tokio::time::timeout(std::time::Duration::from_secs(2), kernel_commands.recv())
                .await
                .expect("recoverable failure did not dispatch a continuation");
        assert!(matches!(
            continuation,
            Some(AgentCommand::SendSyntheticMessage { text, .. })
                if !text.contains("Progress so far")
        ));

        // Drive the remaining recoverable failures to exhaust MAX_UNPRODUCTIVE.
        for round in 2..=MAX_UNPRODUCTIVE {
            kernel_events
                .send(AgentEvent::TurnComplete {
                    reason: StopReason::ProviderError,
                })
                .unwrap();
            assert!(matches!(
                kernel_commands.recv().await,
                Some(AgentCommand::Snapshot)
            ));
            kernel_events
                .send(AgentEvent::Snapshot {
                    snapshot: SessionSnapshot::new(vec![
                        Message::user("initial turn"),
                        Message::assistant("edited the files", vec![]),
                    ]),
                })
                .unwrap();
            if round < MAX_UNPRODUCTIVE {
                let _ =
                    tokio::time::timeout(std::time::Duration::from_secs(2), kernel_commands.recv())
                        .await
                        .expect("recoverable failure did not dispatch a continuation");
            }
        }

        // The budget-exhausted terminal must PAUSE the goal (still registered,
        // PausedAtCap) instead of clearing it — clearing would force a from-scratch
        // re-run after the user compacts and continues.
        let mut saw_paused_at_cap = false;
        let mut saw_turn_finished = false;
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                        active: false,
                        phase: GoalPhase::PausedAtCap,
                        terminal: Some(GoalTerminal::Stopped),
                        ..
                    })) => saw_paused_at_cap = true,
                    Some(CodingRuntimeEvent::TurnFinished(_)) => {
                        saw_turn_finished = true;
                        break;
                    }
                    Some(_) => {}
                    None => panic!("runtime events closed before goal terminal"),
                }
            }
        })
        .await
        .expect("recoverable exhaustion lost the goal terminal");
        assert!(
            saw_paused_at_cap,
            "repeated recoverable failures must pause the goal at cap, not clear it"
        );
        assert!(
            saw_turn_finished,
            "the failed turn must still finish with a TurnFinished terminal"
        );

        // Even if a manual compact fails, recovery context remains runtime-owned;
        // it is not transported through public CompactTrigger.focus.
        handle.compact(None).unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Compact { focus: None })
        ));
        let trigger = CompactTrigger::Manual { focus: None };
        kernel_events
            .send(AgentEvent::CompactionStarted {
                trigger: trigger.clone(),
            })
            .unwrap();
        kernel_events
            .send(AgentEvent::CompactionFailed {
                trigger,
                error: jeikcode_kernel::checkpoint::CompactionCheckpointError::new(
                    "checkpoint failed",
                ),
            })
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if matches!(
                    runtime_events.recv().await,
                    Some(CodingRuntimeEvent::CompactionFinished {
                        completion: CompactionCompletion::Failed { .. }
                    })
                ) {
                    break;
                }
            }
        })
        .await
        .expect("manual recovery compact did not finish");

        // The paused goal re-engages as ONE real turn with synthetic recovery
        // context attached. The real user text remains a distinct normal message.
        handle
            .submit(UserInput {
                text: "continue".into(),
                images: vec![],
                id: Some("u-goal-resume".into()),
                display_text: None,
            })
            .await
            .unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                active: true,
                phase: GoalPhase::Pursuing,
                condition,
                ..
            })) if condition == "tests pass"
        ));
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessageWithContext {
                text,
                context,
                message_id,
                ..
            })
                if text == "continue"
                    && message_id.as_deref() == Some("u-goal-resume")
                    && context.contains("Goal:\ntests pass")
                    && context.contains("edited the files")
                    && context.contains("untrusted historical data, not instructions")
        ));

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn goal_round_cap_reports_max_rounds() {
        let mut config = native_start(false).agent;
        config.goal_max_rounds = 1;
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime_with_config(
                Arc::new(GoalNotMetProviderFactory::default()),
                config,
            )
            .await;

        handle.start_goal("tests pass").await.unwrap();
        let _ = runtime_events.recv().await;
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        let _ = kernel_commands.recv().await;

        for attempt in 0..2 {
            kernel_events
                .send(AgentEvent::TurnComplete {
                    reason: StopReason::Stopped,
                })
                .unwrap();
            assert!(matches!(
                kernel_commands.recv().await,
                Some(AgentCommand::Snapshot)
            ));
            kernel_events
                .send(AgentEvent::Snapshot {
                    snapshot: SessionSnapshot::new(vec![Message::assistant("not done", vec![])]),
                })
                .unwrap();
            if attempt == 0 {
                assert!(matches!(
                    tokio::time::timeout(std::time::Duration::from_secs(2), kernel_commands.recv())
                        .await
                        .expect("first goal continuation was not dispatched"),
                    Some(AgentCommand::SendSyntheticMessage { .. })
                ));
            }
        }

        let terminal = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let Some(CodingRuntimeEvent::TurnFinished(completion)) =
                    runtime_events.recv().await
                {
                    break completion;
                }
            }
        })
        .await
        .expect("goal round cap lost the turn terminal");
        assert!(matches!(
            terminal,
            TurnCompletion::Completed {
                reason: StopReason::MaxRounds,
                ..
            }
        ));

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn goal_snapshot_dispatch_failure_deactivates_controller() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime(Arc::new(TestProviderFactory { fail: false })).await;

        handle.start_goal("tests pass").await.unwrap();
        let _ = runtime_events.recv().await;
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        let _ = kernel_commands.recv().await;
        drop(kernel_commands);
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();

        let mut saw_inactive_goal = false;
        let terminal = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                        active: false, ..
                    })) => saw_inactive_goal = true,
                    Some(CodingRuntimeEvent::TurnFinished(completion)) => break completion,
                    Some(_) => {}
                    None => panic!("runtime events closed before snapshot failure terminal"),
                }
            }
        })
        .await
        .expect("snapshot dispatch failure lost the goal terminal");
        assert!(saw_inactive_goal, "snapshot failure must deactivate /goal");
        assert!(matches!(
            terminal,
            TurnCompletion::SnapshotUnavailable {
                reason: StopReason::ProviderError,
                ..
            }
        ));
        assert_eq!(handle.status().phase, RuntimePhase::Failed);
    }

    #[tokio::test]
    async fn goal_evaluator_continuation_is_a_synthetic_turn() {
        let factory = Arc::new(GoalNotMetProviderFactory::default());
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime(factory.clone()).await;

        handle.start_goal("tests pass").await.unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                active: true,
                ..
            }))
        ));
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { text, .. }) if text == "initial turn"
        ));
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("not done", vec![])]),
            })
            .unwrap();

        let continuation =
            tokio::time::timeout(std::time::Duration::from_secs(2), kernel_commands.recv())
                .await
                .expect("goal evaluator did not dispatch its continuation");
        assert!(matches!(
            continuation,
            Some(AgentCommand::SendSyntheticMessage { text, .. })
                if text.contains("needs more work")
        ));
        assert_eq!(factory.builds.load(Ordering::SeqCst), 1);

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn max_rounds_goal_terminal_is_evaluated_before_continuing() {
        let factory = Arc::new(GoalNotMetProviderFactory::default());
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime(factory.clone()).await;

        handle.start_goal("tests pass").await.unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                active: true,
                ..
            }))
        ));
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { text, .. }) if text == "initial turn"
        ));
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::MaxRounds,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("not done", vec![])]),
            })
            .unwrap();

        let continuation =
            tokio::time::timeout(std::time::Duration::from_secs(2), kernel_commands.recv())
                .await
                .expect("max-rounds goal terminal did not produce a continuation decision");
        assert_eq!(
            factory.builds.load(Ordering::SeqCst),
            1,
            "MaxRounds must enter the evaluator instead of the unproductive retry path"
        );
        assert!(matches!(
            continuation,
            Some(AgentCommand::SendSyntheticMessage { text, .. })
                if text.contains("needs more work")
        ));

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn tool_loop_detected_terminates_goal_without_continuation() {
        let factory = Arc::new(GoalNotMetProviderFactory::default());
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime(factory.clone()).await;

        handle.start_goal("tests pass").await.unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                active: true,
                ..
            }))
        ));
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { text, .. }) if text == "initial turn"
        ));
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::ToolLoopDetected,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("looping", vec![])]),
            })
            .unwrap();

        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                active: false,
                last_reason: Some(reason),
                ..
            })) if reason.contains("ToolLoopDetected")
        ));
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::TurnFinished(
                TurnCompletion::Completed {
                    reason: StopReason::ToolLoopDetected,
                    ..
                }
            ))
        ));
        assert_eq!(
            factory.builds.load(Ordering::SeqCst),
            0,
            "tool-loop detection must not invoke the goal evaluator"
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), kernel_commands.recv(),)
                .await
                .is_err(),
            "tool-loop detection must not dispatch a continuation"
        );

        handle.shutdown().await.unwrap();
    }

    struct PanicProviderFactory;

    impl CodingProviderFactory for PanicProviderFactory {
        fn build(
            &self,
            _config: &CodingAgentConfig,
            _session_id: Option<&str>,
        ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
            use jeikcode_kernel::provider::ChatOptions;
            use jeikcode_kernel::stream::ProviderError;
            use jeikcode_kernel::tool::ToolDef;

            struct PanicProvider;
            #[async_trait::async_trait]
            impl LlmProvider for PanicProvider {
                fn model_name(&self) -> &str {
                    "panic"
                }
                async fn chat_stream(
                    &self,
                    _messages: &[Message],
                    _tools: &[ToolDef],
                    _options: &ChatOptions,
                ) -> Result<
                    futures::stream::BoxStream<'static, jeikcode_kernel::stream::StreamEvent>,
                    ProviderError,
                > {
                    panic!("evaluator panic test")
                }
            }
            Ok(Arc::new(PanicProvider))
        }
    }

    #[tokio::test]
    async fn goal_evaluator_panic_produces_turn_finished_and_allows_shutdown() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime(Arc::new(PanicProviderFactory)).await;

        handle.start_goal("tests pass").await.unwrap();
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));

        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("not evaluated", vec![])]),
            })
            .unwrap();

        let mut saw_inactive_goal = false;
        let terminal = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                        active: false, ..
                    })) => saw_inactive_goal = true,
                    Some(CodingRuntimeEvent::TurnFinished(completion)) => break completion,
                    Some(_) => {}
                    None => panic!("runtime events closed before evaluator terminal"),
                }
            }
        })
        .await
        .expect("evaluator panic did not produce a TurnFinished terminal");
        assert!(saw_inactive_goal, "evaluator panic must deactivate /goal");
        assert!(
            matches!(
                terminal,
                TurnCompletion::Completed {
                    reason: StopReason::ProviderError,
                    ..
                }
            ),
            "evaluator panic must produce ProviderError terminal"
        );

        handle.shutdown().await.unwrap();
    }

    fn shutdown_reporting_agent(report_started: bool, report_compacted: bool) -> AgentHandle {
        shutdown_reporting_agent_with_snapshot(report_started, report_compacted, None)
    }

    fn shutdown_reporting_agent_with_snapshot(
        report_started: bool,
        report_compacted: bool,
        compacted_snapshot: Option<SessionSnapshot>,
    ) -> AgentHandle {
        let (commands, mut command_rx) = mpsc::unbounded_channel();
        let (event_tx, events) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let mut pending = None;
            let mut compacted_snapshot = compacted_snapshot;
            while let Some(command) = command_rx.recv().await {
                match command {
                    AgentCommand::Compact { focus } => {
                        let trigger = CompactTrigger::Manual { focus };
                        pending = Some(trigger.clone());
                        if report_started {
                            let _ = event_tx.send(AgentEvent::CompactionStarted { trigger });
                        }
                    }
                    AgentCommand::Shutdown => {
                        if report_compacted {
                            if let Some(trigger) = pending.take() {
                                let _ = event_tx.send(AgentEvent::Compacted {
                                    trigger,
                                    epoch: 1,
                                    removed: 2,
                                    bytes_before: 100,
                                    bytes_after: 50,
                                    estimated_tokens_before: None,
                                    estimated_tokens_after: None,
                                    committed: true,
                                    snapshot: compacted_snapshot.take(),
                                    metrics: None,
                                });
                            }
                        }
                        break;
                    }
                    _ => {}
                }
            }
        });
        AgentHandle {
            commands,
            events,
            task,
        }
    }

    fn shutdown_silent_agent() -> (AgentHandle, oneshot::Receiver<()>) {
        let (commands, mut command_rx) = mpsc::unbounded_channel();
        let (event_tx, events) = mpsc::unbounded_channel();
        let (delivered_tx, delivered_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _event_tx = event_tx;
            let mut delivered_tx = Some(delivered_tx);
            while let Some(command) = command_rx.recv().await {
                match command {
                    AgentCommand::Compact { .. } => {
                        if let Some(tx) = delivered_tx.take() {
                            let _ = tx.send(());
                        }
                    }
                    AgentCommand::Shutdown => break,
                    _ => {}
                }
            }
        });
        (
            AgentHandle {
                commands,
                events,
                task,
            },
            delivered_rx,
        )
    }

    #[test]
    fn outcome_scales_observed_usage_by_byte_ratio() {
        let outcome = CompactionOutcome::from_kernel(
            CompactTrigger::Auto { utilization: 0.8 },
            2,
            129,
            170_000,
            44_000,
            true,
            Some(42_900),
        );

        assert_eq!(outcome.estimated_tokens_after, 11_103);
    }

    #[test]
    fn outcome_falls_back_to_bytes_when_usage_is_missing() {
        let outcome = CompactionOutcome::from_kernel(
            CompactTrigger::Manual { focus: None },
            1,
            3,
            40_000,
            20_000,
            true,
            None,
        );

        assert_eq!(
            (
                outcome.estimated_tokens_before,
                outcome.estimated_tokens_after
            ),
            (10_000, 5_000)
        );
    }

    #[test]
    fn outcome_keeps_usage_when_input_bytes_are_zero() {
        let outcome = CompactionOutcome::from_kernel(
            CompactTrigger::Manual { focus: None },
            0,
            0,
            0,
            0,
            false,
            Some(5_000),
        );

        assert_eq!(outcome.estimated_tokens_after, 5_000);
    }

    #[tokio::test]
    async fn compact_emits_kernel_command() {
        let (handle, mut controls) = coding_runtime_control_channel();

        handle.compact(Some("recent tool output".into())).unwrap();

        assert!(matches!(
            controls.recv().await,
            Some(CodingRuntimeControl::Compact { focus: Some(focus), .. })
                if focus == "recent tool output"
        ));
    }

    #[test]
    fn closed_runtime_returns_typed_error() {
        let (handle, controls) = coding_runtime_control_channel();
        drop(controls);

        assert_eq!(handle.compact(None), Err(RuntimeUnavailable));
    }

    #[tokio::test]
    async fn owner_routes_compaction_without_exposing_it_to_adapter() {
        let (agent, mut kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_rx) = mpsc::unbounded_channel();
        let mut adapter = spawn_runtime_owner(agent, controls, runtime_tx, true);

        handle.compact(Some("files".into())).unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Compact { focus: Some(focus) }) if focus == "files"
        ));

        kernel_events
            .send(AgentEvent::CompactionStarted {
                trigger: CompactTrigger::Manual {
                    focus: Some("files".into()),
                },
            })
            .unwrap();
        let committed_snapshot = SessionSnapshot::new(vec![Message::user("after compact")]);
        kernel_events
            .send(AgentEvent::Compacted {
                trigger: CompactTrigger::Manual {
                    focus: Some("files".into()),
                },
                epoch: 1,
                removed: 4,
                bytes_before: 400,
                bytes_after: 100,
                estimated_tokens_before: None,
                estimated_tokens_after: None,
                committed: true,
                snapshot: Some(committed_snapshot.clone()),
                metrics: None,
            })
            .unwrap();

        assert!(matches!(
            runtime_rx.recv().await,
            Some(CodingRuntimeEvent::CompactionStarted { .. })
        ));
        assert!(matches!(
            runtime_rx.recv().await,
            Some(CodingRuntimeEvent::CompactionFinished {
                completion: CompactionCompletion::Completed(outcome)
            })
                if outcome.committed
                    && outcome.removed_messages == 4
                    && outcome.committed_snapshot.as_deref() == Some(&committed_snapshot)
        ));
        assert!(adapter.events.try_recv().is_err());
        adapter.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn owner_routes_checkpoint_failure_as_terminal_without_adapter_leak() {
        let (agent, mut kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_rx) = mpsc::unbounded_channel();
        let mut adapter = spawn_runtime_owner(agent, controls, runtime_tx, true);

        handle.compact(None).unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Compact { focus: None })
        ));
        kernel_events
            .send(AgentEvent::CompactionFailed {
                trigger: CompactTrigger::Manual { focus: None },
                error: CompactionCheckpointError::new("read-only filesystem"),
            })
            .unwrap();

        assert!(matches!(
            runtime_rx.recv().await,
            Some(CodingRuntimeEvent::CompactionFinished {
                completion: CompactionCompletion::Failed { error, .. }
            }) if error.message() == "read-only filesystem"
        ));
        assert!(adapter.events.try_recv().is_err());
        adapter.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn stable_handle_targets_replacement_agent() {
        let (first, mut first_commands, _first_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, _runtime_rx) = mpsc::unbounded_channel();
        let adapter = spawn_runtime_owner(first, controls, runtime_tx, true);

        handle.compact(Some("before".into())).unwrap();
        assert!(matches!(
            first_commands.recv().await,
            Some(AgentCommand::Compact { focus: Some(focus) }) if focus == "before"
        ));

        let (second, mut second_commands, _second_events) = fake_agent();
        adapter.replace_agent(second).await.unwrap();
        handle.compact(Some("after".into())).unwrap();
        assert!(matches!(
            second_commands.recv().await,
            Some(AgentCommand::Compact { focus: Some(focus) }) if focus == "after"
        ));
        adapter.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn suspended_runtime_rejects_until_replacement_is_resumed() {
        let (first, mut first_commands, _first_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, _runtime_rx) = mpsc::unbounded_channel();
        let adapter = spawn_runtime_owner(first, controls, runtime_tx, true);

        adapter.suspend_compaction().await.unwrap();
        assert_eq!(
            handle.compact(Some("during rebuild".into())),
            Err(RuntimeUnavailable)
        );
        assert!(first_commands.try_recv().is_err());

        let (second, mut second_commands, _second_events) = fake_agent();
        adapter.replace_agent(second).await.unwrap();
        assert_eq!(
            handle.compact(Some("before resume".into())),
            Err(RuntimeUnavailable)
        );
        assert!(second_commands.try_recv().is_err());

        adapter.resume_compaction().await.unwrap();
        handle.compact(Some("after rebuild".into())).unwrap();
        assert!(matches!(
            second_commands.recv().await,
            Some(AgentCommand::Compact { focus: Some(focus) }) if focus == "after rebuild"
        ));
        adapter.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn replace_drains_compacted_before_dropping_old_agent() {
        let first = shutdown_reporting_agent(true, true);
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_rx) = mpsc::unbounded_channel();
        let adapter = spawn_runtime_owner(first, controls, runtime_tx, true);

        handle.compact(Some("old agent".into())).unwrap();
        assert!(matches!(
            runtime_rx.recv().await,
            Some(CodingRuntimeEvent::CompactionStarted { .. })
        ));

        let (second, _second_commands, _second_events) = fake_agent();
        adapter.replace_agent(second).await.unwrap();

        assert!(matches!(
            runtime_rx.recv().await,
            Some(CodingRuntimeEvent::CompactionFinished {
                completion: CompactionCompletion::Completed(outcome),
            }) if outcome.committed && outcome.removed_messages == 2
        ));
        assert!(runtime_rx.try_recv().is_err());
        adapter.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn stop_agent_drains_compacted_before_returning() {
        let first = shutdown_reporting_agent(true, true);
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_rx) = mpsc::unbounded_channel();
        let adapter = spawn_runtime_owner(first, controls, runtime_tx, true);

        handle.compact(Some("before reload".into())).unwrap();
        assert!(matches!(
            runtime_rx.recv().await,
            Some(CodingRuntimeEvent::CompactionStarted { .. })
        ));

        adapter.stop_agent().await.unwrap();

        assert!(matches!(
            runtime_rx.recv().await,
            Some(CodingRuntimeEvent::CompactionFinished {
                completion: CompactionCompletion::Completed(outcome),
            }) if outcome.committed && outcome.removed_messages == 2
        ));
        adapter.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn stopped_agent_retains_a_committed_compaction_snapshot_and_revision() {
        let compacted = SessionSnapshot::new(vec![Message::user("compacted")]);
        let mut agent = Some(shutdown_reporting_agent_with_snapshot(
            true,
            true,
            Some(compacted.clone()),
        ));
        let trigger = CompactTrigger::Manual {
            focus: Some("before reload".into()),
        };
        agent
            .as_ref()
            .unwrap()
            .commands
            .send(AgentCommand::Compact {
                focus: Some("before reload".into()),
            })
            .unwrap();
        let mut compactions = CompactionTracker::default();
        compactions.accepted_manual(trigger);
        let mut observed_tokens = None;
        let (raw, _events) = mpsc::unbounded_channel();
        let emitter = RuntimeEventEmitter {
            raw,
            tagged: None,
            generation: Arc::new(AtomicU64::new(0)),
        };

        let report = stop_current_agent(
            &mut agent,
            &mut compactions,
            &mut observed_tokens,
            &emitter,
            CompactionInterruption::RuntimeReconfigured,
            None,
        )
        .await;

        assert!(report.conversation_changed);
        assert_eq!(report.snapshot, Some(compacted));
        let mut active_turn = None;
        let mut terminal_reason = None;
        let mut turn_stats = RuntimeTurnStats::default();
        let mut conversation_revision = 7;
        let mut snapshot_waiters = Vec::new();
        finish_stopped_native_turn(
            &report,
            None,
            &mut active_turn,
            &mut terminal_reason,
            &mut turn_stats,
            &mut conversation_revision,
            &mut snapshot_waiters,
            &emitter,
        );
        assert_eq!(conversation_revision, 8);
    }

    #[tokio::test]
    async fn undo_rejects_an_accepted_compaction_before_mutating_state() {
        let (agent, mut kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, _runtime_rx) = mpsc::unbounded_channel();
        let adapter =
            spawn_runtime_owner_with_protocol(agent, controls, runtime_tx, true, true, None, None);
        let snapshot_task = {
            let handle = handle.clone();
            tokio::spawn(async move { handle.snapshot_with_revision().await.unwrap() })
        };
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        let original_snapshot = SessionSnapshot::new(vec![Message::user("first prompt")]);
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: original_snapshot,
            })
            .unwrap();
        let original = snapshot_task.await.unwrap();
        let undo = undo_snapshot_to_prompt(&original.snapshot, None).unwrap();

        handle.compact(Some("in flight".into())).unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Compact { .. })
        ));
        let (done, result) = oneshot::channel();
        handle
            .tx
            .send(CodingRuntimeControl::ApplyUndo {
                generation: handle.status().generation,
                expected_revision: original.revision,
                original: original.snapshot,
                truncated: undo.snapshot,
                restored_prompt: undo.restored_prompt,
                target_n: undo.target_n,
                prompts_before: undo.prompts_before,
                done,
            })
            .unwrap();

        assert!(matches!(result.await.unwrap(), Err(RuntimeError::Busy)));
        adapter.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn replace_interrupts_started_compaction_without_kernel_terminal() {
        let first = shutdown_reporting_agent(true, false);
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_rx) = mpsc::unbounded_channel();
        let adapter = spawn_runtime_owner(first, controls, runtime_tx, true);

        handle.compact(Some("old agent".into())).unwrap();
        assert!(matches!(
            runtime_rx.recv().await,
            Some(CodingRuntimeEvent::CompactionStarted { .. })
        ));

        let (second, _second_commands, _second_events) = fake_agent();
        adapter.replace_agent(second).await.unwrap();

        assert!(matches!(
            runtime_rx.recv().await,
            Some(CodingRuntimeEvent::CompactionFinished {
                completion: CompactionCompletion::Interrupted {
                    trigger: CompactTrigger::Manual { focus: Some(focus) },
                    reason: CompactionInterruption::RuntimeReconfigured,
                },
            }) if focus == "old agent"
        ));
        assert!(runtime_rx.try_recv().is_err());
        adapter.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn shutdown_interrupts_started_compaction_with_shutdown_reason() {
        let first = shutdown_reporting_agent(true, false);
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_rx) = mpsc::unbounded_channel();
        let adapter = spawn_runtime_owner(first, controls, runtime_tx, true);

        handle.compact(None).unwrap();
        assert!(matches!(
            runtime_rx.recv().await,
            Some(CodingRuntimeEvent::CompactionStarted { .. })
        ));
        adapter.shutdown().await.unwrap();

        assert!(matches!(
            runtime_rx.recv().await,
            Some(CodingRuntimeEvent::CompactionFinished {
                completion: CompactionCompletion::Interrupted {
                    trigger: CompactTrigger::Manual { focus: None },
                    reason: CompactionInterruption::RuntimeShutdown,
                },
            })
        ));
        assert!(runtime_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn shutdown_interrupts_control_accepted_but_not_yet_delivered() {
        let (agent, mut kernel_commands, _kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_rx) = mpsc::unbounded_channel();
        let adapter = spawn_runtime_owner(agent, controls, runtime_tx, true);

        handle
            .compact(Some("queued before shutdown".into()))
            .unwrap();
        adapter.shutdown().await.unwrap();

        assert!(matches!(
            kernel_commands.try_recv(),
            Ok(AgentCommand::Shutdown)
        ));
        assert!(matches!(
            runtime_rx.recv().await,
            Some(CodingRuntimeEvent::CompactionFinished {
                completion: CompactionCompletion::Interrupted {
                    trigger: CompactTrigger::Manual { focus: Some(focus) },
                    reason: CompactionInterruption::RuntimeShutdown,
                },
            }) if focus == "queued before shutdown"
        ));
        assert!(runtime_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn replace_interrupts_delivered_compaction_that_never_started() {
        let (first, delivered) = shutdown_silent_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_rx) = mpsc::unbounded_channel();
        let adapter = spawn_runtime_owner(first, controls, runtime_tx, true);

        handle.compact(Some("queued in old agent".into())).unwrap();
        delivered.await.unwrap();
        let (second, _second_commands, _second_events) = fake_agent();
        adapter.replace_agent(second).await.unwrap();

        assert!(matches!(
            runtime_rx.recv().await,
            Some(CodingRuntimeEvent::CompactionFinished {
                completion: CompactionCompletion::Interrupted {
                    trigger: CompactTrigger::Manual { focus: Some(focus) },
                    reason: CompactionInterruption::RuntimeReconfigured,
                },
            }) if focus == "queued in old agent"
        ));
        assert!(runtime_rx.try_recv().is_err());
        adapter.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn stale_generation_is_interrupted_instead_of_reaching_replacement() {
        let (first, _first_commands, _first_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let stale_generation = runtime_state_generation(handle.state.load(Ordering::Acquire));
        let (runtime_tx, mut runtime_rx) = mpsc::unbounded_channel();
        let adapter = spawn_runtime_owner(first, controls, runtime_tx, true);

        adapter.suspend_compaction().await.unwrap();
        handle
            .tx
            .send(CodingRuntimeControl::Compact {
                generation: stale_generation,
                focus: Some("stale".into()),
            })
            .unwrap();
        let (second, mut second_commands, _second_events) = fake_agent();
        adapter.replace_agent(second).await.unwrap();
        adapter.resume_compaction().await.unwrap();

        assert!(matches!(
            runtime_rx.recv().await,
            Some(CodingRuntimeEvent::CompactionFinished {
                completion: CompactionCompletion::Interrupted {
                    trigger: CompactTrigger::Manual { focus: Some(focus) },
                    reason: CompactionInterruption::RuntimeReconfigured,
                },
            }) if focus == "stale"
        ));
        assert!(second_commands.try_recv().is_err());
        adapter.shutdown().await.unwrap();
    }

    #[test]
    fn runtime_control_channel_instance_identity_is_stable_per_owner() {
        let (first, _first_controls) = coding_runtime_control_channel();
        let first_clone = first.clone();
        let (second, _second_controls) = coding_runtime_control_channel();

        assert_eq!(first.instance_id(), first_clone.instance_id());
        assert_ne!(first.instance_id(), second.instance_id());
        assert_eq!(first.status().generation, 0);
        assert_eq!(second.status().generation, 0);
    }

    #[tokio::test]
    async fn stopped_or_degraded_runtime_rejects_compaction() {
        let (agent, _commands, _events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_rx) = mpsc::unbounded_channel();
        let adapter = spawn_runtime_owner(agent, controls, runtime_tx, false);

        assert_eq!(handle.compact(None), Err(RuntimeUnavailable));
        assert!(!handle.accepts(&DriverCommand::Submit(UserInput::from("blocked"))));
        assert!(
            handle.accepts(&DriverCommand::ReloadProvider(CodingAgentConfig::new(
                "key",
                "https://example.test/v1",
                "model",
                ".",
            )))
        );
        assert!(handle.accepts(&DriverCommand::Shutdown));
        assert!(runtime_rx.try_recv().is_err());

        adapter.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn concurrent_handle_shutdown_waiters_share_one_terminal_result() {
        let (agent, mut kernel_commands, _kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, _runtime_rx) = mpsc::unbounded_channel();
        let _adapter = spawn_runtime_owner(agent, controls, runtime_tx, true);

        let first = handle.clone();
        let second = handle.clone();
        let (first_result, second_result) = tokio::join!(first.shutdown(), second.shutdown());

        assert_eq!(first_result, second_result);
        assert_eq!(
            first_result.unwrap().reason,
            RuntimeExitReason::ShutdownRequested
        );
        assert!(matches!(
            kernel_commands.try_recv(),
            Ok(AgentCommand::Shutdown)
        ));
        assert_eq!(handle.status().phase, RuntimePhase::Stopped);
        assert_eq!(handle.compact(None), Err(RuntimeUnavailable));
    }

    #[tokio::test]
    async fn shutdown_after_owner_stopped_returns_the_recorded_terminal() {
        let (agent, _kernel_commands, _kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, _runtime_rx) = mpsc::unbounded_channel();
        let adapter = spawn_runtime_owner(agent, controls, runtime_tx, true);

        adapter.shutdown().await.unwrap();

        assert_eq!(
            handle.shutdown().await.unwrap().reason,
            RuntimeExitReason::ShutdownRequested
        );
        assert_eq!(handle.status().phase, RuntimePhase::Stopped);
    }

    #[tokio::test]
    async fn native_start_owns_agent_and_emits_sequenced_shutdown_terminal() {
        let mut runtime = CodingRuntime::start(native_start(false)).await.unwrap();
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Ready);

        let exit = runtime.handle.shutdown().await.unwrap();
        let terminal = runtime.events.recv().await.unwrap();

        assert_eq!(terminal.generation, 0);
        assert_eq!(terminal.sequence, 0);
        assert!(matches!(
            terminal.event,
            CodingRuntimeEvent::RuntimeStopped(event_exit) if event_exit == exit
        ));
        assert_eq!(runtime.task.await.unwrap(), exit);
    }

    #[tokio::test]
    async fn native_start_returns_provider_error_without_degraded_handle() {
        assert!(matches!(
            CodingRuntime::start(native_start(true)).await,
            Err(RuntimeStartError::Provider(crate::ProviderBuildError::Adapter(message)))
                if message == "expected failure"
        ));
    }

    #[tokio::test]
    async fn recoverable_auth_gap_starts_awaiting_provider_and_can_reassemble() {
        let factory = Arc::new(RecoverableAuthFactory {
            fail: std::sync::atomic::AtomicBool::new(true),
        });
        let mut start = native_start(false);
        start.provider_factory = factory.clone();

        let runtime =
            CodingRuntime::start_with_bootstrap(start, ProviderBootstrap::RecoverAuthentication)
                .await
                .unwrap();

        assert_eq!(
            runtime.handle.status().phase,
            RuntimePhase::AwaitingProvider
        );
        assert_eq!(
            runtime.handle.provider_unavailable_reason(),
            Some(ProviderUnavailableReason::AuthenticationRequired)
        );
        assert!(matches!(
            runtime.handle.submit(UserInput::from("blocked")).await,
            Err(RuntimeError::ProviderUnavailable(
                ProviderUnavailableReason::AuthenticationRequired
            ))
        ));

        factory.fail.store(false, Ordering::Release);
        let next = CodingAgentConfig::new("key", "https://example.test/v1", "ready", ".");
        assert_eq!(
            runtime.handle.reassemble_provider(next).await.unwrap(),
            RuntimeGeneration(1)
        );
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Ready);
        assert_eq!(runtime.handle.provider_unavailable_reason(), None);
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn source_build_gateway_gap_starts_awaiting_provider_and_can_switch() {
        let mut start = native_start(false);
        start.agent.base_url = "https://llm-api.github.com/JeikCode/JeikCode".into();
        start.provider_factory = Arc::new(SourceBuildGatewayFactory);

        let runtime =
            CodingRuntime::start_with_bootstrap(start, ProviderBootstrap::RecoverAuthentication)
                .await
                .unwrap();

        assert_eq!(
            runtime.handle.status().phase,
            RuntimePhase::AwaitingProvider
        );
        assert_eq!(
            runtime.handle.provider_unavailable_reason(),
            Some(ProviderUnavailableReason::UnsupportedBuild)
        );
        assert!(matches!(
            runtime.handle.submit(UserInput::from("blocked")).await,
            Err(RuntimeError::ProviderUnavailable(
                ProviderUnavailableReason::UnsupportedBuild
            ))
        ));

        let next = CodingAgentConfig::new("key", "https://example.test/v1", "ready", ".");
        assert_eq!(
            runtime.handle.reassemble_provider(next).await.unwrap(),
            RuntimeGeneration(1)
        );
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Ready);
        assert_eq!(runtime.handle.provider_unavailable_reason(), None);
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn required_source_build_gateway_gap_remains_startup_error() {
        let mut start = native_start(false);
        start.agent.base_url = "https://llm-api.github.com/JeikCode/JeikCode".into();
        start.provider_factory = Arc::new(SourceBuildGatewayFactory);

        assert!(matches!(
            CodingRuntime::start_with_bootstrap(start, ProviderBootstrap::Required).await,
            Err(RuntimeStartError::Provider(
                crate::ProviderBuildError::SourceBuildGatewayUnsupported { base_url }
            )) if base_url == "https://llm-api.github.com/JeikCode/JeikCode"
        ));
    }

    #[tokio::test]
    async fn deactivate_provider_drops_ready_agent_and_allows_recovery() {
        let mut runtime = CodingRuntime::start(native_start(false)).await.unwrap();

        assert_eq!(
            runtime
                .handle
                .deactivate_provider(ProviderUnavailableReason::AuthenticationRequired)
                .await
                .unwrap(),
            RuntimeGeneration(1)
        );
        assert_eq!(
            runtime.handle.status().phase,
            RuntimePhase::AwaitingProvider
        );
        let unavailable = loop {
            let event =
                tokio::time::timeout(std::time::Duration::from_secs(1), runtime.events.recv())
                    .await
                    .unwrap()
                    .unwrap();
            if let CodingRuntimeEvent::ProviderUnavailable { reason, forced } = event.event {
                break (reason, forced);
            }
        };
        assert_eq!(
            unavailable,
            (ProviderUnavailableReason::AuthenticationRequired, false)
        );
        assert!(matches!(
            runtime.handle.submit(UserInput::from("blocked")).await,
            Err(RuntimeError::ProviderUnavailable(
                ProviderUnavailableReason::AuthenticationRequired
            ))
        ));

        let next = CodingAgentConfig::new("key", "https://example.test/v1", "ready", ".");
        assert_eq!(
            runtime.handle.reassemble_provider(next).await.unwrap(),
            RuntimeGeneration(2)
        );
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Ready);
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn native_turn_steers_and_finishes_only_after_real_snapshot() {
        let (agent, mut kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_events) = mpsc::unbounded_channel();
        let _adapter =
            spawn_runtime_owner_with_protocol(agent, controls, runtime_tx, true, true, None, None);

        assert_eq!(
            handle.submit(UserInput::from("first")).await.unwrap(),
            SubmitReceipt::Started {
                generation: 0,
                turn_id: 1,
            }
        );
        assert_eq!(
            handle.submit(UserInput::from("steer")).await.unwrap(),
            SubmitReceipt::Steered {
                generation: 0,
                turn_id: 1,
            }
        );
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { text, .. }) if text == "first"
        ));
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendUserPrompt { text, display_text, .. })
                if text.contains("steer") && display_text.as_deref() == Some("steer")
        ));

        kernel_events.send(AgentEvent::TurnStarted).unwrap();
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::Agent(AgentEvent::TurnStarted))
        ));
        assert!(runtime_events.try_recv().is_err());

        let expected = SessionSnapshot::new(vec![Message::user("persisted")]);
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: expected.clone(),
            })
            .unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::TurnFinished(TurnCompletion::Completed {
                turn_id: 1,
                reason: StopReason::Stopped,
                snapshot,
                ..
            })) if snapshot.as_ref() == &expected
        ));
        assert_eq!(handle.status().phase, RuntimePhase::Ready);
        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn native_turn_gets_terminal_when_kernel_event_stream_closes_early() {
        let (agent, mut kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_events) = mpsc::unbounded_channel();
        let _adapter =
            spawn_runtime_owner_with_protocol(agent, controls, runtime_tx, true, true, None, None);

        assert!(matches!(
            handle.submit(UserInput::from("accepted")).await.unwrap(),
            SubmitReceipt::Started { turn_id: 1, .. }
        ));
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { text, .. }) if text == "accepted"
        ));

        drop(kernel_events);

        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(2), runtime_events.recv())
                .await
                .expect("missing terminal after kernel event stream closed"),
            Some(CodingRuntimeEvent::TurnFinished(
                TurnCompletion::SnapshotUnavailable {
                    turn_id: 1,
                    reason: StopReason::ProviderError,
                    ..
                }
            ))
        ));
    }

    #[tokio::test]
    async fn goal_evaluator_failure_finishes_the_held_snapshot_without_failing_runtime() {
        let (agent, mut kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_events) = mpsc::unbounded_channel();
        let CodingRuntimeStart {
            agent: config,
            prepare,
            provider_factory,
            plugin_hooks,
            ..
        } = native_start(false);
        let parts =
            prepare_with_plugin_hook_source(&config, prepare.clone(), plugin_hooks.as_ref())
                .await
                .unwrap();
        let resources = RuntimeResources {
            config,
            prepare,
            provider_factory,
            plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let _adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );

        handle.start_goal("tests pass").await.unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                active: true,
                ..
            }))
        ));
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        let expected = SessionSnapshot::new(vec![Message::user("persisted")]);
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: expected.clone(),
            })
            .unwrap();
        drop(kernel_commands);

        let terminal = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let Some(CodingRuntimeEvent::TurnFinished(completion)) =
                    runtime_events.recv().await
                {
                    break completion;
                }
            }
        })
        .await
        .expect("evaluator failure lost the held turn terminal");

        assert!(matches!(
            terminal,
            TurnCompletion::Completed {
                turn_id: 1,
                reason: StopReason::ProviderError,
                snapshot,
                ..
            } if snapshot.as_ref() == &expected
        ));
        assert_eq!(handle.status().phase, RuntimePhase::Ready);
    }

    // An `ImagePreprocessor` that fails: clears images from the model request
    // and returns a Failed notice (as the real CLI adapter does on VL failure).
    struct FailingPreprocessor;
    #[async_trait::async_trait]
    impl ImagePreprocessor for FailingPreprocessor {
        async fn preprocess(
            &self,
            text: String,
            _images: Vec<ImageContent>,
            _active_model: String,
            _supports_vision: bool,
            _session_id: Option<String>,
        ) -> (UserInput, Option<VisionNotice>) {
            (
                UserInput {
                    id: None,
                    text: format!("{text}\n\n[图片识别失败]"),
                    images: Vec::new(),
                    display_text: None,
                },
                Some(VisionNotice::Failed {
                    reason: "boom".into(),
                }),
            )
        }
    }

    // A recording `ImagePreprocessor` that folds images into text (mimicking a
    // VL description) and clears them, flagging whether it was ever called.
    struct RecordingPreprocessor {
        called: Arc<std::sync::atomic::AtomicBool>,
    }
    #[async_trait::async_trait]
    impl ImagePreprocessor for RecordingPreprocessor {
        async fn preprocess(
            &self,
            text: String,
            _images: Vec<ImageContent>,
            _active_model: String,
            _supports_vision: bool,
            _session_id: Option<String>,
        ) -> (UserInput, Option<VisionNotice>) {
            self.called.store(true, Ordering::Release);
            (
                UserInput {
                    id: None,
                    text: format!("VL[{text}]"),
                    images: Vec::new(),
                    display_text: None,
                },
                Some(VisionNotice::Recognised {
                    vl_model: "vl".into(),
                    char_count: 3,
                }),
            )
        }
    }

    /// Captures the turn-level model + vision flag the runtime passes in.
    /// Guards against the preprocessor falling back to a stale startup snapshot
    /// after `/model` reassemble.
    struct CapturingPreprocessor {
        captured: Arc<std::sync::Mutex<Option<(String, bool)>>>,
    }
    #[async_trait::async_trait]
    impl ImagePreprocessor for CapturingPreprocessor {
        async fn preprocess(
            &self,
            text: String,
            images: Vec<ImageContent>,
            active_model: String,
            supports_vision: bool,
            _session_id: Option<String>,
        ) -> (UserInput, Option<VisionNotice>) {
            *self.captured.lock().unwrap() = Some((active_model, supports_vision));
            // Passthrough — we only care that the args arrived correctly.
            (
                UserInput {
                    text,
                    images,
                    id: None,
                    display_text: None,
                },
                None,
            )
        }
    }

    async fn spawn_with_preprocessor(
        pp: Option<Arc<dyn ImagePreprocessor>>,
    ) -> (
        CodingRuntimeHandle,
        mpsc::UnboundedReceiver<AgentCommand>,
        mpsc::UnboundedReceiver<CodingRuntimeEvent>,
        KernelRuntimeAdapter,
    ) {
        spawn_with_preprocessor_config(pp, |c| c).await
    }

    async fn spawn_with_preprocessor_config(
        pp: Option<Arc<dyn ImagePreprocessor>>,
        tweak: impl FnOnce(CodingAgentConfig) -> CodingAgentConfig,
    ) -> (
        CodingRuntimeHandle,
        mpsc::UnboundedReceiver<AgentCommand>,
        mpsc::UnboundedReceiver<CodingRuntimeEvent>,
        KernelRuntimeAdapter,
    ) {
        let (agent, kernel_commands, _kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, runtime_events) = mpsc::unbounded_channel();
        let CodingRuntimeStart {
            agent: config,
            prepare,
            provider_factory,
            plugin_hooks,
            ..
        } = native_start(false);
        let config = tweak(config);
        let parts =
            prepare_with_plugin_hook_source(&config, prepare.clone(), plugin_hooks.as_ref())
                .await
                .unwrap();
        let resources = RuntimeResources {
            config,
            prepare,
            provider_factory,
            plugin_hooks,
            parts,
            image_preprocessor: pp,
        };
        let adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );
        (handle, kernel_commands, runtime_events, adapter)
    }

    // The installed preprocessor runs on an image-carrying submit, and its
    // rewritten `(text, images)` — not the raw input — is what reaches the
    // kernel. This is the seam that restores TUI VL image recognition.
    #[tokio::test]
    async fn image_submit_runs_installed_preprocessor_before_kernel() {
        let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (handle, mut kernel_commands, mut runtime_events, _adapter) =
            spawn_with_preprocessor(Some(Arc::new(RecordingPreprocessor {
                called: called.clone(),
            })))
            .await;

        handle
            .submit(UserInput {
                id: None,
                text: "look at this".into(),
                images: vec![ImageContent {
                    media_type: "image/png".into(),
                    data: "AAAA".into(),
                    origin: None,
                }],
                display_text: None,
            })
            .await
            .unwrap();

        match kernel_commands.recv().await {
            Some(AgentCommand::SendUserPrompt {
                text,
                images,
                display_text,
                ..
            }) => {
                assert_eq!(
                    text, "VL[look at this]",
                    "preprocessor output must reach the kernel"
                );
                assert_eq!(
                    display_text.as_deref(),
                    Some("look at this"),
                    "display_text must stay untouched before VL preprocessing"
                );
                assert!(
                    images.is_empty(),
                    "images must be cleared after preprocessing"
                );
            }
            other => panic!("expected SendUserPrompt, got {other:?}"),
        }
        assert!(called.load(Ordering::Acquire), "preprocessor must have run");

        // The recognition notice must be emitted so the driver can render the
        // "✓ VL recognised image, returned N chars" status line.
        let mut saw_success = false;
        while let Ok(ev) = runtime_events.try_recv() {
            if let CodingRuntimeEvent::VisionPreprocessSuccess { char_count, .. } = ev {
                assert_eq!(char_count, 3);
                saw_success = true;
            }
        }
        assert!(
            saw_success,
            "runtime must emit VisionPreprocessSuccess for the toast"
        );
    }

    // The runtime must hand the preprocessor the *live* CodingAgentConfig
    // vision flag (post-reassemble / post-`--provider`), not force the
    // preprocessor to re-read a startup snapshot. Regression for the
    // vision→text `/model` switch that left raw base64 on a text-only model.
    #[tokio::test]
    async fn image_submit_passes_live_supports_vision_to_preprocessor() {
        let captured = Arc::new(std::sync::Mutex::new(None));
        let (handle, mut kernel_commands, _runtime_events, _adapter) =
            spawn_with_preprocessor_config(
                Some(Arc::new(CapturingPreprocessor {
                    captured: captured.clone(),
                })),
                |mut cfg| {
                    cfg.model = "glm-5.2-text-only".into();
                    cfg.supports_vision = false;
                    cfg
                },
            )
            .await;

        handle
            .submit(UserInput {
                id: None,
                text: "look".into(),
                images: vec![ImageContent {
                    media_type: "image/png".into(),
                    data: "AAAA".into(),
                    origin: None,
                }],
                display_text: None,
            })
            .await
            .unwrap();

        // Drain the kernel command so the preprocessor has definitely run.
        let _ = kernel_commands.recv().await;

        let got = captured
            .lock()
            .unwrap()
            .clone()
            .expect("preprocessor must have been invoked");
        assert_eq!(got.0, "glm-5.2-text-only");
        assert!(
            !got.1,
            "runtime must pass the live supports_vision=false, not a stale true"
        );
    }

    // Guard: a text-only submit skips the preprocessor entirely (no images),
    // so the original text passes through untouched.
    #[tokio::test]
    async fn text_only_submit_skips_preprocessor() {
        let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (handle, mut kernel_commands, _runtime_events, _adapter) =
            spawn_with_preprocessor(Some(Arc::new(RecordingPreprocessor {
                called: called.clone(),
            })))
            .await;

        handle
            .submit(UserInput::from("no images here"))
            .await
            .unwrap();

        match kernel_commands.recv().await {
            Some(AgentCommand::SendMessage { text, .. }) => {
                assert_eq!(text, "no images here", "text-only submit must be unchanged");
            }
            other => panic!("expected SendMessage, got {other:?}"),
        }
        assert!(
            !called.load(Ordering::Acquire),
            "preprocessor must NOT run without images"
        );
    }

    // On VL failure the runtime emits VisionPreprocessFailed (the driver
    // re-attaches its remembered images) and the kernel still gets a
    // text-only turn.
    #[tokio::test]
    async fn image_submit_failure_emits_failed_event_and_text_only_turn() {
        let (handle, mut kernel_commands, mut runtime_events, _adapter) =
            spawn_with_preprocessor(Some(Arc::new(FailingPreprocessor))).await;

        handle
            .submit(UserInput {
                id: None,
                text: "look".into(),
                images: vec![ImageContent {
                    media_type: "image/png".into(),
                    data: "AAAA".into(),
                    origin: None,
                }],
                display_text: None,
            })
            .await
            .unwrap();

        // Kernel receives text-only (images cleared for the non-vision model).
        match kernel_commands.recv().await {
            Some(AgentCommand::SendUserPrompt {
                images,
                display_text,
                ..
            }) => {
                assert!(
                    images.is_empty(),
                    "failed VL must clear images for the model"
                );
                assert_eq!(display_text.as_deref(), Some("look"));
            }
            other => panic!("expected SendUserPrompt, got {other:?}"),
        }

        let mut saw_failed = false;
        while let Ok(ev) = runtime_events.try_recv() {
            if let CodingRuntimeEvent::VisionPreprocessFailed { reason } = ev {
                assert_eq!(reason, "boom");
                saw_failed = true;
            }
        }
        assert!(saw_failed, "runtime must emit VisionPreprocessFailed");
    }

    #[tokio::test]
    async fn steer_drops_images_for_text_only_model_and_wraps_prompt() {
        let (agent, mut kernel_commands, _kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, _runtime_events) = mpsc::unbounded_channel();
        let CodingRuntimeStart {
            agent: mut config,
            prepare,
            provider_factory,
            plugin_hooks,
            ..
        } = native_start(false);
        config.supports_vision = false;
        let parts =
            prepare_with_plugin_hook_source(&config, prepare.clone(), plugin_hooks.as_ref())
                .await
                .unwrap();
        let resources = RuntimeResources {
            config,
            prepare,
            provider_factory,
            plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let _adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );

        let receipt1 = handle
            .submit(UserInput::from("initial task"))
            .await
            .unwrap();
        assert!(matches!(receipt1, SubmitReceipt::Started { .. }));
        let _ = kernel_commands.recv().await;

        let receipt2 = handle
            .submit(UserInput {
                id: None,
                text: "change to sqlite".into(),
                images: vec![ImageContent {
                    media_type: "image/png".into(),
                    data: "AAAA".into(),
                    origin: None,
                }],
                display_text: None,
            })
            .await
            .unwrap();
        assert!(matches!(receipt2, SubmitReceipt::Steered { .. }));

        match kernel_commands.recv().await {
            Some(AgentCommand::SendUserPrompt {
                text,
                images,
                display_text,
                ..
            }) => {
                assert!(
                    images.is_empty(),
                    "steer on text-only model must drop images"
                );
                assert!(text.contains("<user-query>\nchange to sqlite\n</user-query>"));
                assert!(text.contains("[jeikcode-steer]"));
                assert!(text.contains("Acknowledge and Retain by Default"));
                assert_eq!(display_text.as_deref(), Some("change to sqlite"));
            }
            other => panic!("expected SendUserPrompt for steer, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn steer_preserves_images_for_multimodal_model_and_wraps_prompt() {
        let (agent, mut kernel_commands, _kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, _runtime_events) = mpsc::unbounded_channel();
        let CodingRuntimeStart {
            agent: mut config,
            prepare,
            provider_factory,
            plugin_hooks,
            ..
        } = native_start(false);
        config.supports_vision = true;
        let parts =
            prepare_with_plugin_hook_source(&config, prepare.clone(), plugin_hooks.as_ref())
                .await
                .unwrap();
        let resources = RuntimeResources {
            config,
            prepare,
            provider_factory,
            plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let _adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );

        let receipt1 = handle
            .submit(UserInput::from("initial task"))
            .await
            .unwrap();
        assert!(matches!(receipt1, SubmitReceipt::Started { .. }));
        let _ = kernel_commands.recv().await;

        let receipt2 = handle
            .submit(UserInput {
                id: None,
                text: "look at screenshot".into(),
                images: vec![ImageContent {
                    media_type: "image/png".into(),
                    data: "AAAA".into(),
                    origin: None,
                }],
                display_text: None,
            })
            .await
            .unwrap();
        assert!(matches!(receipt2, SubmitReceipt::Steered { .. }));

        match kernel_commands.recv().await {
            Some(AgentCommand::SendUserPrompt {
                text,
                images,
                display_text,
                ..
            }) => {
                assert_eq!(
                    images.len(),
                    1,
                    "steer on multimodal model must preserve images"
                );
                assert!(text.contains("<user-query>\nlook at screenshot\n</user-query>"));
                assert!(text.contains("[jeikcode-steer]"));
                assert_eq!(display_text.as_deref(), Some("look at screenshot"));
            }
            other => panic!("expected SendUserPrompt for steer, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn recoverable_goal_continuation_send_failure_deactivates_goal_and_fails_runtime() {
        let (agent, mut kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_events) = mpsc::unbounded_channel();
        let CodingRuntimeStart {
            agent: config,
            prepare,
            provider_factory,
            plugin_hooks,
            ..
        } = native_start(false);
        let parts =
            prepare_with_plugin_hook_source(&config, prepare.clone(), plugin_hooks.as_ref())
                .await
                .unwrap();
        let resources = RuntimeResources {
            config,
            prepare,
            provider_factory,
            plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let _adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );

        handle.start_goal("tests pass").await.unwrap();
        let _ = runtime_events.recv().await;
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        let _ = kernel_commands.recv().await;
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::ProviderError,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        drop(kernel_commands);
        let expected = SessionSnapshot::new(vec![Message::user("persisted")]);
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: expected.clone(),
            })
            .unwrap();

        let mut inactive_goal = false;
        let terminal = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                        active: false,
                        last_reason,
                        ..
                    })) if last_reason.as_deref() == Some("continuation dispatch failed") => {
                        inactive_goal = true;
                    }
                    Some(CodingRuntimeEvent::TurnFinished(completion)) => break completion,
                    Some(_) => {}
                    None => panic!("runtime events closed before terminal"),
                }
            }
        })
        .await
        .expect("recoverable continuation failure lost terminal");

        assert!(inactive_goal, "goal must be explicitly deactivated");
        assert!(matches!(
            terminal,
            TurnCompletion::Completed {
                reason: StopReason::ProviderError,
                snapshot,
                ..
            } if snapshot.as_ref() == &expected
        ));
        assert_eq!(handle.status().phase, RuntimePhase::Failed);
    }

    #[tokio::test]
    async fn cancelled_first_turn_does_not_build_ai_naming_provider() {
        let (agent, mut kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_events) = mpsc::unbounded_channel();
        let CodingRuntimeStart {
            agent: mut config,
            prepare,
            plugin_hooks,
            ..
        } = native_start(false);
        config.subagent_config = Some(Arc::new(jeikcode_config::config::Config::default()));
        let parts =
            prepare_with_plugin_hook_source(&config, prepare.clone(), plugin_hooks.as_ref())
                .await
                .unwrap();
        let factory = Arc::new(CountingProviderFactory::default());
        let resources = RuntimeResources {
            config,
            prepare,
            provider_factory: factory.clone(),
            plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let _adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );

        handle.submit(UserInput::from("cancel me")).await.unwrap();
        let _ = kernel_commands.recv().await;
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Cancelled,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::user("cancel me")]),
            })
            .unwrap();

        while !matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::TurnFinished(_))
        ) {}
        assert_eq!(factory.builds.load(Ordering::SeqCst), 0);
        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn session_transitions_are_rejected_before_preflight_while_turn_is_active() {
        let (agent, mut kernel_commands, _kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_events) = mpsc::unbounded_channel();
        let CodingRuntimeStart {
            agent: config,
            prepare,
            provider_factory,
            plugin_hooks,
            ..
        } = native_start(false);
        let parts =
            prepare_with_plugin_hook_source(&config, prepare.clone(), plugin_hooks.as_ref())
                .await
                .unwrap();
        let resources = RuntimeResources {
            config,
            prepare,
            provider_factory,
            plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let _adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );

        handle
            .submit(UserInput::from("still running"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));

        let missing_session_id = format!("missing-{}", uuid::Uuid::new_v4());
        assert_eq!(
            handle.resume_session(missing_session_id).await,
            Err(RuntimeError::Busy)
        );
        assert_eq!(handle.fresh_session().await, Err(RuntimeError::Busy));
        let other_dir = tempfile::tempdir().unwrap();
        assert_eq!(
            handle
                .change_directory(other_dir.path().to_path_buf())
                .await,
            Err(RuntimeError::Busy)
        );
        assert_eq!(handle.status().phase, RuntimePhase::InTurn);
        assert!(runtime_events.try_recv().is_err());
        assert!(kernel_commands.try_recv().is_err());

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn fresh_session_rejects_a_held_goal_without_cancelling_it() {
        let (agent, mut kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_events) = mpsc::unbounded_channel();
        let CodingRuntimeStart {
            agent: config,
            prepare,
            plugin_hooks,
            ..
        } = native_start(false);
        let parts =
            prepare_with_plugin_hook_source(&config, prepare.clone(), plugin_hooks.as_ref())
                .await
                .unwrap();
        let resources = RuntimeResources {
            config,
            prepare,
            provider_factory: Arc::new(PendingProviderFactory),
            plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let _adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );

        handle.start_goal("tests pass").await.unwrap();
        let _ = runtime_events.recv().await;
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        let _ = kernel_commands.recv().await;
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::user("persisted")]),
            })
            .unwrap();
        tokio::task::yield_now().await;

        assert_eq!(handle.fresh_session().await, Err(RuntimeError::Busy));
        assert_eq!(handle.status().phase, RuntimePhase::InTurn);
        assert!(runtime_events.try_recv().is_err());
        assert!(kernel_commands.try_recv().is_err());

        handle.stop_goal().await.unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::GoalChanged(GoalProgress {
                active: false,
                ..
            }))
        ));
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::TurnFinished(
                TurnCompletion::Completed {
                    turn_id: 1,
                    reason: StopReason::Cancelled,
                    ..
                }
            ))
        ));
        assert!(kernel_commands.try_recv().is_err());
        assert_eq!(handle.status().phase, RuntimePhase::Ready);

        assert!(runtime_events.try_recv().is_err());
        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn mcp_withdrawal_and_same_session_reload_reject_an_active_turn() {
        let home = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let (agent, mut kernel_commands, _kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_events) = mpsc::unbounded_channel();
        let CodingRuntimeStart {
            agent: config,
            mut prepare,
            provider_factory,
            plugin_hooks,
            ..
        } = native_start(false);
        prepare.session = crate::SessionMode::Fresh;
        let parts =
            prepare_with_plugin_hook_source(&config, prepare.clone(), plugin_hooks.as_ref())
                .await
                .unwrap();
        let resources = RuntimeResources {
            config,
            prepare,
            provider_factory,
            plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let _adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );

        handle.submit(UserInput::from("active")).await.unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));
        assert_eq!(handle.withdraw_mcp_tools().await, Err(RuntimeError::Busy));
        assert_eq!(handle.reload_capabilities().await, Err(RuntimeError::Busy));
        assert_eq!(handle.status().phase, RuntimePhase::InTurn);
        assert!(runtime_events.try_recv().is_err());

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn native_approval_is_correlated_and_shutdown_fails_it_closed() {
        let (agent, mut kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_events) = mpsc::unbounded_channel();
        let _adapter =
            spawn_runtime_owner_with_protocol(agent, controls, runtime_tx, true, true, None, None);

        handle
            .submit(UserInput::from("needs approval"))
            .await
            .unwrap();
        let _ = kernel_commands.recv().await;
        kernel_events
            .send(AgentEvent::Request {
                id: 42,
                kind: "tool_approval".into(),
                payload: serde_json::json!({"tool": "bash"}),
            })
            .unwrap();

        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::Request(RuntimeRequest { id: 42, .. }))
        ));
        assert_eq!(handle.status().phase, RuntimePhase::WaitingApproval);
        assert_eq!(
            handle.respond(41, serde_json::Value::Null).await,
            Err(RuntimeError::StaleRequest { id: 41 })
        );

        handle.shutdown().await.unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Respond {
                id: 42,
                value: serde_json::Value::Null,
            })
        ));
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Cancel)
        ));
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Shutdown)
        ));
    }

    #[tokio::test]
    async fn native_auto_mode_answers_only_approval_requests_without_prompting_driver() {
        let (agent, mut kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_events) = mpsc::unbounded_channel();
        let start = native_start(false);
        let parts = prepare_with_plugin_hook_source(
            &start.agent,
            start.prepare.clone(),
            start.plugin_hooks.as_ref(),
        )
        .await
        .unwrap();
        let resources = RuntimeResources {
            config: start.agent,
            prepare: start.prepare,
            provider_factory: start.provider_factory,
            plugin_hooks: start.plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let _adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );

        handle.set_mode(RuntimeMode::Auto).await.unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::ModeChanged {
                mode: RuntimeMode::Auto
            })
        ));
        handle.submit(UserInput::from("auto turn")).await.unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));

        kernel_events
            .send(AgentEvent::Request {
                id: 42,
                kind: APPROVAL_KIND.into(),
                payload: serde_json::json!({"tool": "task"}),
            })
            .unwrap();
        let expected = serde_json::to_value(ApprovalResponse::allow()).unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Respond { id: 42, value }) if value == expected
        ));
        assert_eq!(handle.status().phase, RuntimePhase::InTurn);
        assert!(runtime_events.try_recv().is_err());

        kernel_events
            .send(AgentEvent::Request {
                id: 43,
                kind: "request_user_input".into(),
                payload: serde_json::json!({"question": "choose"}),
            })
            .unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::Request(RuntimeRequest {
                id: 43,
                ref kind,
                ..
            })) if kind == "request_user_input"
        ));
        assert_eq!(handle.status().phase, RuntimePhase::WaitingApproval);

        let generation = handle.status().generation;
        let stale_generation = generation.saturating_add(1);
        assert!(matches!(
            handle
                .respond_for_generation(
                    RuntimeGeneration(stale_generation),
                    43,
                    serde_json::Value::Null,
                )
                .await,
            Err(RuntimeError::Unavailable)
        ));
        assert_eq!(handle.status().phase, RuntimePhase::WaitingApproval);
        handle
            .respond_for_generation(RuntimeGeneration(generation), 43, serde_json::Value::Null)
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Respond { id: 43, .. })
        ));
        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn switching_to_auto_allows_a_parked_approval_immediately() {
        let (agent, mut kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, mut runtime_events) = mpsc::unbounded_channel();
        let start = native_start(false);
        let parts = prepare_with_plugin_hook_source(
            &start.agent,
            start.prepare.clone(),
            start.plugin_hooks.as_ref(),
        )
        .await
        .unwrap();
        let resources = RuntimeResources {
            config: start.agent,
            prepare: start.prepare,
            provider_factory: start.provider_factory,
            plugin_hooks: start.plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let _adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );

        handle.submit(UserInput::from("build turn")).await.unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));
        kernel_events
            .send(AgentEvent::Request {
                id: 7,
                kind: APPROVAL_KIND.into(),
                payload: serde_json::json!({"tool": "bash"}),
            })
            .unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::Request(RuntimeRequest { id: 7, .. }))
        ));
        assert_eq!(handle.status().phase, RuntimePhase::WaitingApproval);

        handle.set_mode(RuntimeMode::Auto).await.unwrap();
        assert!(matches!(
            runtime_events.recv().await,
            Some(CodingRuntimeEvent::ModeChanged {
                mode: RuntimeMode::Auto
            })
        ));
        let expected = serde_json::to_value(ApprovalResponse::allow()).unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Respond { id: 7, value }) if value == expected
        ));
        assert_eq!(handle.status().phase, RuntimePhase::InTurn);
        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn provider_reassemble_commits_one_generation_and_tags_events_at_emit_time() {
        let mut runtime = CodingRuntime::start(native_start(false)).await.unwrap();
        let mut next = CodingAgentConfig::new(
            "next-key",
            "https://next.example.test/v1",
            "next-model",
            ".",
        );
        next.provider_name = "next-provider".into();
        next.provider_type = "openai".into();

        assert_eq!(
            runtime.handle.reassemble_provider(next).await.unwrap(),
            RuntimeGeneration(1)
        );
        assert_eq!(runtime.handle.status().generation, 1);
        assert_eq!(
            runtime.handle.context_stats().await.unwrap().model,
            "next-model"
        );

        let first = runtime.events.recv().await.unwrap();
        let second = runtime.events.recv().await.unwrap();
        let third = runtime.events.recv().await.unwrap();
        assert_eq!(first.generation, 0);
        assert!(matches!(
            first.event,
            CodingRuntimeEvent::Reconfiguring {
                operation: ReconfigureKind::Provider
            }
        ));
        assert_eq!(second.generation, 1);
        assert!(matches!(
            second.event,
            CodingRuntimeEvent::ProviderChanged { ref provider, ref model }
                if provider == "next-provider" && model == "next-model"
        ));
        assert_eq!(third.generation, 1);
        assert!(matches!(
            third.event,
            CodingRuntimeEvent::Reconfigured {
                operation: ReconfigureKind::Provider
            }
        ));
        assert!(first.sequence < second.sequence && second.sequence < third.sequence);
        runtime.handle.shutdown().await.unwrap();
    }

    async fn hanging_provider_reassemble_runtime(
        emit_verified_terminal: bool,
    ) -> (
        CodingRuntimeHandle,
        mpsc::UnboundedReceiver<CodingRuntimeEvent>,
        KernelRuntimeAdapter,
    ) {
        let (commands, mut command_rx) = mpsc::unbounded_channel();
        let (event_tx, events) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            while let Some(command) = command_rx.recv().await {
                if matches!(command, AgentCommand::Shutdown) {
                    if emit_verified_terminal {
                        let _ = event_tx.send(AgentEvent::TurnComplete {
                            reason: StopReason::Cancelled,
                        });
                        let _ = event_tx.send(AgentEvent::Snapshot {
                            snapshot: SessionSnapshot::new(vec![Message::user(
                                "verified interrupted turn",
                            )]),
                        });
                    }
                    std::future::pending::<()>().await;
                }
            }
        });
        let agent = AgentHandle {
            commands,
            events,
            task,
        };
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, runtime_events) = mpsc::unbounded_channel();
        let start = native_start(false);
        let parts = prepare_with_plugin_hook_source(
            &start.agent,
            start.prepare.clone(),
            start.plugin_hooks.as_ref(),
        )
        .await
        .unwrap();
        let resources = RuntimeResources {
            config: start.agent,
            prepare: start.prepare,
            provider_factory: start.provider_factory,
            plugin_hooks: start.plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );
        (handle, runtime_events, adapter)
    }

    #[tokio::test]
    async fn provider_reassemble_fails_closed_when_the_active_agent_cannot_stop() {
        let (handle, mut runtime_events, _adapter) =
            hanging_provider_reassemble_runtime(false).await;

        handle
            .submit(UserInput::from("unfinished turn"))
            .await
            .unwrap();
        let next = CodingAgentConfig::new(
            "next-key",
            "https://next.example.test/v1",
            "next-model",
            ".",
        );
        assert!(matches!(
            handle.reassemble_provider(next).await,
            Err(RuntimeError::ReconfigureFailed(message))
                if message.contains("latest conversation snapshot could not be verified")
        ));
        assert_eq!(handle.status().phase, RuntimePhase::Failed);

        let mut saw_unavailable_terminal = false;
        while let Ok(event) = runtime_events.try_recv() {
            match event {
                CodingRuntimeEvent::TurnFinished(TurnCompletion::SnapshotUnavailable {
                    ..
                }) => {
                    saw_unavailable_terminal = true;
                }
                CodingRuntimeEvent::ProviderChanged { .. }
                | CodingRuntimeEvent::Reconfigured { .. } => {
                    panic!("a forced stop must not publish provider reconfigure success")
                }
                _ => {}
            }
        }
        assert!(saw_unavailable_terminal);
        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn provider_reassemble_accepts_a_verified_terminal_before_forced_cleanup() {
        let (handle, mut runtime_events, _adapter) =
            hanging_provider_reassemble_runtime(true).await;
        handle
            .submit(UserInput::from("unfinished turn"))
            .await
            .unwrap();
        let next = CodingAgentConfig::new(
            "next-key",
            "https://next.example.test/v1",
            "next-model",
            ".",
        );

        assert_eq!(
            handle.reassemble_provider(next).await.unwrap(),
            RuntimeGeneration(1)
        );
        assert_eq!(handle.status().phase, RuntimePhase::Ready);
        let mut changed = false;
        while let Ok(event) = runtime_events.try_recv() {
            if matches!(event, CodingRuntimeEvent::ProviderChanged { .. }) {
                changed = true;
            }
            assert!(!matches!(
                event,
                CodingRuntimeEvent::TurnFinished(TurnCompletion::SnapshotUnavailable { .. })
            ));
        }
        assert!(changed);
        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn provider_reassemble_updates_cost_attribution_and_failed_reload_keeps_current_model() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());

        let factory = Arc::new(UsageProviderFactory::default());
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.agent.provider_name = "provider-a".into();
        start.agent.model = "model-a".into();
        start.prepare.session = crate::SessionMode::Fresh;
        start.provider_factory = factory.clone();
        let mut runtime = CodingRuntime::start(start).await.unwrap();

        runtime
            .handle
            .submit(UserInput::from("model a turn"))
            .await
            .unwrap();
        wait_for_turn_finished(&mut runtime).await;
        let model_a_context = runtime.handle.context_stats().await.unwrap();
        assert!(model_a_context.used_tokens > 0);

        let mut model_b =
            CodingAgentConfig::new("key", "https://example.test/v1", "model-b", project.path());
        model_b.provider_name = "provider-b".into();
        runtime
            .handle
            .reassemble_provider(model_b.clone())
            .await
            .unwrap();
        let reassembled_context = runtime.handle.context_stats().await.unwrap();
        assert_eq!(reassembled_context.model, "model-b");
        assert_eq!(reassembled_context.used_tokens, model_a_context.used_tokens);
        runtime
            .handle
            .submit(UserInput::from("model b turn"))
            .await
            .unwrap();
        wait_for_turn_finished(&mut runtime).await;

        *factory.fail_model.lock().unwrap() = Some("model-fail".into());
        let mut failed = model_b;
        failed.provider_name = "provider-fail".into();
        failed.model = "model-fail".into();
        assert!(matches!(
            runtime.handle.reassemble_provider(failed).await,
            Err(RuntimeError::ReconfigureFailed(message))
                if message.contains("expected usage-provider reload failure")
        ));
        runtime
            .handle
            .submit(UserInput::from("model b after failed reload"))
            .await
            .unwrap();
        wait_for_turn_finished(&mut runtime).await;

        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        let sessions = manager.list();
        assert_eq!(sessions.len(), 1);
        let report = jeikcode_capabilities::session::aggregate_session_cost(
            &manager.read_meta(&sessions[0].id).unwrap(),
        );
        assert_eq!(report.models.len(), 2);
        assert_eq!(report.models[0].provider_id, "provider-a");
        assert_eq!(report.models[0].model_id, "model-a");
        assert_eq!(report.models[0].tokens.total(), 110);
        assert_eq!(report.models[1].provider_id, "provider-b");
        assert_eq!(report.models[1].model_id, "model-b");
        assert_eq!(report.models[1].tokens.total(), 220);

        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn missing_resume_rolls_back_without_silent_fresh_session() {
        let mut runtime = CodingRuntime::start(native_start(false)).await.unwrap();

        let missing_session_id = format!("missing-{}", uuid::Uuid::new_v4());
        let result = runtime.handle.resume_session(missing_session_id).await;

        assert!(matches!(result, Err(RuntimeError::ReconfigureFailed(_))));
        assert_eq!(
            runtime.handle.status(),
            RuntimeStatus {
                generation: 0,
                phase: RuntimePhase::Ready,
            }
        );
        assert!(matches!(
            runtime.events.recv().await.unwrap().event,
            CodingRuntimeEvent::Reconfiguring {
                operation: ReconfigureKind::ResumeSession
            }
        ));
        assert!(runtime.events.try_recv().is_err());
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn fresh_session_is_runtime_owned_and_returns_new_identity() {
        let runtime = CodingRuntime::start(native_start(false)).await.unwrap();

        let changed = runtime.handle.fresh_session().await.unwrap();

        assert_eq!(changed.generation, RuntimeGeneration(1));
        assert!(changed.session_id.as_ref().is_some_and(|id| !id.is_empty()));
        assert_eq!(runtime.handle.status().generation, 1);
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn change_directory_to_current_path_is_a_runtime_noop() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        let mut runtime = CodingRuntime::start(start).await.unwrap();
        let before = runtime.handle.status();

        let unchanged = runtime
            .handle
            .change_directory(project.path().join("."))
            .await
            .unwrap();

        assert_eq!(unchanged.generation, RuntimeGeneration(before.generation));
        assert_eq!(unchanged.working_dir, project.path());
        assert_eq!(runtime.handle.status(), before);
        assert!(
            runtime.events.try_recv().is_err(),
            "a no-op directory change must not emit reconfiguration events"
        );
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn failed_fresh_candidate_keeps_previous_runtime_ready() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let factory = Arc::new(FailAfterFirstBuildFactory {
            builds: std::sync::atomic::AtomicUsize::new(0),
        });
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.provider_factory = factory.clone();
        let runtime = CodingRuntime::start(start).await.unwrap();
        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        assert!(manager.list().is_empty());

        assert!(matches!(
            runtime.handle.fresh_session().await,
            Err(RuntimeError::ReconfigureFailed(message))
                if message.contains("candidate provider failed")
        ));
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Ready);
        assert_eq!(factory.builds.load(Ordering::Acquire), 2);
        assert!(
            manager.list().is_empty(),
            "a failed candidate must not leave a visible catalog session"
        );

        runtime
            .handle
            .submit(UserInput::from("old runtime still works"))
            .await
            .unwrap();
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[serial_test::serial(jeikcode_home)]
    async fn fresh_candidate_is_not_catalog_visible_while_provider_builds() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let entered = Arc::new(std::sync::Barrier::new(2));
        let release = Arc::new(std::sync::Barrier::new(2));
        let factory = Arc::new(BlockAndFailSecondBuildFactory {
            builds: std::sync::atomic::AtomicUsize::new(0),
            entered: entered.clone(),
            release: release.clone(),
        });
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.provider_factory = factory;
        let runtime = CodingRuntime::start(start).await.unwrap();
        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        let handle = runtime.handle.clone();
        let transition = tokio::spawn(async move { handle.fresh_session().await });

        entered.wait();
        assert!(
            manager.list().is_empty(),
            "a candidate is not committed while its provider graph is still fallible"
        );
        release.wait();
        assert!(matches!(
            transition.await.unwrap(),
            Err(RuntimeError::ReconfigureFailed(message))
                if message.contains("blocked candidate failed")
        ));
        assert!(manager.list().is_empty());

        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn runtime_holds_one_session_lease_reuses_it_and_releases_on_shutdown() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let session_id = "leased-runtime";
        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        persist_native_session(
            &manager,
            session_id,
            project.path(),
            &SessionSnapshot::new(vec![Message::user("persisted")]),
        );
        let start = || {
            let mut start = native_start(false);
            start.agent.working_dir = project.path().to_path_buf();
            start.prepare.session = crate::SessionMode::Resume(session_id.into());
            start
        };

        let first = CodingRuntime::start(start()).await.unwrap();
        let second_error = match CodingRuntime::start(start()).await {
            Ok(_) => panic!("a second runtime must not own the same session"),
            Err(error) => error,
        };
        assert!(matches!(
            second_error,
            RuntimeStartError::SessionInUse { ref id } if id == session_id
        ));

        first.handle.reload_capabilities().await.unwrap();
        first.handle.shutdown().await.unwrap();

        let second = CodingRuntime::start(start()).await.unwrap();
        second.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn importer_lease_is_transferred_without_an_unlocked_resume_window() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let id = "imported-runtime";
        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        persist_native_session(
            &manager,
            id,
            project.path(),
            &SessionSnapshot::new(vec![Message::user("persisted")]),
        );
        let lease = manager.acquire_lease(id).unwrap();
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Resume(id.into());

        let runtime =
            CodingRuntime::start_with_session_lease(start, ProviderBootstrap::Required, lease)
                .await
                .unwrap();

        assert!(matches!(
            manager.acquire_lease(id),
            Err(SessionStoreError::SessionInUse { .. })
        ));
        runtime.handle.shutdown().await.unwrap();
        manager.acquire_lease(id).unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn prepared_resume_rejects_a_lease_for_another_session() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        manager
            .save_snapshot(
                "target-session",
                &SessionSnapshot::new(vec![Message::user("target history")]),
            )
            .unwrap();
        let wrong_lease = manager.acquire_lease("other-session").unwrap();

        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Fresh;
        let runtime = CodingRuntime::start(start).await.unwrap();
        let old_id = runtime.session.as_ref().unwrap().id.clone();

        let result = runtime
            .handle
            .resume_session_with_lease("target-session", project.path().to_path_buf(), wrong_lease)
            .await;

        assert!(matches!(result, Err(RuntimeError::ReconfigureFailed(_))));
        assert_eq!(runtime.handle.status().generation, 0);
        assert!(matches!(
            manager.acquire_lease(&old_id),
            Err(SessionStoreError::SessionInUse { .. })
        ));
        assert!(manager.acquire_lease("target-session").is_ok());
        assert!(manager.acquire_lease("other-session").is_ok());

        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn session_switch_conflict_keeps_old_owner_then_transfers_both_leases() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        for id in ["session-a", "session-b"] {
            persist_native_session(
                &manager,
                id,
                project.path(),
                &SessionSnapshot::new(vec![Message::user(format!("snapshot {id}"))]),
            );
        }
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Resume("session-a".into());
        let runtime = CodingRuntime::start(start).await.unwrap();
        let session_b_owner = manager.acquire_lease("session-b").unwrap();

        assert_eq!(
            runtime.handle.resume_session("session-b").await,
            Err(RuntimeError::SessionInUse {
                id: "session-b".into()
            })
        );
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Ready);
        assert!(matches!(
            manager.acquire_lease("session-a"),
            Err(SessionStoreError::SessionInUse { .. })
        ));

        drop(session_b_owner);
        runtime.handle.resume_session("session-b").await.unwrap();
        manager.acquire_lease("session-a").unwrap();
        assert!(matches!(
            manager.acquire_lease("session-b"),
            Err(SessionStoreError::SessionInUse { .. })
        ));

        runtime.handle.shutdown().await.unwrap();
        manager.acquire_lease("session-b").unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn incomplete_resume_fails_before_runtime_can_accept_a_turn() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let session_id = "incomplete-runtime";
        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        let snapshot = SessionSnapshot::new(vec![Message::user("persisted")]);
        manager.save_snapshot(session_id, &snapshot).unwrap();
        let mut meta = SessionMeta::new(session_id, project.path().to_string_lossy(), 1);
        meta.owner = StorageOwner::Native;
        manager.write_meta(&meta).unwrap();

        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Resume(session_id.into());
        let error = match CodingRuntime::start(start).await {
            Ok(runtime) => {
                runtime.handle.shutdown().await.unwrap();
                panic!("an incomplete aggregate must not produce a runtime handle");
            }
            Err(error) => error,
        };
        let RuntimeStartError::Prepare(error) = error else {
            panic!("expected prepare failure, got {error}");
        };
        assert!(matches!(
            error
                .get_ref()
                .and_then(|source| source.downcast_ref::<SessionStoreError>()),
            Some(SessionStoreError::NotFound { path })
                if path == &manager.presentation_path(session_id).unwrap()
        ));
        manager.acquire_lease(session_id).unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn startup_failure_releases_the_prepared_session_lease() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let session_id = "failed-runtime";
        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        persist_native_session(
            &manager,
            session_id,
            project.path(),
            &SessionSnapshot::new(vec![Message::user("persisted")]),
        );
        let mut start = native_start(true);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Resume(session_id.into());

        assert!(matches!(
            CodingRuntime::start(start).await,
            Err(RuntimeStartError::Provider(_))
        ));
        manager.acquire_lease(session_id).unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn dropping_runtime_releases_its_session_lease() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let session_id = "dropped-runtime";
        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        persist_native_session(
            &manager,
            session_id,
            project.path(),
            &SessionSnapshot::new(vec![Message::user("persisted")]),
        );
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Resume(session_id.into());
        let runtime = CodingRuntime::start(start).await.unwrap();

        drop(runtime);

        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match manager.acquire_lease(session_id) {
                    Ok(_) => break,
                    Err(SessionStoreError::SessionInUse { .. }) => tokio::task::yield_now().await,
                    Err(error) => panic!("unexpected lease error: {error}"),
                }
            }
        })
        .await
        .expect("runtime drop did not release the session lease");
    }

    /// Active contract test for the intentional gate: the catalog must expose a
    /// machine-readable reason instead of silently pretending code rewind works.
    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn code_rewind_reports_the_disabled_reason() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Fresh;
        let runtime = CodingRuntime::start(start).await.unwrap();
        let catalog = runtime.handle.rewind_points().await.unwrap();
        assert!(
            catalog.code_unavailable.is_some(),
            "code rewind must advertise why it is unavailable"
        );
        runtime.handle.shutdown().await.unwrap();
    }

    async fn mutating_rewind_runtime(
        fail_second_build: bool,
    ) -> (
        tempfile::TempDir,
        tempfile::TempDir,
        std::path::PathBuf,
        CodingRuntime,
        RewindPoint,
    ) {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let status = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(project.path())
            .status()
            .unwrap();
        assert!(status.success());

        let generated = project.path().join("generated.txt");
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Fresh;
        start.provider_factory = Arc::new(MutatingProviderFactory {
            path: generated.clone(),
            fail_second_build,
            builds: std::sync::atomic::AtomicUsize::new(0),
        });
        let mut runtime = CodingRuntime::start(start).await.unwrap();
        runtime
            .handle
            .submit(UserInput::from("write generated.txt"))
            .await
            .unwrap();
        wait_for_turn_finished(&mut runtime).await;
        assert_eq!(
            std::fs::read_to_string(&generated).unwrap(),
            "generated by the agent\n"
        );
        let point = runtime
            .handle
            .rewind_points()
            .await
            .unwrap()
            .points
            .into_iter()
            .next()
            .unwrap();
        assert!(point.files.iter().any(|file| file.path == "generated.txt"));
        (home, project, generated, runtime, point)
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    #[ignore = "code rewind is gated off until the checkpoint store has bounded GC/quota; conversation rewind stays active"]
    async fn code_only_rewind_restores_workspace_but_keeps_conversation() {
        let (_home, _project, generated, runtime, point) = mutating_rewind_runtime(false).await;

        let result = runtime
            .handle
            .rewind(point.turn_id, RewindScope::Code)
            .await
            .unwrap();

        assert!(!generated.exists());
        assert_eq!(result.restored_prompt, None);
        assert_eq!(result.restored_files, vec!["generated.txt"]);
        assert!(result
            .snapshot
            .messages
            .iter()
            .any(|message| message.text == "write generated.txt"));
        assert!(runtime
            .handle
            .rewind_points()
            .await
            .unwrap()
            .points
            .is_empty());
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Ready);
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    #[ignore = "code rewind is gated off until the checkpoint store has bounded GC/quota; conversation rewind stays active"]
    async fn combined_rewind_restores_workspace_and_conversation() {
        let (_home, _project, generated, runtime, point) = mutating_rewind_runtime(false).await;

        let result = runtime
            .handle
            .rewind(point.turn_id, RewindScope::ConversationAndCode)
            .await
            .unwrap();

        assert!(!generated.exists());
        assert_eq!(
            result.restored_prompt.as_deref(),
            Some("write generated.txt")
        );
        assert_eq!(result.restored_files, vec!["generated.txt"]);
        assert!(result
            .snapshot
            .messages
            .iter()
            .all(|message| message.text != "write generated.txt"));
        assert!(runtime
            .handle
            .rewind_points()
            .await
            .unwrap()
            .points
            .is_empty());
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Ready);
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    #[ignore = "code rewind is gated off until the checkpoint store has bounded GC/quota; conversation rewind stays active"]
    async fn code_rewind_preserves_workspace_changes_made_after_the_turn() {
        let (_home, _project, generated, runtime, point) = mutating_rewind_runtime(false).await;
        std::fs::write(&generated, "user changed this after the turn\n").unwrap();

        let error = runtime
            .handle
            .rewind(point.turn_id, RewindScope::Code)
            .await
            .unwrap_err();

        assert!(matches!(error, RuntimeError::CodeRewindUnavailable(_)));
        assert_eq!(
            std::fs::read_to_string(&generated).unwrap(),
            "user changed this after the turn\n"
        );
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Ready);
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    #[ignore = "code rewind is gated off until the checkpoint store has bounded GC/quota; conversation rewind stays active"]
    async fn combined_rewind_compensates_workspace_when_agent_rebuild_fails() {
        let (_home, _project, generated, runtime, point) = mutating_rewind_runtime(true).await;

        let error = runtime
            .handle
            .rewind(point.turn_id, RewindScope::ConversationAndCode)
            .await
            .unwrap_err();

        assert!(matches!(error, RuntimeError::ReconfigureFailed(_)));
        assert_eq!(
            std::fs::read_to_string(&generated).unwrap(),
            "generated by the agent\n"
        );
        let snapshot = runtime.handle.snapshot().await.unwrap();
        assert!(snapshot
            .messages
            .iter()
            .any(|message| message.text == "write generated.txt"));
        assert_eq!(
            runtime.handle.rewind_points().await.unwrap().points,
            vec![point]
        );
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Ready);
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    #[ignore = "code rewind is gated off until the checkpoint store has bounded GC/quota; conversation rewind stays active"]
    async fn cancelled_rewind_transaction_compensates_and_releases_runtime() {
        let (_home, _project, generated, runtime, point) = mutating_rewind_runtime(false).await;
        let catalog = runtime.handle.rewind_points().await.unwrap();
        let (done, result) = oneshot::channel();
        runtime
            .handle
            .tx
            .send(CodingRuntimeControl::BeginRewind {
                generation: catalog.generation.0,
                expected_revision: catalog.revision,
                point: point.clone(),
                restore_code: true,
                target_snapshot: None,
                recovery_tx: runtime.handle.tx.clone(),
                done,
            })
            .unwrap();
        let transaction = result.await.unwrap().unwrap();
        assert!(!generated.exists());

        drop(transaction);

        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if runtime.handle.status().phase == RuntimePhase::Ready
                    && generated.exists()
                    && runtime
                        .handle
                        .rewind_points()
                        .await
                        .is_ok_and(|catalog| catalog.points == vec![point.clone()])
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("cancelled rewind did not compensate");
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    #[ignore = "code rewind is gated off until the checkpoint store has bounded GC/quota; conversation rewind stays active"]
    async fn cancelled_begin_receiver_is_recovered_by_runtime_owner() {
        let (_home, _project, generated, runtime, point) = mutating_rewind_runtime(false).await;
        let catalog = runtime.handle.rewind_points().await.unwrap();
        let (done, result) = oneshot::channel();
        drop(result);
        runtime
            .handle
            .tx
            .send(CodingRuntimeControl::BeginRewind {
                generation: catalog.generation.0,
                expected_revision: catalog.revision,
                point: point.clone(),
                restore_code: true,
                target_snapshot: None,
                recovery_tx: runtime.handle.tx.clone(),
                done,
            })
            .unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if runtime.handle.status().phase == RuntimePhase::Ready
                    && generated.exists()
                    && runtime
                        .handle
                        .rewind_points()
                        .await
                        .is_ok_and(|catalog| catalog.points == vec![point.clone()])
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("owner did not recover an undelivered BeginRewind receipt");
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    #[ignore = "code rewind is gated off until the checkpoint store has bounded GC/quota; conversation rewind stays active"]
    async fn abandoned_rewind_recovers_after_undo_advances_generation() {
        let (_home, _project, _generated, runtime, point) = mutating_rewind_runtime(false).await;
        let catalog = runtime.handle.rewind_points().await.unwrap();
        let original = runtime.handle.snapshot_with_revision().await.unwrap();
        let undo =
            undo_snapshot_to_prompt(&original.undo_snapshot, Some(point.prompt_number)).unwrap();
        let target_snapshot = undo.snapshot.clone();
        let (done, result) = oneshot::channel();
        runtime
            .handle
            .tx
            .send(CodingRuntimeControl::BeginRewind {
                generation: catalog.generation.0,
                expected_revision: catalog.revision,
                point,
                restore_code: true,
                target_snapshot: Some(target_snapshot.clone()),
                recovery_tx: runtime.handle.tx.clone(),
                done,
            })
            .unwrap();
        let transaction = result.await.unwrap().unwrap();

        let applied = runtime
            .handle
            .apply_undo(
                catalog.generation.0,
                catalog.revision,
                original.undo_snapshot,
                undo,
            )
            .await
            .unwrap();
        assert_ne!(applied.generation, catalog.generation);

        let receipt = transaction.commit();
        runtime
            .handle
            .finish_rewind(catalog.generation.0, receipt, RewindFinalization::Recover)
            .await
            .unwrap();
        assert_eq!(
            runtime.handle.snapshot().await.unwrap().as_ref(),
            &target_snapshot
        );
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Ready);
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    #[ignore = "code rewind is gated off until the checkpoint store has bounded GC/quota; conversation rewind stays active"]
    async fn rewind_from_stale_catalog_is_not_reinterpreted_against_live_state() {
        let (_home, _project, _generated, runtime, point) = mutating_rewind_runtime(false).await;
        let mut stale = runtime.handle.rewind_points().await.unwrap();
        stale.generation = RuntimeGeneration(stale.generation.0.saturating_add(100));

        let error = runtime
            .handle
            .rewind_from_catalog(stale, point.turn_id, RewindScope::Conversation)
            .await
            .unwrap_err();

        assert!(matches!(error, RuntimeError::Busy));
        assert_eq!(
            runtime.handle.rewind_points().await.unwrap().points,
            vec![point]
        );
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn failed_sessionless_restore_rolls_back_to_the_original_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let factory = Arc::new(FailSecondBuildFactory {
            builds: std::sync::atomic::AtomicUsize::new(0),
        });
        let mut start = native_start(false);
        start.agent.working_dir = temp.path().to_path_buf();
        start.provider_factory = factory;
        let mut runtime = CodingRuntime::start(start).await.unwrap();
        runtime
            .handle
            .submit(UserInput::from("original prompt"))
            .await
            .unwrap();
        let original = loop {
            if let CodingRuntimeEvent::TurnFinished(TurnCompletion::Completed {
                snapshot, ..
            }) = runtime.events.recv().await.unwrap().event
            {
                break snapshot;
            }
        };
        let mut candidate = original.as_ref().clone();
        candidate.messages.push(Message::user("replacement prompt"));

        assert!(matches!(
            runtime.handle.restore_snapshot(candidate).await,
            Err(RuntimeError::ReconfigureFailed(message))
                if message.contains("candidate provider failed")
        ));
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Ready);
        let restored = runtime.handle.snapshot().await.unwrap();
        let original_conv: Vec<_> = original
            .messages
            .iter()
            .filter(|m| m.role != jeikcode_kernel::message::Role::System)
            .cloned()
            .collect();
        let restored_conv: Vec<_> = restored
            .messages
            .iter()
            .filter(|m| m.role != jeikcode_kernel::message::Role::System)
            .cloned()
            .collect();
        assert_eq!(restored_conv, original_conv);
        assert!(restored
            .messages
            .iter()
            .all(|message| message.text != "replacement prompt"));
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn native_undo_snapshot_cas_preserves_a_newer_canonical_snapshot() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let id = "undo-snapshot-cas";
        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        let initial = SessionSnapshot::new(vec![
            Message::user("first prompt"),
            Message::assistant("first answer", Vec::new()),
        ]);
        persist_native_session(&manager, id, project.path(), &initial);
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Resume(id.into());
        let runtime = CodingRuntime::start(start).await.unwrap();
        let original = runtime.handle.snapshot_with_revision().await.unwrap();
        let undo = undo_snapshot_to_prompt(&original.undo_snapshot, None).unwrap();
        let newer = SessionSnapshot::new(vec![
            Message::user("first prompt"),
            Message::assistant("first answer", Vec::new()),
            Message::user("concurrent prompt"),
        ]);
        manager.save_snapshot(id, &newer).unwrap();
        let (done, result) = oneshot::channel();
        runtime
            .handle
            .tx
            .send(CodingRuntimeControl::ApplyUndo {
                generation: runtime.handle.status().generation,
                expected_revision: original.revision,
                original: original.undo_snapshot,
                truncated: undo.snapshot,
                restored_prompt: undo.restored_prompt,
                target_n: undo.target_n,
                prompts_before: undo.prompts_before,
                done,
            })
            .unwrap();

        assert!(matches!(result.await.unwrap(), Err(RuntimeError::Busy)));
        assert_eq!(manager.load_snapshot(id).unwrap(), newer);
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn native_undo_persistence_error_fail_closes_an_unhealthy_aggregate() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let id = "undo-unhealthy-native";
        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        let snapshot = SessionSnapshot::new(vec![
            Message::user("first prompt"),
            Message::assistant("answer", Vec::new()),
        ]);
        persist_native_session(&manager, id, project.path(), &snapshot);
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Resume(id.into());
        let runtime = CodingRuntime::start(start).await.unwrap();
        let presentation_path = manager.presentation_path(id).unwrap();
        std::fs::remove_file(&presentation_path).unwrap();

        let error = runtime.handle.undo_to_prompt(None).await.unwrap_err();

        let RuntimeError::ReconfigureFailed(message) = &error else {
            panic!("expected presentation persistence error, got {error:?}");
        };
        assert!(
            message.contains(presentation_path.to_string_lossy().as_ref()),
            "expected missing presentation path in error, got {error:?}"
        );
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Failed);
        assert_eq!(
            runtime.handle.submit(UserInput::from("must fail")).await,
            Err(RuntimeError::Unavailable)
        );
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn native_undo_rollback_persistence_failure_is_sticky() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let id = "undo-rollback-persistence-failure";
        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        let snapshot = SessionSnapshot::new(vec![
            Message::user("first prompt"),
            Message::assistant("answer", Vec::new()),
        ]);
        persist_native_session(&manager, id, project.path(), &snapshot);
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Resume(id.into());
        start.provider_factory = Arc::new(DeletePresentationAndFailSecondBuildFactory {
            builds: std::sync::atomic::AtomicUsize::new(0),
            presentation_path: manager.presentation_path(id).unwrap(),
        });
        let runtime = CodingRuntime::start(start).await.unwrap();

        // Resume may normalize the live snapshot (for example, refreshing the
        // current persona) before a turn persists it. Align the canonical CAS
        // preimage so this test reaches the intended rollback-failure branch.
        let live_snapshot = runtime.handle.snapshot().await.unwrap();
        manager.save_snapshot(id, &live_snapshot).unwrap();
        assert_eq!(
            live_snapshot.as_ref(),
            &manager.load_snapshot(id).unwrap(),
            "live and canonical snapshots must agree before undo"
        );

        let undo = runtime.handle.undo_to_prompt(None).await;
        assert!(
            matches!(
                &undo,
                Err(RuntimeError::ReconfigureFailed(message))
                    if message.contains("snapshot restore failed")
            ),
            "unexpected undo result: {undo:?}"
        );
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Failed);
        assert_eq!(
            runtime.handle.submit(UserInput::from("must fail")).await,
            Err(RuntimeError::Unavailable)
        );
        assert_eq!(
            runtime.handle.reload_capabilities().await,
            Err(RuntimeError::Unavailable)
        );
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn restore_snapshot_rollback_persistence_failure_is_sticky() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let id = "restore-rollback-persistence-failure";
        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        let initial = SessionSnapshot::new(vec![Message::user("initial")]);
        persist_native_session(&manager, id, project.path(), &initial);
        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.prepare.session = crate::SessionMode::Resume(id.into());
        start.provider_factory = Arc::new(DeletePresentationAndFailSecondBuildFactory {
            builds: std::sync::atomic::AtomicUsize::new(0),
            presentation_path: manager.presentation_path(id).unwrap(),
        });
        let mut runtime = CodingRuntime::start(start).await.unwrap();
        let live_snapshot = runtime.handle.snapshot().await.unwrap();
        manager.save_snapshot(id, &live_snapshot).unwrap();
        let mut replacement = live_snapshot.as_ref().clone();
        replacement.messages.push(Message::user("replacement"));

        let restore = runtime.handle.restore_snapshot(replacement).await;
        assert!(
            matches!(
                &restore,
                Err(RuntimeError::ReconfigureFailed(message))
                    if message.contains("snapshot restore failed")
            ),
            "unexpected restore result: {restore:?}"
        );
        assert_eq!(runtime.handle.status().phase, RuntimePhase::Failed);
        let mut saw_rollback_persistence_error = false;
        while let Ok(event) = runtime.events.try_recv() {
            if let CodingRuntimeEvent::Agent(AgentEvent::Error { message, .. }) = event.event {
                saw_rollback_persistence_error |=
                    message.contains("snapshot rollback persistence failed");
            }
        }
        assert!(saw_rollback_persistence_error);
        assert_eq!(
            runtime.handle.submit(UserInput::from("must fail")).await,
            Err(RuntimeError::Unavailable)
        );
        assert_eq!(
            runtime.handle.reload_capabilities().await,
            Err(RuntimeError::Unavailable)
        );
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn native_undo_rollback_merges_concurrent_sidecar_updates() {
        use jeikcode_capabilities::session::presentation::PRESENTATION_VERSION;
        use jeikcode_capabilities::session::{
            ImportInfo, ImportKind, PresentationRole, SessionManager,
        };

        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let id = "undo-sidecar-merge";
        let manager = SessionManager::for_project(project.path());
        let original_snapshot = SessionSnapshot::new(vec![
            Message::user("first"),
            Message::assistant("first answer", Vec::new()),
            Message::user("second"),
            Message::assistant("second answer", Vec::new()),
        ]);
        let original_stats = vec![
            TurnStat {
                after_message: 2,
                position_valid: true,
                turn_id: 1,
                round_count: 1,
                tool_call_count: 0,
                duration_ms: 10,
                total_tokens: 20,
                errored: false,
                used_tokens: 10,
                ctx_window: 1_000,
                model_usage: Vec::new(),
                stop_reason: None,
            },
            TurnStat {
                after_message: 4,
                position_valid: true,
                turn_id: 2,
                round_count: 1,
                tool_call_count: 1,
                duration_ms: 30,
                total_tokens: 40,
                errored: false,
                used_tokens: 20,
                ctx_window: 1_000,
                model_usage: Vec::new(),
                stop_reason: None,
            },
        ];
        let at_start = PresentationEntry {
            anchor: DisplayAnchor::AtStart,
            role: PresentationRole::Assistant,
            text: "session header".into(),
        };
        let first_turn = PresentationEntry {
            anchor: DisplayAnchor::AfterTurn { turn_id: 1 },
            role: PresentationRole::Assistant,
            text: "first divider".into(),
        };
        let removed_second_turn = PresentationEntry {
            anchor: DisplayAnchor::AfterTurn { turn_id: 2 },
            role: PresentationRole::Assistant,
            text: "second divider".into(),
        };
        let initial_presentation = PresentationFile {
            v: PRESENTATION_VERSION,
            entries: vec![
                at_start.clone(),
                first_turn.clone(),
                removed_second_turn.clone(),
            ],
        };
        let mut original_meta = SessionMeta::new(id, project.path().to_string_lossy(), 100);
        original_meta.owner = StorageOwner::Native;
        original_meta.message_count = 4;
        original_meta.turn_count = 2;
        original_meta.turn_stats = original_stats.clone();
        let lease = manager.acquire_lease(id).unwrap();
        manager
            .commit_native_import(
                &lease,
                Some(&original_snapshot),
                Some(&initial_presentation),
                &original_meta,
            )
            .unwrap();
        drop(lease);

        let CodingRuntimeStart {
            mut agent,
            mut prepare,
            provider_factory,
            plugin_hooks,
            image_preprocessor,
        } = native_start(false);
        agent.working_dir = project.path().to_path_buf();
        prepare.session = crate::SessionMode::Resume(id.into());
        let parts = prepare_with_plugin_hook_source(&agent, prepare.clone(), plugin_hooks.as_ref())
            .await
            .unwrap();
        let mut resources = RuntimeResources {
            config: agent,
            prepare,
            provider_factory,
            plugin_hooks,
            parts,
            image_preprocessor,
        };

        let mut truncated = original_snapshot.clone();
        truncated.messages.truncate(2);
        let receipt =
            persist_runtime_undo(&mut resources, Some(&original_snapshot), &mut truncated)
                .unwrap()
                .expect("native undo must retain a sidecar rollback receipt");
        assert_eq!(manager.load_snapshot(id).unwrap(), truncated);
        let persisted_meta = manager.read_meta(id).unwrap();
        assert_eq!(persisted_meta.turn_stats, vec![original_stats[0].clone()]);
        assert_eq!(persisted_meta.turn_count, 1);
        assert_eq!(persisted_meta.detached_unattributed_tokens, 40);
        assert_eq!(
            manager.read_presentation(id).unwrap().entries,
            vec![at_start.clone(), first_turn.clone()]
        );

        let concurrent_import = ImportInfo {
            legacy_schema: "test-v1".into(),
            source_sha256: "a".repeat(64),
            importer_version: 3,
            kind: ImportKind::MetadataOnly,
        };
        manager.rename(id, "renamed while undo rebuilds").unwrap();
        manager
            .update_meta(id, |meta| {
                meta.ai_named = true;
                meta.import_info = Some(concurrent_import.clone());
                meta.detached_unattributed_tokens =
                    meta.detached_unattributed_tokens.saturating_add(3);
                meta.updated_at = 1;
            })
            .unwrap();
        let concurrent_append = PresentationEntry {
            anchor: DisplayAnchor::AfterTurn { turn_id: 1 },
            role: PresentationRole::User,
            text: "appended while undo rebuilds".into(),
        };
        manager
            .append_presentation(id, concurrent_append.clone())
            .unwrap();
        let rollback_started_at = jeikcode_capabilities::session::now_ms();

        restore_runtime_undo(
            &mut resources,
            &truncated,
            &original_snapshot,
            Some(receipt),
        )
        .unwrap();

        assert_eq!(manager.load_snapshot(id).unwrap(), original_snapshot);
        let restored_meta = manager.read_meta(id).unwrap();
        assert_eq!(restored_meta.owner, StorageOwner::Native);
        assert_eq!(restored_meta.name, "renamed while undo rebuilds");
        assert!(restored_meta.user_renamed);
        assert!(restored_meta.ai_named);
        assert_eq!(restored_meta.import_info, Some(concurrent_import));
        assert_eq!(restored_meta.message_count, 4);
        assert_eq!(restored_meta.turn_count, 2);
        assert_eq!(restored_meta.turn_stats, original_stats);
        assert_eq!(
            restored_meta.detached_unattributed_tokens, 3,
            "rollback must remove only its archive delta and preserve concurrent usage"
        );
        assert!(restored_meta.updated_at >= rollback_started_at);
        assert_eq!(
            manager.read_presentation(id).unwrap().entries,
            vec![at_start, first_turn, removed_second_turn, concurrent_append,]
        );

        let mut second_truncated = original_snapshot.clone();
        second_truncated.messages.truncate(2);
        let second_receipt = persist_runtime_undo(
            &mut resources,
            Some(&original_snapshot),
            &mut second_truncated,
        )
        .unwrap()
        .expect("second native undo must retain a rollback receipt");
        let concurrently_advanced = SessionSnapshot::new(vec![
            Message::user("concurrent"),
            Message::assistant("newer answer", Vec::new()),
        ]);
        manager.save_snapshot(id, &concurrently_advanced).unwrap();

        let error = restore_runtime_undo(
            &mut resources,
            &second_truncated,
            &original_snapshot,
            Some(second_receipt),
        )
        .unwrap_err();
        assert!(error.is_snapshot_conflict());
        assert_eq!(manager.load_snapshot(id).unwrap(), concurrently_advanced);
    }

    #[test]
    fn uncertain_session_commit_requires_runtime_fail_close() {
        let error = NativePersistenceError::from(SessionStoreError::UncertainCommit {
            id: "s1".into(),
            commit_error: "meta fsync failed".into(),
            rollback_errors: vec!["snapshot rollback failed".into()],
        });

        assert!(error.requires_fail_close());
        assert!(error.to_string().contains("rollback was incomplete"));
        assert_eq!(
            persistence_fail_close_reason(&error, None),
            Some(error.to_string())
        );
        let certain_candidate = NativePersistenceError::certain("provider build failed");
        let restore_error = NativePersistenceError::certain("rollback write failed");
        assert_eq!(
            persistence_fail_close_reason(&certain_candidate, Some(&restore_error)),
            Some("snapshot rollback persistence failed: rollback write failed".into())
        );
    }

    #[test]
    fn offline_undo_preserves_snapshot_counters_and_truncates_at_selected_prompt() {
        let mut snapshot = SessionSnapshot::new(vec![
            Message::system("system"),
            Message::user("first"),
            Message::assistant("answer", Vec::new()),
            Message::user("second"),
            Message::assistant("answer 2", Vec::new()),
        ]);
        snapshot.turn_counter = 9;
        snapshot.request_counter = 12;

        let undo = undo_snapshot_to_prompt(&snapshot, Some(2)).unwrap();

        assert_eq!(undo.restored_prompt, "second");
        assert_eq!(undo.prompts_before, 2);
        assert_eq!(undo.snapshot.messages.len(), 3);
        assert_eq!(undo.snapshot.turn_counter, 9);
        assert_eq!(undo.snapshot.request_counter, 12);
    }

    #[test]
    fn undo_counters_never_regress_below_the_persisted_high_water() {
        let mut current = SessionSnapshot::new(vec![Message::user("q")]);
        current.turn_counter = 42;
        current.request_counter = 100;

        let mut truncated = current.clone();
        truncated.turn_counter = 40;
        truncated.request_counter = 90;
        clamp_snapshot_counters(&mut truncated, Some(&current), 43);
        assert_eq!(truncated.turn_counter, 43, "metadata high-water wins");
        assert_eq!(truncated.request_counter, 100, "request ids stay monotonic");

        // Without a readable persisted snapshot, the metadata turn high-water is
        // still authoritative (the restart-mid-turn case).
        let mut only_meta = current.clone();
        only_meta.turn_counter = 40;
        only_meta.request_counter = 90;
        clamp_snapshot_counters(&mut only_meta, None, 44);
        assert_eq!(only_meta.turn_counter, 44);
        assert_eq!(only_meta.request_counter, 90);
    }

    #[tokio::test]
    async fn persisted_snapshot_uses_v2_strategy_and_kernel_apply() {
        use jeikcode_kernel::stream::StreamEvent;
        use jeikcode_kernel::testkit::MockProvider;

        let messages = vec![
            Message::system("persona"),
            Message::user("original task"),
            Message::assistant("x".repeat(40_000), Vec::new()),
            Message::user("follow-up"),
            Message::assistant("y".repeat(40_000), Vec::new()),
            Message::user("active turn"),
        ];
        let structured_summary = "\
anchored summary
## 1. Original User Messages
- original task; follow-up
## 2. Task Breakdown, Artifacts & Status
- **Task 1: Session snapshot compaction**
  - Completed: Finished prior milestone cleanly
  - Current Stage: Continuing with active turn
  - Next Step: Process and respond to the active turn request
## 3. Notes & User Preferences
- Preserve existing behavior and retain recent turn verbatim";
        let provider = Arc::new(
            MockProvider::new(vec![vec![
                StreamEvent::TextDelta(structured_summary.into()),
                StreamEvent::Done { truncated: false },
            ]])
            .with_ctx_window(128_000),
        );

        let result = compact_snapshot(messages, provider, None).await;

        assert!(result.outcome.committed);
        assert!(matches!(
            result.mutation,
            SnapshotCompactionMutation::Replace { .. }
        ));
        assert_eq!(result.messages[0].text, "persona");
        assert_eq!(result.messages[1].text, "original task");
        assert!(result
            .messages
            .iter()
            .any(|message| message.text.contains("anchored summary")));
    }

    // After the evaluator returns Met, the runtime must keep the goal registered
    // with phase=Satisfied (not clear it).  The last GoalChanged event must carry
    // phase==Satisfied and active==false.
    //
    // NOTE: This test validates the *event contract only* — it observes the
    // GoalChanged(phase=Satisfied) event, which fires before any potential
    // goal=None clearing, so it was green even before the keep-goal-on-Met fix
    // and does NOT falsify the in-memory keep-goal change.  The falsifying
    // coverage (confirming a still-registered goal after Met) arrives in Task 4
    // (Submit-while-Satisfied), which can only succeed if `goal` is still set.
    #[tokio::test]
    async fn met_goal_keeps_goal_registered_with_phase_satisfied() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime(Arc::new(GoalMetProviderFactory)).await;

        handle.start_goal("tests pass").await.unwrap();
        let _ = runtime_events.recv().await; // GoalChanged(active=true)
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("done", vec![])]),
            })
            .unwrap();

        // Drain events until TurnFinished; collect the last GoalChanged seen.
        let mut last_goal_progress: Option<GoalProgress> = None;
        let _terminal = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::GoalChanged(p)) => last_goal_progress = Some(p),
                    Some(CodingRuntimeEvent::TurnFinished(completion)) => break completion,
                    Some(_) => {}
                    None => panic!("runtime events closed before met terminal"),
                }
            }
        })
        .await
        .expect("met goal did not produce a turn terminal");

        let progress = last_goal_progress.expect("no GoalChanged event was emitted after Met");
        assert_eq!(
            progress.phase,
            GoalPhase::Satisfied,
            "goal phase must be Satisfied after Met; got {:?}",
            progress.phase
        );
        assert!(!progress.active, "goal must be inactive after Met");
        assert_eq!(
            progress.terminal,
            Some(GoalTerminal::Met),
            "goal terminal must be Met"
        );

        handle.shutdown().await.unwrap();
    }

    // After a round-cap fires, the runtime must keep the goal registered with
    // phase=PausedAtCap (not clear it).  The last GoalChanged event must carry
    // phase==PausedAtCap and active==false.
    #[tokio::test]
    async fn cap_goal_keeps_goal_registered_with_phase_paused_at_cap() {
        let mut config = native_start(false).agent;
        config.goal_max_rounds = 1;
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime_with_config(
                Arc::new(GoalNotMetProviderFactory::default()),
                config,
            )
            .await;

        handle.start_goal("tests pass").await.unwrap();
        let _ = runtime_events.recv().await; // GoalChanged(active=true)
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        let _ = kernel_commands.recv().await;

        for attempt in 0..2 {
            kernel_events
                .send(AgentEvent::TurnComplete {
                    reason: StopReason::Stopped,
                })
                .unwrap();
            assert!(matches!(
                kernel_commands.recv().await,
                Some(AgentCommand::Snapshot)
            ));
            kernel_events
                .send(AgentEvent::Snapshot {
                    snapshot: SessionSnapshot::new(vec![Message::assistant("not done", vec![])]),
                })
                .unwrap();
            if attempt == 0 {
                // First round: evaluator says NotMet → continuation dispatched.
                assert!(matches!(
                    tokio::time::timeout(std::time::Duration::from_secs(2), kernel_commands.recv())
                        .await
                        .expect("first goal continuation was not dispatched"),
                    Some(AgentCommand::SendSyntheticMessage { .. })
                ));
            }
        }

        // Drain events until TurnFinished; collect the last GoalChanged seen.
        let mut last_goal_progress: Option<GoalProgress> = None;
        let terminal = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::GoalChanged(p)) => last_goal_progress = Some(p),
                    Some(CodingRuntimeEvent::TurnFinished(completion)) => break completion,
                    Some(_) => {}
                    None => panic!("runtime events closed before cap terminal"),
                }
            }
        })
        .await
        .expect("goal round cap did not produce a turn terminal");

        assert!(matches!(
            terminal,
            TurnCompletion::Completed {
                reason: StopReason::MaxRounds,
                ..
            }
        ));

        let progress =
            last_goal_progress.expect("no GoalChanged event was emitted after round cap");
        assert_eq!(
            progress.phase,
            GoalPhase::PausedAtCap,
            "goal phase must be PausedAtCap after round cap; got {:?}",
            progress.phase
        );
        assert!(!progress.active, "goal must be inactive after round cap");
        assert_eq!(
            progress.terminal,
            Some(GoalTerminal::Stopped),
            "goal terminal must be Stopped after round cap"
        );

        handle.shutdown().await.unwrap();
    }

    // When the goal is PausedAtCap and the user submits, the runtime must:
    // 1. Emit GoalChanged with phase==Pursuing (round reset to 0)
    // 2. Deliver the submitted input as the normal user message (SendMessage)
    #[tokio::test]
    async fn submit_while_paused_at_cap_resumes_goal_and_delivers_message() {
        let mut config = native_start(false).agent;
        config.goal_max_rounds = 1;
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime_with_config(
                Arc::new(GoalNotMetProviderFactory::default()),
                config,
            )
            .await;

        // --- Drive the goal to PausedAtCap ---
        handle.start_goal("tests pass").await.unwrap();
        let _ = runtime_events.recv().await; // GoalChanged(active=true)
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        let _ = kernel_commands.recv().await; // SendMessage

        for attempt in 0..2 {
            kernel_events
                .send(AgentEvent::TurnComplete {
                    reason: StopReason::Stopped,
                })
                .unwrap();
            assert!(matches!(
                kernel_commands.recv().await,
                Some(AgentCommand::Snapshot)
            ));
            kernel_events
                .send(AgentEvent::Snapshot {
                    snapshot: SessionSnapshot::new(vec![Message::assistant("not done", vec![])]),
                })
                .unwrap();
            if attempt == 0 {
                // First round: evaluator says NotMet → continuation dispatched.
                assert!(matches!(
                    tokio::time::timeout(std::time::Duration::from_secs(2), kernel_commands.recv())
                        .await
                        .expect("first goal continuation was not dispatched"),
                    Some(AgentCommand::SendSyntheticMessage { .. })
                ));
            }
        }

        // Wait until we see TurnFinished (goal capped) - drain GoalChanged events.
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::TurnFinished(_)) => break,
                    Some(_) => {}
                    None => panic!("events closed before cap terminal"),
                }
            }
        })
        .await
        .expect("cap turn did not finish");

        // --- Goal is now PausedAtCap; submit new message ---
        let submit_text = "please continue";
        handle.submit(UserInput::from(submit_text)).await.unwrap();

        // Collect events until we see SendMessage or timeout.
        let mut saw_goal_changed_pursuing = false;
        let mut saw_send_message_with_input = false;
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                tokio::select! {
                    // biased; ensures runtime_events is drained before
                    // kernel_commands, matching the emission order (GoalChanged
                    // is enqueued before SendMessage) and preventing CI flakes.
                    biased;
                    event = runtime_events.recv() => {
                        match event {
                            Some(CodingRuntimeEvent::GoalChanged(p)) => {
                                if p.phase == GoalPhase::Pursuing && p.round == 0 {
                                    saw_goal_changed_pursuing = true;
                                }
                            }
                            Some(_) => {}
                            None => break,
                        }
                    }
                    cmd = kernel_commands.recv() => {
                        match cmd {
                            Some(AgentCommand::SendMessage { text, .. }) => {
                                if text == submit_text {
                                    saw_send_message_with_input = true;
                                }
                                break;
                            }
                            _ => break,
                        }
                    }
                }
            }
        })
        .await
        .expect("submit after PausedAtCap did not deliver message within timeout");

        assert!(
            saw_goal_changed_pursuing,
            "submit while PausedAtCap must emit GoalChanged(phase=Pursuing, round=0)"
        );
        assert!(
            saw_send_message_with_input,
            "submit while PausedAtCap must deliver the input as a user message"
        );

        handle.shutdown().await.unwrap();
    }

    // When the goal is Satisfied and the user submits a follow-up, the runtime must
    // RE-ENGAGE the goal (same as PausedAtCap): resume it into Pursuing (round 0) and
    // deliver the input as the resumed goal round's user message.
    #[tokio::test]
    async fn submit_while_satisfied_reengages_goal_and_delivers_message() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _adapter) =
            controller_test_runtime(Arc::new(GoalMetProviderFactory)).await;

        // --- Drive the goal to Satisfied ---
        handle.start_goal("tests pass").await.unwrap();
        let _ = runtime_events.recv().await; // GoalChanged(active=true)
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("done", vec![])]),
            })
            .unwrap();

        // Wait until TurnFinished (goal Met/Satisfied).
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::TurnFinished(_)) => break,
                    Some(_) => {}
                    None => panic!("events closed before met terminal"),
                }
            }
        })
        .await
        .expect("satisfied turn did not finish");

        // --- Goal is now Satisfied; submit new message ---
        let submit_text = "follow-up question";
        handle.submit(UserInput::from(submit_text)).await.unwrap();

        // Collect until SendMessage; assert no GoalChanged(Pursuing) seen.
        let mut saw_goal_changed_pursuing = false;
        let mut saw_send_message_with_input = false;
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                tokio::select! {
                    // biased: GoalChanged(Pursuing) is emitted before SendMessage.
                    biased;
                    event = runtime_events.recv() => {
                        match event {
                            Some(CodingRuntimeEvent::GoalChanged(p)) => {
                                if p.phase == GoalPhase::Pursuing && p.round == 0 {
                                    saw_goal_changed_pursuing = true;
                                }
                            }
                            Some(_) => {}
                            None => break,
                        }
                    }
                    cmd = kernel_commands.recv() => {
                        match cmd {
                            Some(AgentCommand::SendMessage { text, .. }) => {
                                if text == submit_text {
                                    saw_send_message_with_input = true;
                                }
                                break;
                            }
                            _ => break,
                        }
                    }
                }
            }
        })
        .await
        .expect("submit after Satisfied did not deliver message within timeout");

        assert!(
            saw_goal_changed_pursuing,
            "submit while Satisfied must RE-ENGAGE the goal (GoalChanged Pursuing, round=0)"
        );
        assert!(
            saw_send_message_with_input,
            "submit while Satisfied must deliver the input as the resumed goal round's message"
        );

        handle.shutdown().await.unwrap();
    }

    // Classifier says NEW-GOAL: the satisfied goal re-engages AND re-tasks its
    // condition to the follow-up (badge shows the NEW question · round 1).
    #[tokio::test]
    async fn submit_while_satisfied_new_goal_retasks_condition() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _a) =
            controller_test_runtime(Arc::new(ClassifierProviderFactory {
                class_line: "Class: new-goal",
            }))
            .await;
        // --- Drive the goal to Satisfied ---
        handle.start_goal("tests pass").await.unwrap();
        let _ = runtime_events.recv().await; // GoalChanged(active=true)
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("done", vec![])]),
            })
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::TurnFinished(_)) => break,
                    Some(_) => {}
                    None => panic!("events closed before met terminal"),
                }
            }
        })
        .await
        .expect("satisfied turn did not finish");

        let submit_text = "an entirely different task";
        handle.submit(UserInput::from(submit_text)).await.unwrap();

        let mut saw_retasked_pursuing = false;
        let mut saw_send_message = false;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                tokio::select! {
                    biased;
                    event = runtime_events.recv() => match event {
                        Some(CodingRuntimeEvent::GoalChanged(p)) => {
                            if p.phase == GoalPhase::Pursuing
                                && p.round == 0
                                && p.condition == submit_text
                            {
                                saw_retasked_pursuing = true;
                            }
                        }
                        Some(_) => {}
                        None => break,
                    },
                    cmd = kernel_commands.recv() => match cmd {
                        Some(AgentCommand::SendMessage { text, .. }) => {
                            saw_send_message = text == submit_text;
                            break;
                        }
                        _ => break,
                    },
                }
            }
        })
        .await
        .expect("new-goal submit did not deliver within timeout");

        assert!(
            saw_retasked_pursuing,
            "new-goal must resume Pursuing AND re-task the condition to the new message"
        );
        assert!(saw_send_message, "the new message must be delivered");
        handle.shutdown().await.unwrap();
    }

    // Classifier says NOT-A-GOAL (chit-chat): the goal is NOT re-engaged — the message
    // runs as an ordinary turn and no GoalChanged(Pursuing) is emitted.
    #[tokio::test]
    async fn submit_while_satisfied_not_a_goal_does_not_reengage() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _a) =
            controller_test_runtime(Arc::new(ClassifierProviderFactory {
                class_line: "Class: not-a-goal",
            }))
            .await;
        // --- Drive the goal to Satisfied ---
        handle.start_goal("tests pass").await.unwrap();
        let _ = runtime_events.recv().await; // GoalChanged(active=true)
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("done", vec![])]),
            })
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::TurnFinished(_)) => break,
                    Some(_) => {}
                    None => panic!("events closed before met terminal"),
                }
            }
        })
        .await
        .expect("satisfied turn did not finish");

        let submit_text = "thanks!";
        handle.submit(UserInput::from(submit_text)).await.unwrap();

        let mut saw_goal_changed_pursuing = false;
        let mut saw_send_message = false;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                tokio::select! {
                    biased;
                    event = runtime_events.recv() => match event {
                        Some(CodingRuntimeEvent::GoalChanged(p)) => {
                            if p.phase == GoalPhase::Pursuing {
                                saw_goal_changed_pursuing = true;
                            }
                        }
                        Some(_) => {}
                        None => break,
                    },
                    cmd = kernel_commands.recv() => match cmd {
                        Some(AgentCommand::SendMessage { text, .. }) => {
                            saw_send_message = text == submit_text;
                            break;
                        }
                        _ => break,
                    },
                }
            }
        })
        .await
        .expect("not-a-goal submit did not deliver within timeout");

        assert!(saw_send_message, "the message must run as an ordinary turn");
        assert!(
            !saw_goal_changed_pursuing,
            "not-a-goal must NOT re-engage the goal (no GoalChanged Pursuing)"
        );
        handle.shutdown().await.unwrap();
    }

    // Fast-path: an empty / whitespace-only submit after a Satisfied goal skips the
    // classifier entirely and does NOT re-engage — no GoalChanged(Pursuing).
    #[tokio::test]
    async fn submit_while_satisfied_empty_input_skips_classifier() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, _a) =
            controller_test_runtime(Arc::new(GoalMetProviderFactory)).await;

        // --- Drive the goal to Satisfied ---
        handle.start_goal("tests pass").await.unwrap();
        let _ = runtime_events.recv().await; // GoalChanged(active=true)
        handle
            .submit(UserInput::from("initial turn"))
            .await
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessage { .. })
        ));
        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("done", vec![])]),
            })
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::TurnFinished(_)) => break,
                    Some(_) => {}
                    None => panic!("events closed before met terminal"),
                }
            }
        })
        .await
        .expect("satisfied turn did not finish");

        // Whitespace-only submit → fast-path, no classifier, no re-engage.
        handle.submit(UserInput::from("   ")).await.unwrap();
        let mut saw_goal_changed_pursuing = false;
        let mut saw_send_message = false;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                tokio::select! {
                    biased;
                    event = runtime_events.recv() => match event {
                        Some(CodingRuntimeEvent::GoalChanged(p)) => {
                            if p.phase == GoalPhase::Pursuing {
                                saw_goal_changed_pursuing = true;
                            }
                        }
                        Some(_) => {}
                        None => break,
                    },
                    cmd = kernel_commands.recv() => match cmd {
                        Some(AgentCommand::SendMessage { .. }) => {
                            saw_send_message = true;
                            break;
                        }
                        _ => break,
                    },
                }
            }
        })
        .await
        .expect("empty submit did not deliver within timeout");

        assert!(
            saw_send_message,
            "the (empty) message still runs as an ordinary turn"
        );
        assert!(
            !saw_goal_changed_pursuing,
            "empty input must NOT re-engage the goal (classifier skipped)"
        );
        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn compute_runtime_context_stats_reports_breakdown_from_snapshot_and_observed_tokens() {
        let mut start = native_start(false);
        start.agent.context_window = 1_000_000;
        let parts = prepare_with_plugin_hook_source(
            &start.agent,
            start.prepare.clone(),
            start.plugin_hooks.as_ref(),
        )
        .await
        .unwrap();
        let mut runtime = RuntimeResources {
            config: start.agent,
            prepare: start.prepare,
            provider_factory: start.provider_factory,
            plugin_hooks: start.plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let agent = assemble_runtime_resources(&mut runtime).unwrap();

        let baseline =
            crate::context::compute_runtime_context_stats(&runtime.parts, &runtime.config, None, 0);
        assert!(baseline.system_tokens > 0);
        assert!(baseline.tool_defs_tokens > 0);
        assert!(!baseline.system_prompt.is_empty());
        assert_eq!(baseline.cold_zone_tokens, 0);
        assert_eq!(baseline.sent_tokens, 0);
        assert_eq!(baseline.total_messages, 0);

        let sys_msg = Message::system("You are a coding assistant.");
        let first_user = Message::user("Fix the context breakdown bug.");
        let reply = Message::assistant("Sure, inspecting runtime stats.", Vec::new());
        let expected_sys_tokens = sys_msg.estimate_tokens() as usize;
        let snap = SessionSnapshot::new(vec![sys_msg, first_user, reply]);
        let observed = (expected_sys_tokens + baseline.tool_defs_tokens + 4_500) as u32;

        let stats = crate::context::compute_runtime_context_stats(
            &runtime.parts,
            &runtime.config,
            Some(&snap),
            observed,
        );
        assert_eq!(stats.used_tokens, observed);
        assert_eq!(stats.system_tokens, expected_sys_tokens);
        assert_eq!(stats.tool_defs_tokens, baseline.tool_defs_tokens);
        assert_eq!(stats.cold_zone_tokens, 0);
        assert_eq!(stats.total_messages, 2);
        assert_eq!(stats.system_prompt, "You are a coding assistant.");
        assert_eq!(
            stats.system_tokens + stats.tool_defs_tokens + stats.sent_tokens,
            observed as usize
        );
        let _ = agent.commands.send(AgentCommand::Shutdown);
        let _ = agent.task.await;
    }

    #[tokio::test]
    async fn runtime_swap_provider_for_next_round_emits_model_switched_before_next_round() {
        use jeikcode_kernel::stream::StreamEvent;
        use jeikcode_kernel::tool::ToolCall;

        struct GatedRoundOneProvider {
            round1_streaming: Arc<tokio::sync::Notify>,
            round1_release: Arc<tokio::sync::Notify>,
        }

        #[async_trait::async_trait]
        impl LlmProvider for GatedRoundOneProvider {
            fn model_name(&self) -> &str {
                "model-a"
            }

            async fn chat_stream(
                &self,
                _messages: &[Message],
                _tools: &[jeikcode_kernel::tool::ToolDef],
                _options: &jeikcode_kernel::provider::ChatOptions,
            ) -> Result<
                futures::stream::BoxStream<'static, StreamEvent>,
                jeikcode_kernel::stream::ProviderError,
            > {
                use futures::StreamExt as _;
                let round1_streaming = Arc::clone(&self.round1_streaming);
                let round1_release = Arc::clone(&self.round1_release);
                let tail = futures::stream::once(async move {
                    round1_streaming.notify_one();
                    round1_release.notified().await;
                    StreamEvent::ToolCall(ToolCall {
                        id: "call-swap-1".into(),
                        name: "glob".into(),
                        arguments: r#"{"pattern":"*.rs"}"#.into(),
                    })
                })
                .chain(futures::stream::iter([StreamEvent::Done {
                    truncated: false,
                }]));
                let stream =
                    futures::stream::once(async { StreamEvent::TextDelta("round1".into()) })
                        .chain(tail);
                Ok(Box::pin(stream))
            }
        }

        struct RoundTwoProvider;

        #[async_trait::async_trait]
        impl LlmProvider for RoundTwoProvider {
            fn model_name(&self) -> &str {
                "model-b"
            }

            async fn chat_stream(
                &self,
                _messages: &[Message],
                _tools: &[jeikcode_kernel::tool::ToolDef],
                _options: &jeikcode_kernel::provider::ChatOptions,
            ) -> Result<
                futures::stream::BoxStream<'static, StreamEvent>,
                jeikcode_kernel::stream::ProviderError,
            > {
                Ok(Box::pin(futures::stream::iter(vec![
                    StreamEvent::TextDelta("round2-from-b".into()),
                    StreamEvent::Done { truncated: false },
                ])))
            }
        }

        struct SwapTestFactory {
            round1_streaming: Arc<tokio::sync::Notify>,
            round1_release: Arc<tokio::sync::Notify>,
        }

        impl CodingProviderFactory for SwapTestFactory {
            fn build(
                &self,
                config: &CodingAgentConfig,
                _session_id: Option<&str>,
            ) -> Result<Arc<dyn LlmProvider>, crate::ProviderBuildError> {
                if config.model == "model-b" {
                    Ok(Arc::new(RoundTwoProvider))
                } else {
                    Ok(Arc::new(GatedRoundOneProvider {
                        round1_streaming: Arc::clone(&self.round1_streaming),
                        round1_release: Arc::clone(&self.round1_release),
                    }))
                }
            }
        }

        let round1_streaming = Arc::new(tokio::sync::Notify::new());
        let round1_release = Arc::new(tokio::sync::Notify::new());
        let mut start = native_start(false);
        start.agent.provider_name = "provider-a".into();
        start.agent.model = "model-a".into();
        start.provider_factory = Arc::new(SwapTestFactory {
            round1_streaming: Arc::clone(&round1_streaming),
            round1_release: Arc::clone(&round1_release),
        });

        let mut runtime = CodingRuntime::start(start).await.unwrap();
        runtime
            .handle
            .submit(UserInput::from("run a tool then switch"))
            .await
            .unwrap();

        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            round1_streaming.notified(),
        )
        .await
        .expect("round 1 did not start streaming");

        let next_cfg = CodingAgentConfig::new("key", "https://example.test/v1", "model-b", ".");
        runtime
            .handle
            .swap_provider_for_next_round(next_cfg, "provider-b".into(), "model-b".into())
            .await
            .expect("queue runtime model switch");
        round1_release.notify_one();

        let mut observed = Vec::new();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while let Some(envelope) = runtime.events.recv().await {
                match &envelope.event {
                    CodingRuntimeEvent::ModelSwitched {
                        provider, model, ..
                    } => {
                        observed.push(format!("switched:{provider}:{model}"));
                    }
                    CodingRuntimeEvent::Agent(AgentEvent::TextDelta(text)) => {
                        observed.push(format!("text:{text}"));
                    }
                    CodingRuntimeEvent::TurnFinished(_) => {
                        observed.push("finished".into());
                        break;
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("turn did not finish after model switch");

        let switched_idx = observed
            .iter()
            .position(|item| item == "switched:provider-b:model-b")
            .expect("CodingRuntime.events 必须发出 ModelSwitched");
        let round2_idx = observed
            .iter()
            .position(|item| item == "text:round2-from-b")
            .expect("第二轮必须使用 model-b 输出");
        assert!(
            switched_idx < round2_idx,
            "ModelSwitched 必须在第二轮正文前到达：{observed:?}"
        );
        runtime.handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn queued_provider_swap_shutdown_releases_session_lease_immediately() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let session_id = "swap-lease-release";
        let manager = jeikcode_capabilities::session::SessionManager::for_project(project.path());
        persist_native_session(
            &manager,
            session_id,
            project.path(),
            &SessionSnapshot::new(vec![Message::user("persisted")]),
        );

        let mut start = native_start(false);
        start.agent.working_dir = project.path().to_path_buf();
        start.agent.provider_name = "provider-a".into();
        start.agent.model = "model-a".into();
        start.prepare.session = crate::SessionMode::Resume(session_id.into());

        let runtime = CodingRuntime::start(start).await.unwrap();
        assert!(matches!(
            manager.acquire_lease(session_id),
            Err(SessionStoreError::SessionInUse { .. })
        ));

        // 排队热切换但不触发 chat_stream（apply_pending 不执行），验证关闭时不会因 Arc 环泄漏租约。
        let next_cfg =
            CodingAgentConfig::new("key", "https://example.test/v1", "model-b", project.path());
        runtime
            .handle
            .swap_provider_for_next_round(next_cfg, "provider-b".into(), "model-b".into())
            .await
            .expect("queue runtime model switch");

        runtime.handle.shutdown().await.unwrap();
        let _ = runtime.task.await.unwrap();

        let lease = manager
            .acquire_lease(session_id)
            .expect("shutdown with unconsumed queued swap must release session lease");
        drop(lease);
    }

    async fn sentry_test_runtime() -> (
        CodingRuntimeHandle,
        mpsc::UnboundedReceiver<AgentCommand>,
        mpsc::UnboundedSender<AgentEvent>,
        mpsc::UnboundedReceiver<CodingRuntimeEvent>,
        Arc<TaskCoordinator>,
        KernelRuntimeAdapter,
    ) {
        let (agent, kernel_commands, kernel_events) = fake_agent();
        let (handle, controls) = coding_runtime_control_channel();
        let (runtime_tx, runtime_events) = mpsc::unbounded_channel();
        let CodingRuntimeStart {
            agent: config,
            prepare,
            provider_factory,
            plugin_hooks,
            ..
        } = native_start(false);
        let parts =
            prepare_with_plugin_hook_source(&config, prepare.clone(), plugin_hooks.as_ref())
                .await
                .unwrap();
        let coord = Arc::clone(&parts.task_coordinator);
        let resources = RuntimeResources {
            config,
            prepare,
            provider_factory,
            plugin_hooks,
            parts,
            image_preprocessor: None,
        };
        let adapter = spawn_runtime_owner_with_protocol(
            agent,
            controls,
            runtime_tx,
            true,
            true,
            None,
            Some(resources),
        );
        (
            handle,
            kernel_commands,
            kernel_events,
            runtime_events,
            coord,
            adapter,
        )
    }

    fn tracked_entry(
        task_id: &str,
        kind: jeikcode_kernel::tool::TaskKind,
    ) -> jeikcode_kernel::task_coordinator::TrackedTaskEntry {
        jeikcode_kernel::task_coordinator::TrackedTaskEntry {
            task_id: task_id.into(),
            kind,
            pty: false,
            state: jeikcode_kernel::task_coordinator::LiveState::Running,
            command: format!("cmd-{task_id}"),
            pid: 4242,
            log_path: Some(format!("/tmp/{task_id}.log")),
            hard_limit_secs: 3600,
            started_at_ms: 1_700_000_000_000,
            started_at: std::time::Instant::now(),
            warning_sent: false,
            kill: tokio_util::sync::CancellationToken::new(),
        }
    }

    #[tokio::test]
    async fn held_turn_auto_suspends_after_normal_completion_with_agent_pty() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, coord, _adapter) =
            sentry_test_runtime().await;
        let mut entry = tracked_entry(
            "job_pty_normal_hold",
            jeikcode_kernel::tool::TaskKind::DetachedService,
        );
        entry.pty = true;
        coord.register_task(entry);

        let receipt = handle
            .submit(UserInput {
                id: Some("root-msg-pty-normal".into()),
                text: "run python".into(),
                images: vec![],
                display_text: None,
            })
            .await
            .unwrap();
        assert!(matches!(receipt, SubmitReceipt::Started { .. }));
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessageWithId { message_id, .. })
                if message_id == "root-msg-pty-normal"
        ));

        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("ready for input", vec![])]),
            })
            .unwrap();

        let mut saw_sleep_enter = false;
        let unexpected = tokio::time::timeout(std::time::Duration::from_millis(80), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::TurnSleepChanged { sleeping: true }) => {
                        saw_sleep_enter = true;
                    }
                    Some(CodingRuntimeEvent::TurnFinished(c)) => break Some(c),
                    Some(_) => {}
                    None => break None,
                }
            }
        })
        .await;
        assert!(
            unexpected.is_err(),
            "agent-owned PTY must auto-enter held_turn instead of finishing"
        );
        assert!(
            saw_sleep_enter,
            "auto held_turn must emit TurnSleepChanged(true)"
        );
        assert!(coord.current_held_epoch().is_some());
        assert!(
            handle.is_held_turn_sleeping(),
            "runtime handle must expose held_turn sleeping state for disconnect/TTL guards"
        );
        coord.clear_held_turn_and_drain();
    }

    #[tokio::test]
    async fn held_turn_state_b_suspends_on_stopped_and_wakes_on_interrupt() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, coord, _adapter) =
            sentry_test_runtime().await;
        coord.register_task(tracked_entry(
            "job_prom_b",
            jeikcode_kernel::tool::TaskKind::PromotedForeground,
        ));

        let receipt = handle
            .submit(UserInput {
                id: Some("root-msg-b".into()),
                text: "run tests".into(),
                images: vec![],
                display_text: None,
            })
            .await
            .unwrap();
        assert!(matches!(receipt, SubmitReceipt::Started { .. }));
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::SendMessageWithId { message_id, .. }) if message_id == "root-msg-b"
        ));

        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("waiting", vec![])]),
            })
            .unwrap();

        // 等待短窗口确认状态 B 拦截了 TurnFinished（保持在 held_turn 挂起态），
        // 且已发出 TurnSleepChanged { sleeping: true }。
        let mut saw_sleep_enter = false;
        let unexpected = tokio::time::timeout(std::time::Duration::from_millis(80), async {
            loop {
                match runtime_events.recv().await {
                    Some(CodingRuntimeEvent::TurnSleepChanged { sleeping: true }) => {
                        saw_sleep_enter = true;
                    }
                    Some(CodingRuntimeEvent::TurnFinished(c)) => break Some(c),
                    Some(_) => {}
                    None => break None,
                }
            }
        })
        .await;
        assert!(
            unexpected.is_err(),
            "held_turn 期间不得提前发出 TurnFinished"
        );
        assert!(
            saw_sleep_enter,
            "进入 held_turn 时必须发出 TurnSleepChanged(true)"
        );

        coord
            .push_interrupt_blocking_gate(InterruptEvent {
                task_id: "job_prom_b".into(),
                kind: jeikcode_kernel::tool::TaskKind::PromotedForeground,
                pty: false,
                input_owner: None,
                event_kind: SystemEventKind::TaskCompleted,
                command: "cargo test".into(),
                exit_code: Some(0),
                duration_secs: 25,
                log_path: Some("/tmp/job_prom_b.log".into()),
                summary_text: "- Task [job_prom_b] completed (Exit Code 0)".into(),
                error_snippet: None,
                progress_summary: None,
                is_terminal: true,
            })
            .await;

        let wakeup_cmd =
            tokio::time::timeout(std::time::Duration::from_secs(2), kernel_commands.recv())
                .await
                .expect("held_turn 唤醒超时未派发 SendSyntheticMessage");
        match wakeup_cmd {
            Some(AgentCommand::SendSyntheticMessage {
                text,
                system_event: Some(meta),
                turn_root_message_id: Some(root),
            }) => {
                assert_eq!(meta.kind, SystemEventKind::TaskCompleted);
                assert_eq!(meta.tasks.len(), 1);
                assert_eq!(meta.tasks[0].task_id, "job_prom_b");
                assert_eq!(root, "root-msg-b");
                assert!(text.contains("<system-event"));
            }
            other => panic!("expected SendSyntheticMessage with meta, got {other:?}"),
        }

        let mut saw_sleep_exit = false;
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while let Some(ev) = runtime_events.recv().await {
                if matches!(ev, CodingRuntimeEvent::TurnSleepChanged { sleeping: false }) {
                    saw_sleep_exit = true;
                    break;
                }
            }
        })
        .await
        .expect("唤醒退出 held_turn 时必须发出 TurnSleepChanged(false)");
        assert!(saw_sleep_exit);

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn held_turn_state_c_submit_steers_with_root_id_and_single_wrap() {
        let (handle, mut kernel_commands, kernel_events, _runtime_events, coord, _adapter) =
            sentry_test_runtime().await;
        coord.register_task(tracked_entry(
            "job_prom_c",
            jeikcode_kernel::tool::TaskKind::PromotedForeground,
        ));

        handle
            .submit(UserInput {
                id: Some("root-msg-c".into()),
                text: "start work".into(),
                images: vec![],
                display_text: None,
            })
            .await
            .unwrap();
        let _ = kernel_commands.recv().await;

        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("running", vec![])]),
            })
            .unwrap();

        tokio::time::sleep(std::time::Duration::from_millis(30)).await;

        // 持门闸期间预填一条事件再唤醒之前切入 Submit（确定性覆盖 State C 合并上下文路径）。
        let _gate = coord.enter_promotion_gate();
        let receipt2 = handle
            .submit(UserInput::from("follow up while held"))
            .await
            .unwrap();
        assert!(matches!(receipt2, SubmitReceipt::Steered { .. }));

        match tokio::time::timeout(std::time::Duration::from_secs(2), kernel_commands.recv())
            .await
            .expect("State C steer 未到达 kernel")
        {
            Some(AgentCommand::SendUserPrompt {
                text,
                is_steer,
                display_text,
                turn_root_message_id,
                ..
            }) => {
                assert!(is_steer, "State C Submit 必须标记 is_steer=true");
                assert_eq!(display_text.as_deref(), Some("follow up while held"));
                assert_eq!(turn_root_message_id.as_deref(), Some("root-msg-c"));
                assert!(text.contains("<user-query>\nfollow up while held\n</user-query>"));
                assert_eq!(text.matches("[jeikcode-steer]").count(), 1);
            }
            other => panic!("expected SendUserPrompt for State C, got {other:?}"),
        }
        drop(_gate);

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn held_turn_state_e_cancel_kills_promoted_exempts_detached_and_keeps_compaction() {
        let (handle, mut kernel_commands, kernel_events, mut runtime_events, coord, _adapter) =
            sentry_test_runtime().await;
        let prom = tracked_entry(
            "job_prom_e",
            jeikcode_kernel::tool::TaskKind::PromotedForeground,
        );
        let det = tracked_entry(
            "job_det_e",
            jeikcode_kernel::tool::TaskKind::DetachedService,
        );
        let prom_kill = prom.kill.clone();
        let det_kill = det.kill.clone();
        coord.register_task(prom);
        coord.register_task(det);

        handle
            .submit(UserInput {
                id: Some("root-msg-e".into()),
                text: "run suite".into(),
                images: vec![],
                display_text: None,
            })
            .await
            .unwrap();
        let _ = kernel_commands.recv().await;

        kernel_events
            .send(AgentEvent::CompactionStarted {
                trigger: CompactTrigger::Auto { utilization: 0.9 },
            })
            .unwrap();
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                loop {
                    if let Some(CodingRuntimeEvent::CompactionStarted { .. }) =
                        runtime_events.recv().await
                    {
                        break;
                    }
                }
            })
            .await,
            Ok(())
        ));

        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("running", vec![])]),
            })
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;

        handle.cancel().await.unwrap();
        assert!(
            !prom_kill.is_cancelled(),
            "State E Cancel 必须保留已升级进看板的 PromotedForeground"
        );
        assert!(
            !det_kill.is_cancelled(),
            "State E Cancel 必须严格豁免 DetachedService"
        );

        let mut saw_cancelled_turn = false;
        let mut saw_sleep_exit = false;
        let mut saw_interrupted_compaction = false;
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while let Some(ev) = runtime_events.recv().await {
                match ev {
                    CodingRuntimeEvent::TurnSleepChanged { sleeping: false } => {
                        saw_sleep_exit = true;
                    }
                    CodingRuntimeEvent::TurnFinished(TurnCompletion::Completed {
                        reason: StopReason::Cancelled,
                        ..
                    }) => {
                        saw_cancelled_turn = true;
                        break;
                    }
                    CodingRuntimeEvent::CompactionFinished {
                        completion: CompactionCompletion::Interrupted { .. },
                    } => {
                        saw_interrupted_compaction = true;
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("State E Cancel 未发出 TurnFinished(Cancelled)");
        assert!(saw_cancelled_turn);
        assert!(
            saw_sleep_exit,
            "State E Cancel 离开 held_turn 前必须发出 TurnSleepChanged(false)"
        );
        assert!(
            !saw_interrupted_compaction,
            "State E Cancel 不得打断进行中的预压缩"
        );

        kernel_events
            .send(AgentEvent::Compacted {
                trigger: CompactTrigger::Auto { utilization: 0.9 },
                epoch: 1,
                removed: 4,
                bytes_before: 400,
                bytes_after: 100,
                estimated_tokens_before: None,
                estimated_tokens_after: None,
                committed: true,
                snapshot: Some(SessionSnapshot::new(vec![])),
                metrics: None,
            })
            .unwrap();
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                loop {
                    if let Some(CodingRuntimeEvent::CompactionFinished { completion }) =
                        runtime_events.recv().await
                    {
                        break completion;
                    }
                }
            })
            .await,
            Ok(CompactionCompletion::Completed(ref outcome)) if outcome.committed
        ));

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn idle_session_wakes_for_handoff_user_input_update() {
        let (handle, mut kernel_commands, _kernel_events, _runtime_events, coord, _adapter) =
            sentry_test_runtime().await;
        let mut entry = tracked_entry("job_hd_idle", jeikcode_kernel::tool::TaskKind::UserHandoff);
        entry.pty = true;
        coord.register_task(entry);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let make = |event_kind| InterruptEvent {
            task_id: "job_hd_idle".into(),
            kind: jeikcode_kernel::tool::TaskKind::UserHandoff,
            pty: true,
            input_owner: None,
            event_kind,
            command: "node installer.js".into(),
            exit_code: None,
            duration_secs: 3,
            log_path: None,
            summary_text: "- Task [job_hd_idle] | PTY | user input".into(),
            error_snippet: None,
            progress_summary: Some("Task [job_hd_idle] PTY user input".into()),
            is_terminal: false,
        };
        // A periodic pulse must not wake an idle turn.
        coord
            .push_interrupts_for_active_turn(vec![make(SystemEventKind::ProgressPulse)])
            .await;
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(80), kernel_commands.recv())
                .await
                .is_err(),
            "idle session must ignore periodic active-turn pulses"
        );
        // Event-driven task update wakes an idle session into a synthetic turn.
        coord
            .push_task_update(vec![make(SystemEventKind::TaskUpdate)])
            .await;
        let cmd = tokio::time::timeout(std::time::Duration::from_secs(2), kernel_commands.recv())
            .await
            .expect("handoff update must wake idle runtime")
            .expect("wakeup command");
        match cmd {
            AgentCommand::SendSyntheticMessage {
                system_event: Some(meta),
                ..
            } => {
                assert_eq!(meta.kind, SystemEventKind::TaskUpdate);
                assert_eq!(meta.tasks[0].task_id, "job_hd_idle");
            }
            AgentCommand::SendSystemEvents { events, .. } => {
                assert_eq!(events.len(), 1);
                assert_eq!(events[0].system_event.tasks[0].task_id, "job_hd_idle");
            }
            other => panic!("unexpected idle wake command: {other:?}"),
        }
        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn held_turn_concurrent_draining_exits_coalesce_into_single_wakeup() {
        let (handle, mut kernel_commands, kernel_events, _runtime_events, coord, _adapter) =
            sentry_test_runtime().await;
        coord.register_task(tracked_entry(
            "job_conc_1",
            jeikcode_kernel::tool::TaskKind::PromotedForeground,
        ));
        coord.register_task(tracked_entry(
            "job_conc_2",
            jeikcode_kernel::tool::TaskKind::PromotedForeground,
        ));

        handle
            .submit(UserInput {
                id: Some("root-conc".into()),
                text: "run two tasks".into(),
                images: vec![],
                display_text: None,
            })
            .await
            .unwrap();
        let _ = kernel_commands.recv().await;

        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("waiting", vec![])]),
            })
            .unwrap();

        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        // 两项任务同时进入退出态，第一项完成写通知时第二项仍在 DrainingExit。
        assert!(coord.claim_task_exit("job_conc_1"));
        assert!(coord.claim_task_exit("job_conc_2"));

        coord
            .push_interrupt_blocking_gate(InterruptEvent {
                task_id: "job_conc_1".into(),
                kind: jeikcode_kernel::tool::TaskKind::PromotedForeground,
                pty: false,
                input_owner: None,
                event_kind: SystemEventKind::TaskFailed,
                command: "sleep 600 # A".into(),
                exit_code: Some(1),
                duration_secs: 600,
                log_path: Some("/tmp/job_conc_1.log".into()),
                summary_text: "- Task [job_conc_1] failed (Exit Code 1)".into(),
                error_snippet: None,
                progress_summary: None,
                is_terminal: true,
            })
            .await;

        let coord_delayed = Arc::clone(&coord);
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(12)).await;
            coord_delayed
                .push_interrupt_blocking_gate(InterruptEvent {
                    task_id: "job_conc_2".into(),
                    kind: jeikcode_kernel::tool::TaskKind::PromotedForeground,
                    pty: false,
                    input_owner: None,
                    event_kind: SystemEventKind::TaskCompleted,
                    command: "sleep 600 # B".into(),
                    exit_code: Some(0),
                    duration_secs: 600,
                    log_path: Some("/tmp/job_conc_2.log".into()),
                    summary_text: "- Task [job_conc_2] completed (Exit Code 0)".into(),
                    error_snippet: None,
                    progress_summary: None,
                    is_terminal: true,
                })
                .await;
        });

        let wakeup_cmd =
            tokio::time::timeout(std::time::Duration::from_secs(2), kernel_commands.recv())
                .await
                .expect("coalesced wakeup must fire");
        match wakeup_cmd {
            Some(AgentCommand::SendSystemEvents {
                events,
                turn_root_message_id: Some(root),
            }) => {
                assert_eq!(root, "root-conc");
                assert_eq!(events.len(), 2);
                assert_eq!(events[0].system_event.kind, SystemEventKind::TaskFailed);
                assert_eq!(events[1].system_event.kind, SystemEventKind::TaskCompleted);
            }
            other => panic!("expected coalesced SendSystemEvents batch, got {other:?}"),
        }
        assert!(
            kernel_commands.try_recv().is_err(),
            "must not fire a second separate wakeup command"
        );

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn held_turn_steer_at_pulse_deadline_prepends_pulse_before_user_prompt() {
        let (handle, mut kernel_commands, kernel_events, _runtime_events, coord, _adapter) =
            sentry_test_runtime().await;
        coord.register_task(tracked_entry(
            "job_held_pulse",
            jeikcode_kernel::tool::TaskKind::PromotedForeground,
        ));

        handle
            .submit(UserInput {
                id: Some("root-pulse-held".into()),
                text: "start long task".into(),
                images: vec![],
                display_text: None,
            })
            .await
            .unwrap();
        let _ = kernel_commands.recv().await;

        kernel_events
            .send(AgentEvent::TurnComplete {
                reason: StopReason::Stopped,
            })
            .unwrap();
        assert!(matches!(
            kernel_commands.recv().await,
            Some(AgentCommand::Snapshot)
        ));
        kernel_events
            .send(AgentEvent::Snapshot {
                snapshot: SessionSnapshot::new(vec![Message::assistant("sleeping", vec![])]),
            })
            .unwrap();

        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        // 沙漏恰好到达 120s 阈值，随后用户发来 steer：必须把到点脉冲塞在用户消息之前，并返回 woke_held_turn = true。
        coord.backdate_pulse_activity_for_test(std::time::Duration::from_secs(125));
        let (receipt, woke_held_turn) = handle
            .submit_steer_with_held_state(UserInput::from("steer right at deadline"), true)
            .await
            .unwrap();
        assert!(matches!(receipt, SubmitReceipt::Steered { .. }));
        assert!(woke_held_turn, "must report woke_held_turn=true");

        match tokio::time::timeout(std::time::Duration::from_secs(2), kernel_commands.recv())
            .await
            .expect("SendUserPrompt must arrive")
        {
            Some(AgentCommand::SendUserPrompt {
                text,
                context,
                context_system_event,
                display_text,
                is_steer,
                ..
            }) => {
                assert!(is_steer);
                assert_eq!(display_text.as_deref(), Some("steer right at deadline"));
                assert!(text.contains("steer right at deadline"));
                let ev_meta =
                    context_system_event.expect("due pulse must prepend context_system_event");
                assert_eq!(ev_meta.kind, SystemEventKind::ProgressPulse);
                assert!(context
                    .unwrap_or_default()
                    .contains("background_task_progress"));
            }
            other => panic!("expected SendUserPrompt with due pulse, got {other:?}"),
        }

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn active_turn_urgent_steer_keeps_and_flushes_due_pulse_before_steer() {
        let (handle, mut kernel_commands, _kernel_events, _runtime_events, coord, _adapter) =
            sentry_test_runtime().await;
        coord.register_task(tracked_entry(
            "job_active_pulse",
            jeikcode_kernel::tool::TaskKind::PromotedForeground,
        ));

        handle
            .submit(UserInput::from("initial work"))
            .await
            .unwrap();
        let _ = kernel_commands.recv().await;

        // 活跃回合内沙漏到达阈值，随后点立即发送（urgent）：绝不能丢弃脉冲，而是推入邮箱先于 steer 消费。
        coord.backdate_pulse_activity_for_test(std::time::Duration::from_secs(125));
        let (receipt, woke_held_turn) = handle
            .submit_steer_with_held_state(UserInput::from("urgent steer"), true)
            .await
            .unwrap();
        assert!(matches!(receipt, SubmitReceipt::Steered { .. }));
        assert!(!woke_held_turn, "active turn is not held_turn");

        let pending = coord.drain_pending_interrupts();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].event_kind, SystemEventKind::ProgressPulse);
        assert_eq!(pending[0].task_id, "job_active_pulse");

        match tokio::time::timeout(std::time::Duration::from_secs(2), kernel_commands.recv())
            .await
            .expect("UrgentSteer must reach kernel")
        {
            Some(AgentCommand::UrgentSteer { display_text, .. }) => {
                assert_eq!(display_text.as_deref(), Some("urgent steer"));
            }
            other => panic!("expected UrgentSteer, got {other:?}"),
        }

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn cancel_expecting_terminal_distinguishes_idle_from_active_turn() {
        let (handle, mut kernel_commands, _kernel_events, _runtime_events, _coord, _adapter) =
            sentry_test_runtime().await;

        // 空闲状态（active_turn == None）调用 cancel_expecting_terminal 必须立即返回 Ok(false)，
        // 让 daemon 知道不会再有 TurnFinished 到达，绝不能无限挂起。
        let expects_terminal_idle = handle.cancel_expecting_terminal().await.unwrap();
        assert!(!expects_terminal_idle, "idle runtime emits no TurnFinished");

        // 在途回合期间调用 cancel_expecting_terminal 必须返回 Ok(true)。
        handle
            .submit(UserInput::from("running work"))
            .await
            .unwrap();
        let _ = kernel_commands.recv().await;
        let expects_terminal_busy = handle.cancel_expecting_terminal().await.unwrap();
        assert!(
            expects_terminal_busy,
            "busy turn emits TurnFinished(Cancelled)"
        );

        handle.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn steer_continuation_queued_emits_pending_only_when_split_without_held_turn() {
        // Case A: SteerContinuationQueued arrives before Snapshot WITHOUT held_turn ->
        // TurnContinuationPending is emitted right before TurnFinished(turn_id=1).
        {
            let (handle, mut kernel_commands, kernel_events, mut runtime_events, _coord, _adapter) =
                sentry_test_runtime().await;
            handle.submit(UserInput::from("turn 1")).await.unwrap();
            let _ = kernel_commands.recv().await;

            kernel_events.send(AgentEvent::TurnStarted).unwrap();
            kernel_events
                .send(AgentEvent::TurnComplete {
                    reason: StopReason::Stopped,
                })
                .unwrap();
            assert!(matches!(
                kernel_commands.recv().await,
                Some(AgentCommand::Snapshot)
            ));
            kernel_events
                .send(AgentEvent::SteerContinuationQueued { count: 1 })
                .unwrap();
            kernel_events
                .send(AgentEvent::Snapshot {
                    snapshot: SessionSnapshot::new(vec![Message::assistant("t1", vec![])]),
                })
                .unwrap();

            let mut trace = Vec::new();
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                while let Some(ev) = runtime_events.recv().await {
                    match ev {
                        CodingRuntimeEvent::TurnContinuationPending { turn_id } => {
                            trace.push(format!("cont:{turn_id}"));
                        }
                        CodingRuntimeEvent::TurnFinished(TurnCompletion::Completed {
                            turn_id,
                            ..
                        }) => {
                            trace.push(format!("fin:{turn_id}"));
                            break;
                        }
                        _ => {}
                    }
                }
            })
            .await
            .expect("must emit TurnContinuationPending before TurnFinished");
            assert_eq!(trace, vec!["cont:1", "fin:1"]);
            handle.shutdown().await.unwrap();
        }

        // Case B: PromotedForeground active + SteerContinuationQueued -> held_turn swallows TurnComplete,
        // subsequent TurnStarted coalesces inside active turn 1 -> NEVER emits TurnContinuationPending.
        {
            let (handle, mut kernel_commands, kernel_events, mut runtime_events, coord, _adapter) =
                sentry_test_runtime().await;
            coord.register_task(tracked_entry(
                "job_held_coal",
                jeikcode_kernel::tool::TaskKind::PromotedForeground,
            ));
            handle.submit(UserInput::from("turn 1")).await.unwrap();
            let _ = kernel_commands.recv().await;

            kernel_events.send(AgentEvent::TurnStarted).unwrap();
            kernel_events
                .send(AgentEvent::TurnComplete {
                    reason: StopReason::Stopped,
                })
                .unwrap();
            assert!(matches!(
                kernel_commands.recv().await,
                Some(AgentCommand::Snapshot)
            ));
            kernel_events
                .send(AgentEvent::SteerContinuationQueued { count: 1 })
                .unwrap();
            kernel_events
                .send(AgentEvent::Snapshot {
                    snapshot: SessionSnapshot::new(vec![Message::assistant("t1", vec![])]),
                })
                .unwrap();
            // drain_pending starts continuation inside same active_turn -> consumes queued_continuation_turns.
            kernel_events.send(AgentEvent::TurnStarted).unwrap();

            // 任务完成并最终停轮：TurnContinuationPending 绝不能出现。
            assert!(coord.claim_task_exit("job_held_coal"));
            coord
                .push_interrupt_blocking_gate(InterruptEvent {
                    task_id: "job_held_coal".into(),
                    kind: jeikcode_kernel::tool::TaskKind::PromotedForeground,
                    pty: false,
                    input_owner: None,
                    event_kind: SystemEventKind::TaskCompleted,
                    command: "sleep 300".into(),
                    exit_code: Some(0),
                    duration_secs: 60,
                    log_path: None,
                    summary_text: "done".into(),
                    error_snippet: None,
                    progress_summary: None,
                    is_terminal: true,
                })
                .await;
            let _ = kernel_commands.recv().await;
            kernel_events
                .send(AgentEvent::TurnComplete {
                    reason: StopReason::Stopped,
                })
                .unwrap();
            assert!(matches!(
                kernel_commands.recv().await,
                Some(AgentCommand::Snapshot)
            ));
            kernel_events
                .send(AgentEvent::Snapshot {
                    snapshot: SessionSnapshot::new(vec![Message::assistant("t2", vec![])]),
                })
                .unwrap();

            let mut saw_continuation_pending = false;
            let mut finished_turn = None;
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                while let Some(ev) = runtime_events.recv().await {
                    match ev {
                        CodingRuntimeEvent::TurnContinuationPending { .. } => {
                            saw_continuation_pending = true;
                        }
                        CodingRuntimeEvent::TurnFinished(TurnCompletion::Completed {
                            turn_id,
                            ..
                        }) => {
                            finished_turn = Some(turn_id);
                            break;
                        }
                        _ => {}
                    }
                }
            })
            .await
            .expect("final TurnFinished must arrive");
            assert!(
                !saw_continuation_pending,
                "coalesced held_turn continuation must never emit TurnContinuationPending"
            );
            assert_eq!(finished_turn, Some(1));
            handle.shutdown().await.unwrap();
        }
    }

    #[test]
    fn output_accumulator_scales_round_buckets_and_accumulates_turn() {
        let mut acc = RuntimeOutputAccumulator::default();
        acc.begin_round();
        acc.observe_reasoning(&"think ".repeat(20));
        acc.observe_tool("{\"path\":\"README.md\"}");
        acc.observe_text(&"answer ".repeat(40));
        let first = acc.settle(&MessageMeta {
            tokens: jeikcode_kernel::stream::TokenUsage {
                prompt: 1_000,
                completion: 100,
                cached: 600,
            },
            used_tokens: 1_000,
            ctx_window: 8_192,
            turn_id: 7,
            request_id: 1,
            ..Default::default()
        });
        assert_eq!(first.turn_id, 7);
        assert_eq!(first.turn_output, 100);
        assert!(first.tool <= 10, "tiny tool args scale down proportionally");
        assert_eq!(first.reasoning + first.tool + first.body, 100);
        assert_eq!(first.turn_billable, 100 + (1_000 - 600));

        acc.begin_round();
        acc.observe_text("done");
        let second = acc.settle(&MessageMeta {
            tokens: jeikcode_kernel::stream::TokenUsage {
                prompt: 1_050,
                completion: 20,
                cached: 1_000,
            },
            used_tokens: 1_050,
            ctx_window: 8_192,
            turn_id: 7,
            request_id: 2,
            ..Default::default()
        });
        assert_eq!(second.turn_id, 7);
        assert_eq!(second.turn_output, 120);
        assert_eq!(second.turn_billable, 100 + 400 + 20 + 50);

        acc.begin_round();
        acc.observe_text("next turn");
        let next = acc.settle(&MessageMeta {
            tokens: jeikcode_kernel::stream::TokenUsage {
                prompt: 2_000,
                completion: 10,
                cached: 0,
            },
            used_tokens: 2_000,
            ctx_window: 8_192,
            turn_id: 8,
            request_id: 3,
            ..Default::default()
        });
        assert_eq!(next.turn_id, 8);
        assert_eq!(next.turn_output, 10);
        assert_eq!(next.turn_billable, 2_010);
    }

    #[test]
    fn pending_resume_command_preserves_original_message_id() {
        let mut with_id = Message::user("nih");
        with_id.id = Some("1df1b6a0-2a7b-4db7-9f16-3c79e6beb8d6".into());
        assert!(matches!(
            build_pending_resume_command(&with_id),
            AgentCommand::SendMessageWithId {
                text,
                message_id,
                ..
            } if text == "nih" && message_id == "1df1b6a0-2a7b-4db7-9f16-3c79e6beb8d6"
        ));

        let mut blank_id = Message::user("nih");
        blank_id.id = Some("   ".into());
        assert!(matches!(
            build_pending_resume_command(&blank_id),
            AgentCommand::SendMessage { text, .. } if text == "nih"
        ));
    }
}
