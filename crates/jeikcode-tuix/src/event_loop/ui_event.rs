use std::path::PathBuf;
use std::time::Duration;

use jeikcode_kernel::event::ToolBatchCall;
use jeikcode_kernel::message::{ImageContent, SessionSnapshot};
use jeikcode_kernel::stream::TokenUsage;
use jeikcode_kernel::tool::ToolCall;

/// TUI-only presentation events. Runtime and live-session inputs are projected
/// into this type at the driver boundary; it is not an engine protocol.
#[derive(Debug, Clone)]
pub enum UiEvent {
    TextDelta(String),
    ReasoningDelta(String),
    ToolCallStreaming {
        name: String,
        hint: String,
        /// Char length of THIS streamed argument fragment — accumulated into
        /// `turn_output_chars` so the spinner's `↑ N tokens` indicator ticks
        /// while the model emits a long tool call (the fragment content itself
        /// isn't shown; only `hint`'s first chars are).
        arg_chars: usize,
    },
    ToolCallStarted {
        id: String,
        name: String,
        arguments: String,
    },
    ToolBatchStarted {
        batch_id: String,
        calls: Vec<ToolBatchCall>,
    },
    ToolBatchCompleted {
        batch_id: String,
        ok: usize,
        total: usize,
        elapsed_ms: u64,
    },
    ToolOutputChunk {
        call_id: String,
        chunk: String,
    },
    ToolCallResult {
        call_id: String,
        name: String,
        output: String,
        success: bool,
        duration: Duration,
        background_meta: Option<jeikcode_kernel::tool::ToolBackgroundMeta>,
    },
    /// Per-call early completion (before the ordered batch `ToolCallResult`).
    /// Lets a parallel batch light up each finished child immediately.
    ToolCallFinished {
        call_id: String,
        success: bool,
        preview_output: Option<String>,
    },
    VisibleSystemEvent {
        message_id: String,
        text: String,
        system_event: jeikcode_kernel::task_coordinator::SystemEventMeta,
    },
    ApprovalNeeded {
        tool_name: String,
        reason: String,
        call: ToolCall,
        snapshot: SessionSnapshot,
    },
    TokenUsage {
        /// Raw provider token breakdown used by session/cost counters.
        tokens: TokenUsage,
        /// Prompt occupancy of the most recent request, used by the footer.
        used_tokens: usize,
        /// Context cap paired with `used_tokens`.
        ctx_window: usize,
    },
    PhaseChange(UiAgentPhase),
    TurnComplete {
        duration: Duration,
        total_tokens: usize,
        turn_count: usize,
        tool_call_count: usize,
        stop_reason: UiTurnStopReason,
        snapshot: SessionSnapshot,
    },
    TurnCancelled {
        snapshot: SessionSnapshot,
    },
    ConversationTruncated {
        snapshot: SessionSnapshot,
        restored_prompt: String,
        target_n: usize,
        prompts_before: usize,
    },
    UndoFailed {
        requested: usize,
        available: usize,
    },
    MessagesSync {
        snapshot: SessionSnapshot,
    },
    ConversationRestored {
        restore_id: u64,
        snapshot: SessionSnapshot,
    },
    ConversationRestoreFailed {
        restore_id: u64,
        error: String,
    },
    Error {
        error: String,
        snapshot: SessionSnapshot,
    },
    Warning(String),
    RateLimited {
        reset_at_display: String,
        reset_label: String,
        secs_until_reset: Option<u64>,
        auto_resuming: bool,
        server_message: Option<String>,
    },
    HookWarningHint(String),
    RestorePendingImages {
        images: Vec<ImageContent>,
        markers: Vec<usize>,
    },
    VisionPreprocessSuccess {
        vl_model: String,
        char_count: usize,
    },
    SubAgentDispatchStart {
        tasks: Vec<SubAgentTaskInfo>,
    },
    SubAgentDispatchEnd,
    SubAgentTaskStarted {
        index: usize,
    },
    SubAgentTaskDone {
        index: usize,
        elapsed_ms: u64,
        turns: usize,
        summary: String,
    },
    SubAgentTaskFailed {
        index: usize,
        elapsed_ms: u64,
        turns: usize,
        reason: String,
    },
    GoalUpdate {
        active: bool,
        terminal: Option<jeikcode_coding::GoalTerminal>,
        phase: jeikcode_coding::GoalPhase,
        round: u32,
        elapsed_secs: u64,
        condition: String,
        last_reason: Option<String>,
    },
    WorkingDirChanged(PathBuf),
    ProjectSwitched(PathBuf),
    RemoteSlashCommand(String),
    ContextStats {
        system_tokens: usize,
        sent_tokens: usize,
        dropped_tokens: usize,
        working_set_tokens: usize,
        total_messages: usize,
        tool_defs_tokens: usize,
        cold_zone_tokens: usize,
        ctx_window: usize,
        ctx_name: String,
        system_prompt: String,
    },
    UserEcho {
        text: String,
        id: Option<String>,
        display_text: Option<String>,
    },
    /// Authoritative kernel persistence identity emitted for a real user prompt.
    UserMessageIdentified {
        message_id: String,
    },
    /// Another live view answered a runtime-owned interactive request. The TUI
    /// uses this driver-local terminal to dismiss only the matching panel; it
    /// is presentation coordination, not a second runtime request terminal.
    SharedRequestResolved {
        request_id: jeikcode_kernel::event::RequestId,
        kind: String,
    },
    PeerBusy(bool),
    ProviderChanged(String),
    ModeChanged {
        plan: bool,
        bypass: bool,
    },
    SessionRenamed {
        name: String,
    },
    Steered {
        count: usize,
        inputs: Vec<jeikcode_kernel::event::SteeredInput>,
    },
    /// Another view (WebUI steer card) admitted a steer waiting to fold.
    SteerPending {
        text: String,
        display_text: Option<String>,
        images: Vec<ImageContent>,
        client_input_id: Option<String>,
    },
    /// Another view withdrew/requeued a pending steer before it folded.
    SteerCancelled {
        text: Option<String>,
        display_text: Option<String>,
        client_input_id: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum UiAgentPhase {
    Idle,
    Thinking,
    CallingTool(String),
    WaitingApproval,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiTurnStopReason {
    Natural,
    TurnLimit,
    StepLimit,
    Cancelled,
    Error,
}

impl UiTurnStopReason {
    pub fn as_tag(&self) -> &'static str {
        match self {
            Self::Natural => "natural",
            Self::TurnLimit => "turn_limit",
            Self::StepLimit => "step_limit",
            Self::Cancelled => "cancelled",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SubAgentTaskInfo {
    pub path: String,
    pub dedup_suffix: String,
}

#[cfg(test)]
mod tests {
    use super::UiEvent;

    #[test]
    fn tool_batch_payload_is_kernel_native() {
        let calls: Vec<jeikcode_kernel::event::ToolBatchCall> =
            vec![jeikcode_kernel::event::ToolBatchCall {
                id: "call-1".into(),
                name: "read_file".into(),
                arguments: "{}".into(),
                parallel_safe: true,
            }];

        let event = UiEvent::ToolBatchStarted {
            batch_id: "batch-1".into(),
            calls,
        };
        assert!(matches!(event, UiEvent::ToolBatchStarted { calls, .. } if calls.len() == 1));
    }
}
