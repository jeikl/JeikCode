//! `wait` — explicit sleep bridge for monitored background tasks.
//!
//! A successful `wait` call tells the kernel to end the current turn with
//! `StopReason::Stopped`; the runtime's existing `held_turn` gate then suspends
//! the turn until the next status/completion interrupt wakes it. `PromotedForeground`,
//! `UserHandoff`, and persistent PTY tasks qualify; non-PTY `DetachedService`
//! tasks remain intentionally excluded.

use async_trait::async_trait;
use jeikcode_kernel::tool::{RiskLevel, TaskKind, Tool, ToolContext, ToolResult};
use serde_json::json;
use std::sync::Arc;

use super::bash_runtime::BashRuntimeState;
use super::{err, ok};

#[derive(Clone, Default)]
pub struct WaitTool {
    runtime: Option<Arc<BashRuntimeState>>,
}

impl WaitTool {
    pub fn with_runtime_state(runtime: Arc<BashRuntimeState>) -> Self {
        Self {
            runtime: Some(runtime),
        }
    }

    fn runtime_state(&self) -> Arc<BashRuntimeState> {
        self.runtime
            .clone()
            .unwrap_or_else(|| Arc::new(BashRuntimeState::new()))
    }
}

#[async_trait]
impl Tool for WaitTool {
    fn name(&self) -> &str {
        "wait"
    }

    fn description(&self) -> &str {
        "When a run_command process has entered the background and there is no other independent task to execute, use wait to enter system sleep and wait for automatic task status wake-up."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        })
    }

    fn risk(&self, _args: &str) -> RiskLevel {
        RiskLevel::Safe
    }

    fn read_only_hint(&self) -> bool {
        true
    }

    fn parallel_safe(&self, _args: &str) -> bool {
        false
    }

    fn is_terminal_wave(&self, _args: &str) -> bool {
        true
    }

    fn suspends_turn_on_success(&self) -> bool {
        true
    }

    async fn execute(&self, _args: &str, _ctx: &ToolContext) -> ToolResult {
        let runtime = self.runtime_state();
        let has_waitable = runtime.active_background_tasks().iter().any(|task| {
            matches!(
                task.kind,
                TaskKind::PromotedForeground | TaskKind::UserHandoff
            ) || task.pty
        });
        if !has_waitable {
            return err(
                "No waitable background task is running (only one_shot promoted tasks, user handoff tasks, or PTY tasks can be waited on); cannot enter sleep.",
            );
        }
        ok("Slept successfully.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::bash_runtime::{new_terminal_channel, LiveBash, LiveTaskPhase};
    use jeikcode_kernel::tool::ProgressSink;
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8};
    use std::time::Instant;
    use tokio_util::sync::CancellationToken;

    fn dummy_ctx() -> ToolContext {
        ToolContext {
            working_dir: PathBuf::from("."),
            cancel: CancellationToken::new(),
            progress: ProgressSink::noop(),
            requester: None,
        }
    }

    fn seed_task(rt: &BashRuntimeState, task_id: &str, kind: TaskKind) {
        let task = Arc::new(LiveBash {
            task_id: task_id.into(),
            pid: 0,
            session_id: "sess-wait".into(),
            command: "cargo test".into(),
            phase: std::sync::Mutex::new(LiveTaskPhase::Background(kind)),
            log_path: std::sync::RwLock::new(Some("/tmp/job.log".into())),
            total_lines_emitted: AtomicU64::new(0),
            last_reported_line: AtomicU64::new(0),
            hard_limit_secs: 3600,
            started_at_ms: 1_700_000_000_000,
            stop_origin: AtomicU8::new(0),
            timed_out: AtomicBool::new(false),
            started_at: Instant::now(),
            kill: CancellationToken::new(),
            early_promote: CancellationToken::new(),
            progress: ProgressSink::noop(),
            ring_buffer: Arc::new(std::sync::Mutex::new(VecDeque::new())),
            terminal_tx: new_terminal_channel(),
            stdout_log_pending: std::sync::Mutex::new(String::new()),
            stderr_log_pending: std::sync::Mutex::new(String::new()),
        });
        rt.register_live_bash(task);
    }

    #[test]
    fn wait_schema_is_empty_object_and_advertises_suspension() {
        let tool = WaitTool::with_runtime_state(Arc::new(BashRuntimeState::new()));
        assert_eq!(tool.name(), "wait");
        let schema = tool.parameters_schema();
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["properties"], json!({}));
        assert!(tool.suspends_turn_on_success());
        assert!(tool.is_terminal_wave("{}"));
        assert!(!tool.parallel_safe("{}"));
        assert!(tool.description().contains("entered the background"));
    }

    #[tokio::test]
    async fn wait_fails_without_promoted_foreground_task() {
        let rt = Arc::new(BashRuntimeState::new());
        let tool = WaitTool::with_runtime_state(Arc::clone(&rt));

        let empty = tool.execute("{}", &dummy_ctx()).await;
        assert!(empty.is_error);
        assert!(empty.content.contains("No waitable background task"));

        // Explicit run_mode=service services are deliberately NOT waitable.
        seed_task(&rt, "job_detached", TaskKind::DetachedService);
        let detached_only = tool.execute("{}", &dummy_ctx()).await;
        assert!(detached_only.is_error);
        assert!(detached_only
            .content
            .contains("No waitable background task"));
    }

    #[tokio::test]
    async fn wait_succeeds_with_user_handoff_task() {
        let rt = Arc::new(BashRuntimeState::new());
        seed_task(&rt, "job_handoff", TaskKind::UserHandoff);
        let tool = WaitTool::with_runtime_state(Arc::clone(&rt));
        let result = tool.execute("{}", &dummy_ctx()).await;
        assert!(!result.is_error, "{}", result.content);
    }

    #[tokio::test]
    async fn wait_succeeds_with_promoted_foreground_task() {
        let rt = Arc::new(BashRuntimeState::new());
        seed_task(&rt, "job_promoted", TaskKind::PromotedForeground);
        let tool = WaitTool::with_runtime_state(Arc::clone(&rt));
        let result = tool.execute("{}", &dummy_ctx()).await;
        assert!(!result.is_error, "{}", result.content);
        assert!(result.content.contains("Slept successfully."));
    }
}
