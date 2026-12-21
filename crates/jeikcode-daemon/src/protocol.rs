//! 供前端客户端（如 `jeikcode-tuix`）复用的纯协议类型、常量与无状态辅助函数出口。
//! 不暴露 `CodingRuntime`、`CodingRuntimeHandle`、`DriverCommand` 或 `SessionRuntimeRegistry`。

pub use jeikcode_coding::runtime::{
    CompactionCompletion, CompactionInterruption, CompactionOutcome,
};
pub use jeikcode_coding::session_runtime_registry::{
    RuntimeActivity, SequencedSessionEvent, SessionViewEvent,
};
pub use jeikcode_coding::session_title::should_accept_ai_name;
pub use jeikcode_coding::{
    config_sync, effective_compact_threshold_for, resolve_provider_pricing, watermark_input_budget,
    CodingAgentConfig, CodingRuntimeConfig, CodingRuntimeEvent, DeferredRuntimeState, GoalPhase,
    GoalTerminal, LocalContextInput, McpStatusSnapshot, McpToolsSnapshot,
    ProviderUnavailableReason, ReconfigureKind, RewindCatalog, RewindResult, RewindScope,
    RuntimeError, RuntimeExit, RuntimeExitReason, RuntimeGeneration, RuntimeMode, RuntimePhase,
    RuntimeRequest, RuntimeSnapshotError, RuntimeTurnStats, RuntimeUnavailable,
    SequencedRuntimeEvent, SessionChanged, TurnCompletion, UserInput, MAX_LIVE_SESSIONS,
};
pub use jeikcode_kernel::agent::distinct_tool_call_count;
pub use jeikcode_kernel::checkpoint::CompactionCheckpointError;
pub use jeikcode_kernel::event::{
    AgentEvent, NoticeSeverity, NoticeStatus, RequestId, SteeredInput, StopReason, ToolBatchCall,
    ROUND_CAP_CHECKPOINT_KIND,
};
pub use jeikcode_kernel::message::{
    cold_summaries_from_messages, CompactTrigger, ImageCompressionModeKind, ImageContent, Message,
    Role, SessionSnapshot, LEGACY_COLD_SUMMARY_ORIGIN, LEGACY_COLD_SUMMARY_PREFIX,
    TURN_DIAGNOSTIC_ORIGIN,
};
pub use jeikcode_kernel::stream::TokenUsage;
pub use jeikcode_kernel::task_coordinator::{SystemEventKind, SystemEventMeta};
pub use jeikcode_kernel::tool::{TaskKind, ToolBackgroundMeta, ToolCall};
