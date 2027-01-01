use crate::message::{ImageContent, MessageMeta, SessionSnapshot};
use crate::task_coordinator::SystemEventMeta;
use crate::tool::{ToolCall, ToolResult};
use serde::{Deserialize, Serialize};

/// Driver round-trip `kind` for the round-cap checkpoint (kernel-initiated:
/// the fuse pauses the turn and asks the driver "continue past the cap?").
/// The driver answers `{"continue": bool}`; any non-object / missing / Null
/// response degrades to `false` (stop). Distinct from `request_user_input`
/// (model-initiated, in jeikcode-capabilities).
pub const ROUND_CAP_CHECKPOINT_KIND: &str = "round_cap_checkpoint";

pub type RequestId = u64;

/// A user input that was authoritatively folded into an already-running turn.
/// Kept separate from persisted [`crate::message::Message`]: this is a transient
/// acknowledgement payload for drivers correlating their local pending UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteeredInput {
    pub text: String,
    #[serde(default)]
    pub images: Vec<ImageContent>,
    /// Stable identity of the STORED user message this input became. Lets a
    /// client bind its optimistic steer bubble to the same id the disk
    /// snapshot/transcript carries, so id-based merges (refresh, session
    /// switch, reconnect replay) never fall back to text heuristics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// Raw user-authored text captured before steer/wrapper hooks run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_text: Option<String>,
}

/// WHY a turn ended (FAILURE PERCEPTION). Carried by the terminal
/// `AgentEvent::TurnComplete { reason }` and aggregated into `Outcome::stop`, so a
/// driver (TUI / SWE-bench grader / CI) can ALWAYS tell a clean stop from a
/// failure — a failed turn can never look like an empty SUCCESS.
///
/// `#[non_exhaustive]` so new terminal causes don't break downstream matches.
/// `Stopped` is the NORMAL terminal (the model emitted no tool calls and the
/// `offer_continuation` hook did not continue), and is the `Default` so `Outcome::default()`
/// still compiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum StopReason {
    /// Normal completion: model produced no tool calls and `offer_continuation` returned None.
    #[default]
    Stopped,
    /// The `max_rounds` safety fuse tripped (too many LLM rounds this turn).
    MaxRounds,
    /// The `max_continuations` safety fuse tripped (a `offer_continuation` hook
    /// kept injecting continuations with no model agency to stop — a runaway loop).
    MaxContinuations,
    /// The always-on coarse repetition fuse observed the same model-emitted tool
    /// call pattern for too many consecutive rounds, even though exact results may
    /// have varied or the opt-in exact guard was disabled. Also used when the
    /// faster echo fuse sees the same substantial reasoning/text replayed with
    /// the same tool pattern.
    RepeatLoop,
    /// The opt-in exact tool-loop guard reached its configured stop threshold for
    /// the same call (or all-read-only batch), model-visible result(s), and success
    /// state after a warning failed to make the model change course.
    ToolLoopDetected,
    /// The provider failed to open the stream OR errored mid-stream.
    ProviderError,
    /// A liveness `stream_timeout` elapsed waiting for the next stream event.
    Timeout,
    /// The turn was cooperatively cancelled (`AgentCommand::Cancel`).
    Cancelled,
    /// A `user_prompt_submit` hook rejected the prompt — no turn ran.
    PromptRejected,
    /// A tool middleware enforced a hard policy boundary. The blocked tool
    /// result was persisted before the turn terminated, so provider pairing is valid.
    PolicyDenied,
    /// The provider returned 429 and the host chose to PAUSE (reset too far to
    /// wait out). Not a failure — already-produced content is preserved.
    RateLimited,
}

/// Driver → agent. Serializable so it crosses process/network boundaries
/// (web/daemon), not just in-process (TUI/desktop). `#[non_exhaustive]` so new
/// variants don't break downstream drivers.
#[non_exhaustive]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum AgentCommand {
    /// The user's next prompt. `images` carries optional multimodal attachments;
    /// ADDITIVE (`#[serde(default)]`) so an older `{text}`-only command still
    /// deserializes (→ no images). Empty `images` is exactly the text-only path.
    SendMessage {
        text: String,
        #[serde(default)]
        images: Vec<ImageContent>,
    },
    /// Same execution path as [`SendMessage`], but the stored user message keeps
    /// the caller-minted identity (`message_id`). ADDITIVE: drivers that do not
    /// need cross-end identity keep sending `SendMessage` unchanged.
    ///
    /// `Conversation::push` only assigns an id when the message has none, so the
    /// id supplied here survives into the snapshot, the display transcript and
    /// the wire — that is the whole point of the contract.
    SendMessageWithId {
        text: String,
        #[serde(default)]
        images: Vec<ImageContent>,
        message_id: String,
    },
    /// One real user prompt with host-owned synthetic context prepended to the
    /// SAME turn. The context is stored as `Message::synthetic_user`, then the
    /// real prompt is stored normally; one command therefore has one turn and one
    /// terminal. Used for deterministic resume context that must not become a
    /// second automated turn or leak into user-facing prompt projections.
    SendMessageWithContext {
        text: String,
        #[serde(default)]
        images: Vec<ImageContent>,
        context: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
    },
    /// User prompt carrying optional caller identity, synthetic context, and
    /// pre-wrap raw `display_text` so UI projections stay isolated from hooks
    /// and preprocessors while keeping older command variants backward-compatible.
    SendUserPrompt {
        text: String,
        #[serde(default)]
        images: Vec<ImageContent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_system_event: Option<SystemEventMeta>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        extra_context_system_events: Vec<VisibleSystemEventInput>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_text: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        is_steer: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_root_message_id: Option<String>,
    },
    /// Urgent mid-turn steer ("Send Now"): aborts current upstream wait/stream or
    /// fast-promotes unpromoted `<20s` foreground commands while preserving all
    /// conversation context verbatim, then immediately runs the follow-up round.
    UrgentSteer {
        text: String,
        #[serde(default)]
        images: Vec<ImageContent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_root_message_id: Option<String>,
    },
    /// Host-injected synthetic prompt (e.g. an automated goal-mode continuation
    /// or visible background system event wakeup).
    SendSyntheticMessage {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        system_event: Option<SystemEventMeta>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_root_message_id: Option<String>,
    },
    /// Batch of distinct visible `<system-event>` notifications delivered atomically
    /// in a single wakeup turn before calling the model once.
    SendSystemEvents {
        events: Vec<VisibleSystemEventInput>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_root_message_id: Option<String>,
    },
    /// Answer a pending AgentEvent::Request, correlated by id.
    Respond {
        id: RequestId,
        value: serde_json::Value,
    },
    /// Ask the agent to emit a snapshot of per-message execution stats.
    Snapshot,
    /// MANUAL compaction (e.g. a user `/compact`). Runs the injected
    /// `CompactionStrategy` REGARDLESS of any auto `compact_threshold` (a manual
    /// request is always honored). `focus` optionally steers the strategy toward a
    /// topic. A net-loss/no-op plan is still refused by `apply_plan` (no epoch
    /// burn). Serializable so a web/daemon driver can request it over the wire.
    Compact {
        focus: Option<String>,
    },
    Cancel,
    /// 取消当前运行中回合已排队但尚未并入模型的转向消息（steer）。
    CancelSteer {
        #[serde(default)]
        text: Option<String>,
        /// Stable client identity. When present it wins over `text`; text
        /// fallback is kept for older clients that only send the message.
        #[serde(default)]
        message_id: Option<String>,
    },
    Shutdown,
}

fn default_true() -> bool {
    true
}

/// One structured visible `<system-event>` payload inside a batched wakeup command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisibleSystemEventInput {
    pub text: String,
    pub system_event: SystemEventMeta,
}

/// 统一系统通知的分类：决定样式与去重策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    Retry,
    Timeout,
    RateLimit,
    Compaction,
    Truncation,
    Command,
    Error,
    Warning,
}

/// 统一系统通知的严重级别。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeSeverity {
    Info,
    Warning,
    Error,
}

/// 统一系统通知的状态：active 可继续按 revision 刷新，settled 为终态不再降级。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeStatus {
    Active,
    Settled,
}

/// 统一结构化系统通知载荷：流式阶段与账本持久化共用同一份身份与锚点。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemNotice {
    pub event_id: String,
    pub part_id: String,
    pub kind: NoticeKind,
    pub severity: NoticeSeverity,
    pub status: NoticeStatus,
    pub revision: u32,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_part_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<u64>,
    #[serde(default = "default_true")]
    pub persist: bool,
}

/// One call inside a `ToolBatchStarted` payload — everything the driver/UI
/// needs to render a child row in the group block.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolBatchCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
    /// True if this call may run concurrently (read-only); false → serialized
    /// behind the write-lock. Drives the UI's honest "in parallel" label.
    pub parallel_safe: bool,
}

/// Agent → driver. Serializable for the same reason. The id-correlated
/// Request/Respond pair replaces any in-process oneshot, so the round-trip
/// works identically in-process and over the wire.
#[non_exhaustive]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum AgentEvent {
    /// A turn began (perception granularity).
    TurnStarted,
    /// The model has begun an assistant message for THIS turn (one per round).
    /// Marks a fresh assistant-message boundary and carries its stable
    /// `message_id` so a driver can tag subsequent text/reasoning/tool deltas
    /// with the SAME identity the persisted `Message` will carry. Purely a
    /// boundary marker — an existing driver that ignores it is unaffected.
    AssistantMessage {
        message_id: String,
    },
    /// The REAL user prompt this turn runs on, announced at the single push
    /// seam with its stored `message_id` and its 0-based `turn_ordinal` (rank
    /// among real, non-synthetic, non-empty user prompts). Purely a boundary
    /// marker — a driver that ignores it is unaffected; a client uses it to
    /// bind its optimistic first-prompt bubble to the stored identity.
    UserMessage {
        message_id: String,
        turn_ordinal: u32,
        /// Absolute index of the stored prompt in the conversation/snapshot array
        /// (the client's `sourceIndex`). Replay clients use it to put a prompt that
        /// was cut off by the history page fold back at its real position instead
        /// of guessing from text. A hint: compaction may renumber later rows.
        message_index: usize,
    },
    TextDelta(String),
    /// A STREAMING fragment of a tool call the model is still emitting — live display of
    /// the tool name / arguments as they arrive. `index` groups fragments of the same
    /// call. Purely observational: the tool is EXECUTED later (see `ToolStarted` + the
    /// complete call); a driver may render the partial args or ignore this entirely.
    ToolCallStreaming {
        index: u32,
        id: Option<String>,
        name: Option<String>,
        arguments: String,
    },
    /// Multiple tool calls fan out from one assistant message. Fires BEFORE
    /// the per-call `ToolStarted` events, only when ≥ 2 non-duplicate calls
    /// are about to dispatch. Driver/UI uses this to render a single grouped
    /// block rather than N independent rows. Per-call events still fire for
    /// backward compat — driver dedupes via `batch_id` membership.
    ToolBatchStarted {
        batch_id: String,
        calls: Vec<ToolBatchCall>,
    },
    /// Closes the batch opened by `ToolBatchStarted`. Driver/UI finalizes
    /// the group header with `· N/M ok · Xs wall` summary.
    ToolBatchCompleted {
        batch_id: String,
        ok: usize,
        total: usize,
        elapsed_ms: u64,
    },
    ToolStarted {
        call: ToolCall,
    },
    /// Live progress from a long-running tool MID-execution (e.g. a sub-agent tool
    /// reporting a per-task update). `call_id` is the executing call's id; `message` is
    /// the tool's free-form status. Purely observational — a driver may render or ignore it.
    ToolProgress {
        call_id: String,
        message: String,
    },
    /// This call's EXECUTION returned (its Phase ② future resolved) — emitted the
    /// moment it happens, per call, so a driver can settle that row while a SLOW
    /// sibling in the same concurrent batch is still running. Purely
    /// observational: the AUTHORITATIVE [`AgentEvent::ToolResult`] (post
    /// `after`-middleware chain + size cap, and the only carrier of the result
    /// content) still follows in batch emission order. A driver may ignore it.
    ToolFinished {
        call_id: String,
        is_error: bool,
        /// Purely observational early result preview so clients can render
        /// each parallel tool independently before the ordered Phase-③
        /// `ToolResult` lands. Large results omit the preview.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview_output: Option<String>,
    },
    ToolResult {
        result: ToolResult,
        /// 未发出 `ToolStarted` 的结果（拦截、stub、未知工具、软着陆或未执行的合流子调用）
        /// 携带原始调用元数据，便于各端在不伪造执行开始的前提下还原真实工具名与参数。
        /// 正常执行过的调用保持 `None`，避免重复拷贝大体积参数。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call: Option<ToolCall>,
    },
    /// Generic middleware ↔ driver round-trip. Kernel is agnostic to kind/payload.
    Request {
        id: RequestId,
        kind: String,
        payload: serde_json::Value,
    },
    /// 一次 Provider 请求已打开。仅用于驱动 WebUI 的 TTFT 等待计时，
    /// 不进入模型上下文，也不触发持久化。
    ModelRequestStarted {
        request_id: u64,
    },
    /// 本轮首个有效内容 Token（思考 / 正文 / 工具调用）已到达。
    /// `ttft_ms` 从 Provider 请求打开时刻起算，元数据心跳不计入。
    ModelFirstToken {
        request_id: u64,
        message_id: String,
        ttft_ms: u64,
    },
    /// 后端按真实输出 chunk 的 3 秒滑动窗口计算的 TPS。
    /// 所有实例共享同一值；不读取上游返回的 TPS。
    ModelPerfUpdate {
        request_id: u64,
        message_id: String,
        ttft_ms: u64,
        tps: f32,
    },
    /// Per-LLM-call execution stats (perception side; mirrors the message sidecar).
    Usage(MessageMeta),
    /// Whole-conversation snapshot (reply to Snapshot command). Carries the
    /// LOSSLESS, VERSIONED `SessionSnapshot` — full `Vec<Message>` (role / text /
    /// tool_calls / tool_call_id / meta), suitable for persist + resume.
    Snapshot {
        snapshot: SessionSnapshot,
    },
    /// TERMINAL turn event. `reason` (FAILURE PERCEPTION) says WHY the turn ended —
    /// `Stopped` (normal) vs a failure/fuse (`ProviderError`/`Timeout`/`MaxRounds`/
    /// `MaxContinuations`/`RepeatLoop`/`ToolLoopDetected`/`Cancelled`/
    /// `PromptRejected`/`PolicyDenied`). A driver can no longer mistake a failed turn for an empty
    /// success.
    TurnComplete {
        reason: StopReason,
    },
    /// 轮末退出 `run_turn` 时将尚未并入的在途 `steer` 转入 `Agent::pending` 准备立即续跑，
    /// 供外层调度器准确感知“未触发 `AgentEvent::Steered` 但即将由 `drain_pending` 开启下一段回合”，
    /// 避免外层靠计数器猜测而误吞终态。
    SteerContinuationQueued {
        count: usize,
    },
    /// A failure (failed open / mid-stream / timeout / max-rounds / prompt-rejected /
    /// tool error). `message` is the human-readable cause; `http_status` + `code` are
    /// the STRUCTURED error code for provider failures (`None` for kernel-internal ones).
    Error {
        message: String,
        #[serde(default)]
        http_status: Option<u16>,
        #[serde(default)]
        code: Option<String>,
    },
    /// The turn was cooperatively cancelled (AgentCommand::Cancel mid-turn).
    /// Emitted immediately before the terminal TurnComplete on a cancel path;
    /// any dangling tool_calls have been backfilled with synthetic results so
    /// the conversation stays API-valid.
    Cancelled,
    /// Model thinking/reasoning channel. The reasoning is BOTH emitted live here
    /// (perception side) AND accumulated + stored on `Message.reasoning` (claim 29),
    /// and is transformable per-chunk via `LifecycleHooks::on_reasoning_delta`
    /// (symmetric to visible text via `on_text_delta`) — so a redaction reaches both
    /// the live channel and storage consistently.
    Reasoning(String),
    /// Non-fatal advisory (e.g. a truncated response). The turn still completes.
    Warning(String),
    /// 重试进度（可落盘）：同一次故障的每个尝试共用 `notice_id` / `part_id`，
    /// 客户端按 id 原地更新，历史按最后一条收敛。
    RetryNotice {
        notice_id: String,
        part_id: String,
        message: String,
        attempt: u32,
        max: u32,
    },
    /// 统一结构化系统通知：同 `event_id` 按 `revision` 原地升级并在终态收敛，
    /// 携带 `anchor_message_id` 保证实时流式与账本重放落位一致。
    SystemNotice(SystemNotice),
    /// 可见后台系统事件实时直播帧（与入栈的 `Message` 共用内核铸造的唯一 `message_id` 与时间戳）。
    VisibleSystemEvent {
        message_id: String,
        text: String,
        system_event: SystemEventMeta,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_root_message_id: Option<String>,
        #[serde(default)]
        created_at_ms: u64,
    },
    /// A 429 rate-limit PAUSE (host decided the reset is too far to auto-wait).
    /// A driver renders this as a non-error pause line with the reset time, NOT
    /// as a red error. `secs_until_reset`/`reset_at_display` may be empty when the
    /// host had no usage data.
    RateLimited {
        reset_at_display: String,
        reset_label: String,
        #[serde(default)]
        secs_until_reset: Option<u64>,
        /// `true` = WaitAndRetry (kernel will sleep then retry automatically);
        /// `false` = Pause (kernel stopped the turn, user must act).
        #[serde(default)]
        auto_resuming: bool,
        /// The provider's OWN 429 message (already extracted, no `HTTP …:` prefix),
        /// when the 429 carried an actionable body — e.g. a user's external model
        /// replying `余额不足或无可用资源包,请充值`. `None` for CodingPlan-window
        /// pauses (they carry `reset_*` instead) and for auto-retry. A driver surfaces
        /// it ONLY on the generic (non-CodingPlan) pause so an external-model 429 shows
        /// its real reason instead of a bare "HTTP 429".
        #[serde(default)]
        server_message: Option<String>,
    },
    /// One or more user prompts were folded ("steered") into the running turn at
    /// a round boundary. `count` folded this round. Drivers relabel their
    /// type-ahead indicator from "queued" to "folded into current turn".
    Steered {
        count: usize,
        /// Exact inputs folded at this boundary. Additive for wire
        /// compatibility: older events deserialize with an empty list.
        #[serde(default)]
        inputs: Vec<SteeredInput>,
    },
    /// A compaction is ABOUT TO RUN — emitted before the strategy plans/summarizes
    /// (a manual `/compact` may make a slow one-shot LLM summary call here). Lets a
    /// driver show a "compacting…" progress line before the possibly multi-second
    /// work; the outcome (sizes / committed) is not known yet — see `Compacted`.
    CompactionStarted {
        trigger: crate::message::CompactTrigger,
    },
    /// A compaction was ATTEMPTED (mirrors `message::CompactReport`). `committed`
    /// distinguishes a real shrink (history rewritten, `epoch` bumped to the NEW
    /// generation, `bytes_after < bytes_before`) from a REFUSED one (net-loss guard
    /// or no-op plan: history byte-identical, `epoch` unchanged, `removed == 0`).
    /// Emitted on BOTH the auto task-boundary trigger and the manual `Compact`
    /// command. Serializable for web/daemon drivers.
    Compacted {
        /// WHY this compaction ran — `Auto` (task-boundary pressure), `Manual` (`/compact`),
        /// or `Overflow { attempt }` (hard context-overflow recovery). Lets a telemetry sink
        /// distinguish normal-path compaction from emergency overflow recovery.
        trigger: crate::message::CompactTrigger,
        epoch: u64,
        removed: usize,
        bytes_before: usize,
        bytes_after: usize,
        /// Prompt size measured/estimated right before compaction so runtime
        /// outcomes, headless CLI output, and no-op notices stay aligned with
        /// the persisted compaction `SystemNotice`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        estimated_tokens_before: Option<usize>,
        /// Prompt size after compaction preserving the fixed non-history
        /// (tool-definition/provider) overhead. Present when measured/computed
        /// on commit; runtime drivers use it for the instantaneous footer gauge.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        estimated_tokens_after: Option<usize>,
        committed: bool,
        /// Exact post-compaction working set. Present for a committed manual
        /// compaction so driver-owned session mirrors can persist the same bytes
        /// before reporting success; absent for no-op/auto/overflow attempts.
        #[serde(default)]
        snapshot: Option<SessionSnapshot>,
        /// 全链路压缩观测指标（缓存命中、摘要/换入耗时、退化/夺权/切分标志等）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metrics: Option<crate::message::CompactionMetrics>,
    },
    /// A prepared manual compaction could not be durably checkpointed. The live
    /// conversation and cache epoch are unchanged.
    CompactionFailed {
        trigger: crate::message::CompactTrigger,
        error: crate::checkpoint::CompactionCheckpointError,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_message_serde_is_additive_for_images() {
        // An OLD {text}-only command (no `images`) must still deserialize → no images.
        let cmd: AgentCommand = serde_json::from_str(r#"{"SendMessage":{"text":"hi"}}"#).unwrap();
        match cmd {
            AgentCommand::SendMessage { text, images } => {
                assert_eq!(text, "hi");
                assert!(images.is_empty());
            }
            _ => panic!("expected SendMessage"),
        }
    }

    #[test]
    fn send_synthetic_message_serde_roundtrip() {
        let cmd = AgentCommand::SendSyntheticMessage {
            text: "continue".into(),
            system_event: None,
            turn_root_message_id: None,
        };
        let json = serde_json::to_string(&cmd).unwrap();
        let back: AgentCommand = serde_json::from_str(&json).unwrap();
        assert!(
            matches!(back, AgentCommand::SendSyntheticMessage { text, system_event: None, .. } if text == "continue")
        );
    }

    #[test]
    fn visible_system_event_serde_roundtrip() {
        use crate::task_coordinator::{SystemEventKind, SystemEventTaskRef};
        use crate::tool::TaskKind;

        let meta = SystemEventMeta {
            kind: SystemEventKind::TaskCompleted,
            tasks: vec![SystemEventTaskRef {
                task_id: "job_rt".into(),
                kind: TaskKind::PromotedForeground,
                pty: false,
                command: "cargo test".into(),
                exit_code: Some(0),
                duration_secs: 42,
                log_path: Some("/tmp/job_rt.log".into()),
                error_snippet: None,
                progress_summary: None,
                owner: Some("agent".into()),
                reason_code: None,
                reason_detail: None,
            }],
        };
        let ev = AgentEvent::VisibleSystemEvent {
            message_id: "m-ev-1".into(),
            text: "<system-event>done</system-event>".into(),
            system_event: meta.clone(),
            turn_root_message_id: Some("m-root-1".into()),
            created_at_ms: 1_700_000_000_123,
        };
        let json = serde_json::to_string(&ev).unwrap();
        let decoded: AgentEvent = serde_json::from_str(&json).unwrap();
        assert!(matches!(
            decoded,
            AgentEvent::VisibleSystemEvent {
                message_id,
                system_event,
                turn_root_message_id,
                created_at_ms: 1_700_000_000_123,
                ..
            } if message_id == "m-ev-1"
                && system_event == meta
                && turn_root_message_id.as_deref() == Some("m-root-1")
        ));
    }

    #[test]
    fn send_message_with_context_serde_roundtrip() {
        let legacy: AgentCommand = serde_json::from_str(
            r#"{"SendMessageWithContext":{"text":"continue","images":[],"context":"hidden recovery"}}"#,
        )
        .unwrap();
        assert!(matches!(
            legacy,
            AgentCommand::SendMessageWithContext {
                text,
                context,
                images,
                message_id: None,
            } if text == "continue" && context == "hidden recovery" && images.is_empty()
        ));

        let cmd = AgentCommand::SendMessageWithContext {
            text: "continue".into(),
            images: vec![],
            context: "hidden recovery".into(),
            message_id: Some("u-123".into()),
        };
        let json = serde_json::to_string(&cmd).unwrap();
        let back: AgentCommand = serde_json::from_str(&json).unwrap();
        assert!(matches!(
            back,
            AgentCommand::SendMessageWithContext {
                text,
                context,
                images,
                message_id,
            } if text == "continue"
                && context == "hidden recovery"
                && images.is_empty()
                && message_id.as_deref() == Some("u-123")
        ));
    }

    #[test]
    fn send_message_wire_format_unchanged_by_synthetic_variant() {
        // 旧 JSON 形态与 Rust 构造均不受新变体影响(additive API)。
        let cmd: AgentCommand = serde_json::from_str(r#"{"SendMessage":{"text":"hi"}}"#).unwrap();
        match cmd {
            AgentCommand::SendMessage { text, images } => {
                assert_eq!(text, "hi");
                assert!(images.is_empty());
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn steered_serde_defaults_missing_inputs_and_roundtrips_payload() {
        let old: AgentEvent = serde_json::from_str(r#"{"Steered":{"count":1}}"#).unwrap();
        assert!(matches!(
            old,
            AgentEvent::Steered {
                count: 1,
                inputs
            } if inputs.is_empty()
        ));

        let event = AgentEvent::Steered {
            count: 1,
            inputs: vec![SteeredInput {
                text: "follow up".into(),
                images: Vec::new(),
                message_id: None,
                display_text: Some("follow up".into()),
            }],
        };
        let json = serde_json::to_string(&event).unwrap();
        let roundtrip: AgentEvent = serde_json::from_str(&json).unwrap();
        assert!(matches!(
            roundtrip,
            AgentEvent::Steered {
                count: 1,
                inputs
            } if inputs == vec![SteeredInput {
                text: "follow up".into(),
                images: Vec::new(),
                message_id: None,
                display_text: Some("follow up".into()),
            }]
        ));
    }

    #[test]
    fn compacted_serde_defaults_missing_snapshot_to_none() {
        let event: AgentEvent = serde_json::from_str(
            r#"{"Compacted":{"trigger":{"Manual":{"focus":null}},"epoch":1,"removed":2,"bytes_before":100,"bytes_after":50,"committed":true}}"#,
        )
        .unwrap();
        assert!(matches!(
            event,
            AgentEvent::Compacted { snapshot: None, .. }
        ));
    }

    #[test]
    fn compaction_failure_round_trips_with_typed_error() {
        let event = AgentEvent::CompactionFailed {
            trigger: crate::message::CompactTrigger::Manual { focus: None },
            error: crate::checkpoint::CompactionCheckpointError::new("disk full"),
        };
        let json = serde_json::to_string(&event).unwrap();
        let decoded: AgentEvent = serde_json::from_str(&json).unwrap();
        assert!(matches!(
            decoded,
            AgentEvent::CompactionFailed { error, .. } if error.message() == "disk full"
        ));
    }
}
