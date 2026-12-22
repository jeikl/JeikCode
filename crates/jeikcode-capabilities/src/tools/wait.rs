//! `wait` — explicit sleep bridge for monitored background tasks.
//!
//! A successful `wait` call tells the kernel to end the current turn with
//! `StopReason::Stopped`; the runtime's existing `held_turn` gate then suspends
//! the turn until the next status/completion interrupt wakes it. `PromotedForeground`,
//! `UserHandoff`, and persistent PTY tasks qualify; non-PTY `DetachedService`
//! tasks remain intentionally excluded.

use async_trait::async_trait;
use jeikcode_kernel::tool::{RiskLevel, TaskKind, Tool, ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

use super::bash_runtime::BashRuntimeState;
use super::{err, ok};

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitArgs {
    /// Backward-compatible aliases for old transcripts/callers and
    /// model-hallucinated field spellings; the canonical schema only
    /// advertises `pty_to_user`.
    #[serde(
        default,
        alias = "hand_to_user",
        alias = "handoff_to_user",
        alias = "handoffToUser",
        alias = "handToUser",
        alias = "ptyToUser"
    )]
    pty_to_user: Option<bool>,
    #[serde(default)]
    task_id: Option<String>,
}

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
        "When a background task is running and there is no other independent work to execute, use wait to enter system sleep and wait for automatic task status/completion wake-up."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "pty_to_user": {
                    "type": "boolean",
                    "description": "Whether to change a PTY terminal's input control for this wait; effective only when run_mode=\"pty\". Omitted: keep every active PTY's current input control unchanged. true: hand the target PTY to the user for input (suitable when, in your judgment, the user must personally enter keys/secrets, input cannot be provided through CLI, an interactive script/program requires it, or the user explicitly asks to type it themselves). false: reclaim the target PTY's input control to you."
                },
                "task_id": {
                    "type": "string",
                    "description": "Effective only when run_mode=\"pty\" and pty_to_user is explicitly true or false. Target PTY task ID to hand to the user or reclaim to you. May be omitted when only 1 PTY is active or none is active; required when 2+ PTYs are active."
                }
            },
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

    async fn execute(&self, args: &str, _ctx: &ToolContext) -> ToolResult {
        let parsed: WaitArgs = if args.trim().is_empty() {
            WaitArgs::default()
        } else {
            match serde_json::from_str(args) {
                Ok(parsed) => parsed,
                Err(error) => return err(format!("wait: invalid arguments: {error}")),
            }
        };
        let runtime = self.runtime_state();
        // 缺省 pty_to_user 时保持各终端当前输入归属不变；显式 true/false 走完全对称的单终端省略 / 多终端必传校验。
        if let Some(hand_to_user) = parsed.pty_to_user {
            let pty_tasks: Vec<String> = runtime
                .active_background_tasks()
                .into_iter()
                .filter(|task| task.pty)
                .map(|task| task.task_id)
                .collect();
            let requested_task_id = parsed
                .task_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty());
            let target = if let Some(task_id) = requested_task_id {
                if !pty_tasks.iter().any(|id| id == task_id) {
                    return err(format!(
                        "wait: PTY task `{task_id}` is not active in this session."
                    ));
                }
                Some(task_id.to_string())
            } else {
                match pty_tasks.len() {
                    0 => None,
                    1 => Some(pty_tasks[0].clone()),
                    _ => {
                        let active_ids = pty_tasks.join(", ");
                        return err(format!(
                            "wait: multiple PTY tasks are active ({active_ids}); specify task_id for pty_to_user={hand_to_user}, or omit pty_to_user to keep all PTY input owners unchanged."
                        ));
                    }
                }
            };
            if let Some(target) = target {
                if let Err(error) = super::bash_runtime::set_user_input_takeover_for_runtime(
                    &runtime,
                    &target,
                    hand_to_user,
                ) {
                    return err(format!("wait: {error}"));
                }
            }
        }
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
    use crate::tools::bash_runtime::{
        new_log_rev_channel, new_terminal_channel, LiveBash, LiveTaskPhase,
    };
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
            log_rev_tx: new_log_rev_channel(),
            stdout_log_pending: std::sync::Mutex::new(String::new()),
            stderr_log_pending: std::sync::Mutex::new(String::new()),
        });
        rt.register_live_bash(task);
    }

    #[test]
    fn wait_args_accepts_legacy_and_hallucinated_pty_to_user_aliases() {
        for raw in [
            r#"{"hand_to_user":true}"#,
            r#"{"handoff_to_user":true}"#,
            r#"{"handoffToUser":true}"#,
            r#"{"handToUser":true}"#,
            r#"{"ptyToUser":true}"#,
        ] {
            let parsed: WaitArgs = serde_json::from_str(raw).expect("alias parse ok");
            assert_eq!(
                parsed.pty_to_user,
                Some(true),
                "{raw} must normalize to pty_to_user=true"
            );
        }
        let canonical: WaitArgs =
            serde_json::from_str(r#"{"pty_to_user":true}"#).expect("canonical parse ok");
        assert_eq!(canonical.pty_to_user, Some(true));
        let explicit_false: WaitArgs =
            serde_json::from_str(r#"{"pty_to_user":false}"#).expect("false parse ok");
        assert_eq!(explicit_false.pty_to_user, Some(false));
        let omitted: WaitArgs = serde_json::from_str("{}").expect("omitted parse ok");
        assert_eq!(omitted.pty_to_user, None);
    }

    #[test]
    fn wait_schema_exposes_optional_pty_handoff_fields() {
        let tool = WaitTool::with_runtime_state(Arc::new(BashRuntimeState::new()));
        assert_eq!(tool.name(), "wait");
        let schema = tool.parameters_schema();
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["properties"]["pty_to_user"]["type"], "boolean");
        assert!(schema["properties"]["pty_to_user"].get("default").is_none());
        assert_eq!(schema["properties"]["task_id"]["type"], "string");
        assert_eq!(schema["additionalProperties"], false);
        assert!(tool.suspends_turn_on_success());
        assert!(tool.is_terminal_wave("{}"));
        assert!(!tool.parallel_safe("{}"));
        assert!(tool.description().contains("background task"));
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

    fn spawn_test_pty(id: &str) -> Arc<crate::tools::bash_pty::PtySession> {
        #[cfg(windows)]
        let spec = crate::tools::bash_pty::PtySpawnSpec {
            task_id: id.to_string(),
            program: "cmd.exe".to_string(),
            args: vec!["/Q".to_string()],
            envs: Vec::new(),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            cols: 80,
            rows: 24,
        };
        #[cfg(not(windows))]
        let spec = crate::tools::bash_pty::PtySpawnSpec {
            task_id: id.to_string(),
            program: "sh".to_string(),
            args: Vec::new(),
            envs: Vec::new(),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            cols: 80,
            rows: 24,
        };
        crate::tools::bash_pty::spawn_pty(spec).expect("spawn pty")
    }

    #[tokio::test]
    async fn wait_omitted_keeps_pty_ownership_and_false_reclaims_symmetrically() {
        let rt = Arc::new(BashRuntimeState::new());
        let id_a = format!("job_wait_a_{}", uuid::Uuid::new_v4().simple());
        let id_b = format!("job_wait_b_{}", uuid::Uuid::new_v4().simple());
        seed_task(&rt, &id_a, TaskKind::UserHandoff);
        seed_task(&rt, &id_b, TaskKind::UserHandoff);
        let pty_a = spawn_test_pty(&id_a);
        let pty_b = spawn_test_pty(&id_b);
        pty_a.set_user_input_takeover(true);
        pty_b.set_user_input_takeover(true);

        let tool = WaitTool::with_runtime_state(Arc::clone(&rt));

        // 1) 缺省 pty_to_user：保持所有活跃 PTY 归属不变，绝不误抢用户输入。
        let keep_res = tool.execute("{}", &dummy_ctx()).await;
        assert!(!keep_res.is_error, "{}", keep_res.content);
        assert!(pty_a.user_input_takeover());
        assert!(pty_b.user_input_takeover());

        // 2) 多 PTY 活跃且显式 false 未指定 task_id：报错列出活跃 ID 并提示指定 task_id 或省略 pty_to_user。
        let ambiguous = tool.execute(r#"{"pty_to_user":false}"#, &dummy_ctx()).await;
        assert!(ambiguous.is_error);
        assert!(ambiguous.content.contains("specify task_id"));
        assert!(ambiguous.content.contains("pty_to_user=false"));
        assert!(ambiguous.content.contains("omit pty_to_user"));
        assert!(ambiguous.content.contains(&id_a));
        assert!(ambiguous.content.contains(&id_b));
        assert!(pty_a.user_input_takeover());
        assert!(pty_b.user_input_takeover());

        // 3) 显式 false + 指定 task_id：仅收回目标 PTY，保留另一个 PTY 的用户接管态。
        let only_a = tool
            .execute(
                &serde_json::json!({"pty_to_user": false, "task_id": id_a}).to_string(),
                &dummy_ctx(),
            )
            .await;
        assert!(!only_a.is_error, "{}", only_a.content);
        assert!(!pty_a.user_input_takeover());
        assert!(pty_b.user_input_takeover());
        assert_eq!(
            rt.find_live_bash_by_task_id(&id_a)
                .and_then(|t| t.background_kind()),
            Some(TaskKind::DetachedService)
        );
        assert_eq!(
            rt.find_live_bash_by_task_id(&id_b)
                .and_then(|t| t.background_kind()),
            Some(TaskKind::UserHandoff)
        );

        // 4) 仅剩 1 个活跃 PTY 时，显式 false 可省略 task_id 并自动收回该 PTY。
        pty_a.kill();
        crate::tools::bash_pty::remove(&id_a);
        let single_res = tool.execute(r#"{"pty_to_user":false}"#, &dummy_ctx()).await;
        let b_takeover = pty_b.user_input_takeover();
        let b_kind = rt
            .find_live_bash_by_task_id(&id_b)
            .and_then(|t| t.background_kind());

        pty_b.kill();
        crate::tools::bash_pty::remove(&id_b);

        assert!(!single_res.is_error, "{}", single_res.content);
        assert!(!b_takeover);
        assert_eq!(b_kind, Some(TaskKind::DetachedService));
    }
}
