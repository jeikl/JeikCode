//! `task_ctl` — model-facing lifecycle control for promoted & detached bash tasks.

use super::bash_runtime::{BashRuntimeState, TaskTerminalOutcome};
use super::{err, ok};
use async_trait::async_trait;
use jeikcode_kernel::tool::{RiskLevel, TaskExitReason, TaskKind, Tool, ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Default)]
pub struct TaskCtlTool {
    runtime: Option<Arc<BashRuntimeState>>,
}

#[allow(non_upper_case_globals)]
pub const TaskCtlTool: TaskCtlTool = TaskCtlTool { runtime: None };

impl TaskCtlTool {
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskCtlArgs {
    action: String,
    #[serde(default)]
    task_id: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    data: Option<String>,
}

#[async_trait]
impl Tool for TaskCtlTool {
    fn name(&self) -> &str {
        "task_ctl"
    }

    fn description(&self) -> &str {
        "Manage running background bash tasks: 'list' active tasks, 'kill' stops a background task, and 'write_stdin' sends input directly to a persistent PTY task (pty=true)."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["list", "kill", "write_stdin"],
                    "description": "'list', 'kill', or 'write_stdin' (send input directly to a persistent PTY task; automatically returns input control to you)."
                },
                "task_id": {
                    "type": "string",
                    "description": "Target task ID. Required except for 'list'."
                },
                "reason": {
                    "type": "string",
                    "description": "Optional reason for stopping a task."
                },
                "data": {
                    "type": "string",
                    "description": "Text to send to a persistent PTY task; newline is translated to Enter (\\r)."
                }
            },
            "required": ["action"]
        })
    }

    fn risk(&self, _args: &str) -> RiskLevel {
        RiskLevel::Safe
    }

    fn parallel_safe(&self, _args: &str) -> bool {
        true
    }

    async fn execute(&self, args: &str, ctx: &ToolContext) -> ToolResult {
        let runtime = self.runtime_state();
        let a: TaskCtlArgs = match serde_json::from_str(args) {
            Ok(a) => a,
            Err(e) => {
                return err(format!(
                    "task_ctl: invalid arguments: {e}. Expected {{\"action\":\"list|kill|write_stdin\",\"task_id\":\"...\"}}."
                ))
            }
        };

        match a.action.trim().to_ascii_lowercase().as_str() {
            "list" => execute_list(runtime.as_ref()),
            "kill" => {
                let Some(tid) = a
                    .task_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return err("task_ctl: 'task_id' is required for action='kill'.");
                };
                execute_kill(runtime.as_ref(), tid, a.reason.as_deref(), ctx).await
            }
            "write_stdin" => {
                let Some(tid) = a
                    .task_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return err("task_ctl: 'task_id' is required for action='write_stdin'.");
                };
                let Some(data) = a.data.as_deref() else {
                    return err("task_ctl: 'data' is required for action='write_stdin'.");
                };
                execute_write_stdin(runtime.as_ref(), tid, data).await
            }
            other => err(format!(
                "task_ctl: unknown action `{other}`. Expected one of: list, kill, write_stdin."
            )),
        }
    }
}

fn format_kind_label(kind: TaskKind) -> &'static str {
    match kind {
        TaskKind::PromotedForeground => "promoted_foreground",
        TaskKind::DetachedService => "detached_service",
        TaskKind::UserHandoff => "user_handoff",
    }
}

const LIST_COMMAND_MAX_CHARS: usize = 120;

fn format_list_command_preview(command: &str) -> String {
    let single_line = command.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single_line.chars();
    let preview: String = chars.by_ref().take(LIST_COMMAND_MAX_CHARS).collect();
    if chars.next().is_some() {
        format!("{preview}…")
    } else {
        preview
    }
}

fn execute_list(runtime: &BashRuntimeState) -> ToolResult {
    let tasks = runtime.active_background_tasks();
    if tasks.is_empty() {
        return ok("No active background tasks in this session.");
    }
    let mut out = format!("Active background tasks ({}):\n", tasks.len());
    for t in tasks {
        let pty = if crate::tools::bash_pty::lookup(&t.task_id).is_some() {
            " pty=true"
        } else {
            ""
        };
        let owner = t
            .input_owner
            .as_deref()
            .unwrap_or(if t.kind == TaskKind::UserHandoff {
                "user"
            } else {
                "agent"
            });
        let waitable =
            if matches!(t.kind, TaskKind::PromotedForeground | TaskKind::UserHandoff) || t.pty {
                "yes"
            } else {
                "no"
            };
        out.push_str(&format!(
            "- task_id={} kind={} owner={} waitable={} pid={} uptime_secs={} log_path=\"{}\"{} command=`{}`\n",
            t.task_id,
            format_kind_label(t.kind),
            owner,
            waitable,
            t.pid,
            t.uptime_secs,
            t.log_path,
            pty,
            format_list_command_preview(&t.command)
        ));
    }
    ok(out.trim_end().to_string())
}

/// 等待正常退出确认的窗口（实测停止耗时 ~0.1s；覆盖 monitor 的 500ms wait 起点）。
const STOP_CONFIRM_WAIT: Duration = Duration::from_millis(1500);
/// 超时触发内核级强杀后的额外确认窗口（覆盖 `drain_pipes` 2s 硬超时的尾部）。
const FORCE_KILL_CONFIRM_WAIT: Duration = Duration::from_millis(1200);

async fn execute_kill(
    runtime: &BashRuntimeState,
    task_id: &str,
    _reason: Option<&str>,
    ctx: &ToolContext,
) -> ToolResult {
    let Some(entry) = runtime.kill_by_task_id(task_id) else {
        return err(format!(
            "task_ctl: no active task found with task_id `{task_id}`. Run task_ctl(action=\"list\") to inspect active tasks."
        ));
    };
    let mut terminal_rx = entry.subscribe_terminal();
    if let Some(outcome) = wait_for_terminal(&mut terminal_rx, STOP_CONFIRM_WAIT, &ctx.cancel).await
    {
        return ok(format_stopped(task_id, &outcome.reason));
    }
    // 超时兜底：仅当真实存活时才做 OS 级强杀，避免对已退出但仍在排管道的任务误操作。
    if runtime.task_is_alive(task_id) {
        runtime.force_kill_task(task_id);
    }
    if let Some(outcome) =
        wait_for_terminal(&mut terminal_rx, FORCE_KILL_CONFIRM_WAIT, &ctx.cancel).await
    {
        return ok(format_stopped(task_id, &outcome.reason));
    }
    ok(format!(
        "Task [{task_id}] stop signal sent; exit not confirmed."
    ))
}

fn pty_task_or_error(task_id: &str) -> Result<Arc<crate::tools::bash_pty::PtySession>, ToolResult> {
    crate::tools::bash_pty::lookup(task_id).ok_or_else(|| {
        err(format!(
            "task_ctl: task `{task_id}` is not a persistent PTY task. Only tasks started with run_mode=\"pty\" support write_stdin."
        ))
    })
}

async fn execute_write_stdin(runtime: &BashRuntimeState, task_id: &str, data: &str) -> ToolResult {
    let session = match pty_task_or_error(task_id) {
        Ok(session) => session,
        Err(result) => return result,
    };
    let was_user_owned = session.user_input_takeover()
        || runtime
            .find_live_bash_by_task_id(task_id)
            .and_then(|live| live.background_kind())
            == Some(TaskKind::UserHandoff);
    // 允许 Agent 直接写入用户接管中的 PTY，写入成功后自动将输入控制权交回 Agent。
    if let Err(error) = session.write_stdin(data) {
        return err(format!("task_ctl: {error}"));
    }
    if was_user_owned {
        let _ = super::bash_runtime::set_user_input_takeover_for_runtime(runtime, task_id, false);
    }
    if let Some(coord) = runtime.coordinator() {
        coord.note_pty_activity(task_id);
    }
    let normalized_len = data.replace("\r\n", "\r").replace('\n', "\r").len();
    if was_user_owned {
        ok(format!(
            "Input sent to PTY task [{task_id}] ({normalized_len} bytes); input control has been returned to you."
        ))
    } else {
        ok(format!(
            "Input sent to PTY task [{task_id}] ({normalized_len} bytes)."
        ))
    }
}

fn format_stopped(task_id: &str, reason: &TaskExitReason) -> String {
    match reason {
        TaskExitReason::AgentStop => format!("Task [{task_id}] stopped."),
        TaskExitReason::InternalUserStop => format!("Task [{task_id}] stopped by user."),
        TaskExitReason::NormalExit { code } => {
            format!("Task [{task_id}] already exited (exit code {code}).")
        }
        TaskExitReason::CommandErrorExit { code } => {
            format!("Task [{task_id}] already exited with error (exit code {code}).")
        }
        TaskExitReason::HardTimeout => {
            format!("Task [{task_id}] already stopped (hard timeout).")
        }
        TaskExitReason::ExternalKillOrSignal { .. } => {
            format!("Task [{task_id}] already terminated externally.")
        }
    }
}

async fn wait_for_terminal(
    rx: &mut tokio::sync::watch::Receiver<Option<TaskTerminalOutcome>>,
    wait: Duration,
    cancel: &tokio_util::sync::CancellationToken,
) -> Option<TaskTerminalOutcome> {
    if let Some(outcome) = rx.borrow().clone() {
        return Some(outcome);
    }
    let _ = tokio::time::timeout(wait, async {
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                changed = rx.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    if rx.borrow().is_some() {
                        return;
                    }
                }
            }
        }
    })
    .await;
    rx.borrow().clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::bash_runtime::{
        new_log_rev_channel, new_terminal_channel, LiveBash, LiveTaskPhase, StopOrigin,
    };
    use jeikcode_kernel::tool::ProgressSink;
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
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

    fn seed_task(rt: &BashRuntimeState, task_id: &str, kind: TaskKind) -> Arc<LiveBash> {
        let task = Arc::new(LiveBash {
            task_id: task_id.into(),
            // 测试用假任务不绑定真实 PID，避免强杀兜底误触宿主进程。
            pid: 0,
            session_id: "sess-ctl".into(),
            command: "cargo test --workspace".into(),
            phase: std::sync::Mutex::new(LiveTaskPhase::Background(kind)),
            log_path: std::sync::RwLock::new(Some("/tmp/jeikcode-back-sess-ctl-4242.log".into())),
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
        task.push_log_line("Compiling demo v0.1.0");
        rt.register_live_bash(Arc::clone(&task));
        task
    }

    #[tokio::test]
    async fn task_ctl_allows_killing_user_handoff_task() {
        let rt = Arc::new(BashRuntimeState::new());
        let task = seed_task(&rt, "job_handoff", TaskKind::UserHandoff);
        let tool = TaskCtlTool::with_runtime_state(Arc::clone(&rt));
        let task_for_kill = Arc::clone(&task);
        tokio::spawn(async move {
            task_for_kill.kill.cancelled().await;
            task_for_kill.publish_terminal(TaskExitReason::AgentStop, 1);
        });
        let killed = tool
            .execute(r#"{"action":"kill","task_id":"job_handoff"}"#, &dummy_ctx())
            .await;
        assert!(!killed.is_error, "{}", killed.content);
        assert!(task.kill.is_cancelled());
    }

    #[tokio::test]
    async fn task_ctl_list_and_kill_roundtrip() {
        let rt = Arc::new(BashRuntimeState::new());
        let task = seed_task(&rt, "job_ctl1", TaskKind::PromotedForeground);
        let tool = TaskCtlTool::with_runtime_state(Arc::clone(&rt));

        let listed = tool.execute(r#"{"action":"list"}"#, &dummy_ctx()).await;
        assert!(!listed.is_error);
        assert!(listed.content.contains("job_ctl1"));
        assert!(listed.content.contains("promoted_foreground"));
        assert!(listed.content.contains("owner=agent"));
        assert!(listed.content.contains("waitable=yes"));

        // confirm_promote 已移除，旧参数应返回明确错误
        let legacy = tool
            .execute(
                r#"{"action":"confirm_promote","task_id":"job_ctl1"}"#,
                &dummy_ctx(),
            )
            .await;
        assert!(legacy.is_error);
        assert!(legacy.content.contains("unknown action"));

        let task_for_kill = Arc::clone(&task);
        tokio::spawn(async move {
            task_for_kill.kill.cancelled().await;
            task_for_kill.publish_terminal(TaskExitReason::AgentStop, 1);
        });
        let killed = tool
            .execute(
                r#"{"action":"kill","task_id":"job_ctl1","reason":"infinite loop"}"#,
                &dummy_ctx(),
            )
            .await;
        assert!(!killed.is_error);
        assert_eq!(killed.content, "Task [job_ctl1] stopped.");
        assert!(task.kill.is_cancelled());
        assert_eq!(task.stop_origin(), Some(StopOrigin::Agent));
    }

    #[tokio::test]
    async fn task_ctl_kill_preserves_first_stop_origin() {
        let rt = Arc::new(BashRuntimeState::new());
        let task = seed_task(&rt, "job_ctl2", TaskKind::DetachedService);
        let tool = TaskCtlTool::with_runtime_state(Arc::clone(&rt));
        assert_eq!(task.claim_stop_origin(StopOrigin::User), StopOrigin::User);
        let task_for_kill = Arc::clone(&task);
        tokio::spawn(async move {
            task_for_kill.kill.cancelled().await;
            task_for_kill.publish_terminal(TaskExitReason::InternalUserStop, 2);
        });
        let killed = tool
            .execute(r#"{"action":"kill","task_id":"job_ctl2"}"#, &dummy_ctx())
            .await;
        assert!(!killed.is_error);
        assert_eq!(killed.content, "Task [job_ctl2] stopped by user.");
        assert_eq!(task.stop_origin(), Some(StopOrigin::User));
    }

    #[tokio::test]
    async fn task_ctl_rejects_removed_wait_action_and_yield_timeout() {
        let rt = Arc::new(BashRuntimeState::new());
        seed_task(&rt, "job_promoted_wait", TaskKind::PromotedForeground);
        let tool = TaskCtlTool::with_runtime_state(Arc::clone(&rt));

        let removed = tool
            .execute(
                r#"{"action":"wait","task_id":"job_promoted_wait"}"#,
                &dummy_ctx(),
            )
            .await;
        assert!(removed.is_error);
        assert!(removed.content.contains("unknown action"));
        assert!(removed.content.contains("write_stdin"));

        let schema = tool.parameters_schema();
        let actions = schema["properties"]["action"]["enum"]
            .as_array()
            .expect("action enum");
        assert!(!actions.iter().any(|v| v == "wait" || v == "output"));
        assert!(schema["properties"].get("yield_time_ms").is_none());
        assert!(schema["properties"].get("since").is_none());
        assert!(schema["properties"].get("max_bytes").is_none());

        for legacy in [
            r#"{"action":"list","yield_time_ms":30000}"#,
            r#"{"action":"output","task_id":"job_promoted_wait"}"#,
            r#"{"action":"write_stdin","task_id":"job_promoted_wait","data":"hi\n","since":0}"#,
            r#"{"action":"write_stdin","task_id":"job_promoted_wait","data":"hi\n","max_bytes":1024}"#,
        ] {
            let rejected = tool.execute(legacy, &dummy_ctx()).await;
            assert!(rejected.is_error, "legacy args must be rejected: {legacy}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn task_ctl_kill_reports_unconfirmed_after_bounded_wait() {
        let rt = Arc::new(BashRuntimeState::new());
        // 无 monitor 发布终态：验证超时返回不谎报已停止。
        let _task = seed_task(&rt, "job_ctl_timeout", TaskKind::DetachedService);
        let tool = TaskCtlTool::with_runtime_state(Arc::clone(&rt));
        let killed = tool
            .execute(
                r#"{"action":"kill","task_id":"job_ctl_timeout"}"#,
                &dummy_ctx(),
            )
            .await;
        assert!(!killed.is_error);
        assert_eq!(
            killed.content,
            "Task [job_ctl_timeout] stop signal sent; exit not confirmed."
        );
    }

    #[tokio::test]
    async fn task_ctl_write_stdin_reclaims_user_owned_pty_to_agent() {
        let rt = Arc::new(BashRuntimeState::new());
        let id = format!("job_reclaim_{}", uuid::Uuid::new_v4().simple());
        let live = seed_task(&rt, &id, TaskKind::UserHandoff);
        #[cfg(windows)]
        let spec = crate::tools::bash_pty::PtySpawnSpec {
            task_id: id.clone(),
            program: "cmd.exe".to_string(),
            args: vec!["/Q".to_string()],
            envs: Vec::new(),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            cols: 80,
            rows: 24,
        };
        #[cfg(not(windows))]
        let spec = crate::tools::bash_pty::PtySpawnSpec {
            task_id: id.clone(),
            program: "sh".to_string(),
            args: Vec::new(),
            envs: Vec::new(),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            cols: 80,
            rows: 24,
        };
        let session = crate::tools::bash_pty::spawn_pty(spec).expect("spawn pty");
        let (_, epoch_before) = session.set_user_input_takeover(true);
        let rev_before = live.current_log_rev();
        let tool = TaskCtlTool::with_runtime_state(Arc::clone(&rt));

        let res = tool
            .execute(
                &serde_json::json!({
                    "action": "write_stdin",
                    "task_id": id,
                    "data": "echo reclaimed\n"
                })
                .to_string(),
                &dummy_ctx(),
            )
            .await;

        let list = tool.execute(r#"{"action":"list"}"#, &dummy_ctx()).await;

        session.kill();
        crate::tools::bash_pty::remove(&id);

        assert!(
            !res.is_error,
            "write_stdin should succeed: {:?}",
            res.content
        );
        assert!(
            res.content
                .contains("input control has been returned to you"),
            "unexpected result: {:?}",
            res.content
        );
        assert!(!session.user_input_takeover());
        assert!(session.owner_epoch() > epoch_before);
        assert_eq!(live.background_kind(), Some(TaskKind::DetachedService));
        assert!(live.current_log_rev() > rev_before);
        assert!(
            list.content.contains("owner=agent"),
            "list={:?}",
            list.content
        );
    }

    #[test]
    fn list_command_preview_collapses_and_truncates() {
        assert_eq!(
            format_list_command_preview("npm run dev -- --host 127.0.0.1"),
            "npm run dev -- --host 127.0.0.1"
        );
        assert_eq!(
            format_list_command_preview("python - <<'PY'\nprint('hi')\nPY"),
            "python - <<'PY' print('hi') PY"
        );
        let long = "命令".repeat(80);
        let truncated = format_list_command_preview(&long);
        assert_eq!(truncated.chars().count(), LIST_COMMAND_MAX_CHARS + 1);
        assert!(truncated.ends_with('…'));
    }
}
