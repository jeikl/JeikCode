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
struct TaskCtlArgs {
    action: String,
    #[serde(default)]
    task_id: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    data: Option<String>,
    #[serde(default)]
    since: Option<u64>,
    #[serde(default)]
    max_bytes: Option<usize>,
    #[serde(default)]
    yield_time_ms: Option<u64>,
}

#[async_trait]
impl Tool for TaskCtlTool {
    fn name(&self) -> &str {
        "task_ctl"
    }

    fn description(&self) -> &str {
        "Manage running background bash tasks: 'list' active tasks, 'kill' an agent-owned task; 'write_stdin' and 'output' require persistent PTY tasks (pty=true); 'wait' waits for PTY output/exit or bounded completion for non-PTY promoted_foreground/user_handoff tasks."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["list", "kill", "write_stdin", "output", "wait"],
                    "description": "'list', 'kill', 'write_stdin' (PTY input), 'output' (incremental PTY output), or 'wait' (PTY output/exit, or bounded completion wait for non-PTY waitable tasks)."
                },
                "task_id": {
                    "type": "string",
                    "description": "Target task ID (e.g. job_xxxxxxxx). Required except for 'list'."
                },
                "reason": {
                    "type": "string",
                    "description": "Optional reason for killing."
                },
                "data": {
                    "type": "string",
                    "description": "Text to send to a persistent PTY task; newline is translated to Enter (\\r)."
                },
                "since": {
                    "type": "integer",
                    "description": "Output byte cursor from a previous response. For write_stdin/wait, omitting starts at the current end; for output, omitting reads from the retained buffer start."
                },
                "max_bytes": {
                    "type": "integer",
                    "description": "Maximum bytes of PTY output to return (default 65536)."
                },
                "yield_time_ms": {
                    "type": "integer",
                    "description": "Wait up to this many milliseconds for new PTY output or exit (or task completion for non-PTY wait) before returning."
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
                    "task_ctl: invalid arguments: {e}. Expected {{\"action\":\"list|kill|write_stdin|output|wait\",\"task_id\":\"...\"}}."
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
                execute_write_stdin(
                    tid,
                    data,
                    a.since,
                    a.max_bytes,
                    a.yield_time_ms,
                )
                .await
            }
            "output" => {
                let Some(tid) = a
                    .task_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return err("task_ctl: 'task_id' is required for action='output'.");
                };
                execute_output(tid, a.since, a.max_bytes, a.yield_time_ms).await
            }
            "wait" => {
                let Some(tid) = a
                    .task_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return err("task_ctl: 'task_id' is required for action='wait'.");
                };
                execute_wait(
                    runtime.as_ref(),
                    tid,
                    a.since,
                    a.max_bytes,
                    a.yield_time_ms,
                    &ctx.cancel,
                )
                .await
            }
            other => err(format!(
                "task_ctl: unknown action `{other}`. Expected one of: list, kill, write_stdin, output, wait."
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
        let owner = if t.kind == TaskKind::UserHandoff {
            "user"
        } else {
            "agent"
        };
        let waitable = if matches!(t.kind, TaskKind::PromotedForeground | TaskKind::UserHandoff) {
            "yes"
        } else {
            "no"
        };
        out.push_str(&format!(
            "- task_id={} kind={} owner={} waitable={} pid={} uptime_secs={} hard_limit_secs={} log_path=\"{}\"{} command=`{}`\n",
            t.task_id,
            format_kind_label(t.kind),
            owner,
            waitable,
            t.pid,
            t.uptime_secs,
            t.hard_limit_secs,
            t.log_path,
            pty,
            t.command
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
    if runtime
        .active_background_tasks()
        .iter()
        .any(|t| t.task_id == task_id && t.kind == TaskKind::UserHandoff)
    {
        return err(format!(
            "task_ctl: task `{task_id}` is owned by the user; agent kill is disabled."
        ));
    }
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
            "task_ctl: task `{task_id}` is not a persistent PTY task. Only tasks started with pty=true support write_stdin/output."
        ))
    })
}

fn render_pty_slice(
    task_id: &str,
    session: &crate::tools::bash_pty::PtySession,
    slice: crate::tools::bash_pty::PtyOutputSlice,
) -> String {
    let status = match session.exit_state() {
        crate::tools::bash_pty::PtyExitState::Running => "running".to_string(),
        crate::tools::bash_pty::PtyExitState::Exited { code: Some(code) } => {
            format!("exited (exit code {code})")
        }
        crate::tools::bash_pty::PtyExitState::Exited { code: None } => {
            "exited (exit code unknown)".to_string()
        }
    };
    let mut out = format!(
        "Task [{task_id}] status={status} cursor={} start={} reset={}\n",
        slice.cursor, slice.start_offset, slice.reset
    );
    if slice.data.is_empty() {
        out.push_str("(no new output)");
    } else {
        out.push_str("Output:\n");
        out.push_str(&slice.data);
    }
    out
}

async fn execute_write_stdin(
    task_id: &str,
    data: &str,
    since: Option<u64>,
    max_bytes: Option<usize>,
    yield_time_ms: Option<u64>,
) -> ToolResult {
    let session = match pty_task_or_error(task_id) {
        Ok(session) => session,
        Err(result) => return result,
    };
    let start = since.unwrap_or_else(|| session.output_end_offset());
    if let Err(error) = session.write_stdin_agent(data) {
        return err(format!("task_ctl: {error}"));
    }
    let wait_ms = yield_time_ms.unwrap_or(250).min(30_000);
    if wait_ms > 0 {
        // PTY echo often arrives before the command's response. Wait for output
        // to go quiet (or for exit/timeout) so one write_stdin sees the full response.
        let deadline = std::time::Instant::now() + Duration::from_millis(wait_ms);
        let mut last_end = session.output_end_offset();
        let mut quiet_since = std::time::Instant::now();
        loop {
            let now = std::time::Instant::now();
            if now >= deadline {
                break;
            }
            let end = session.output_end_offset();
            if end != last_end {
                last_end = end;
                quiet_since = now;
            }
            if end > start && quiet_since.elapsed() >= Duration::from_millis(120) {
                break;
            }
            if !matches!(
                session.exit_state(),
                crate::tools::bash_pty::PtyExitState::Running
            ) && quiet_since.elapsed() >= Duration::from_millis(40)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    let slice = session.output_since(Some(start), max_bytes.unwrap_or(65_536).clamp(1, 262_144));
    ok(render_pty_slice(task_id, &session, slice))
}

async fn execute_output(
    task_id: &str,
    since: Option<u64>,
    max_bytes: Option<usize>,
    yield_time_ms: Option<u64>,
) -> ToolResult {
    let session = match pty_task_or_error(task_id) {
        Ok(session) => session,
        Err(result) => return result,
    };
    let start = since.unwrap_or(session.output_since(None, 0).start_offset);
    let wait_ms = yield_time_ms.unwrap_or(0).min(30_000);
    if wait_ms > 0 && session.output_end_offset() <= start {
        session.wait_for_update(start, wait_ms).await;
    }
    let slice = session.output_since(Some(start), max_bytes.unwrap_or(65_536).clamp(1, 262_144));
    ok(render_pty_slice(task_id, &session, slice))
}

async fn execute_wait(
    runtime: &BashRuntimeState,
    task_id: &str,
    since: Option<u64>,
    max_bytes: Option<usize>,
    yield_time_ms: Option<u64>,
    cancel: &tokio_util::sync::CancellationToken,
) -> ToolResult {
    let wait_ms = yield_time_ms.unwrap_or(5_000).min(60_000);
    if let Some(session) = crate::tools::bash_pty::lookup(task_id) {
        let start = since.unwrap_or_else(|| session.output_end_offset());
        let deadline = std::time::Instant::now() + Duration::from_millis(wait_ms);
        loop {
            if !matches!(
                session.exit_state(),
                crate::tools::bash_pty::PtyExitState::Running
            ) || session.output_end_offset() > start
            {
                break;
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            let step = remaining.as_millis().min(200) as u64;
            session.wait_for_update(start, step.max(1)).await;
        }
        let slice =
            session.output_since(Some(start), max_bytes.unwrap_or(65_536).clamp(1, 262_144));
        return ok(render_pty_slice(task_id, &session, slice));
    }
    let Some(entry) = runtime.find_live_bash_by_task_id(task_id) else {
        return err(format!(
            "task_ctl: no active task found with task_id `{task_id}`. Run task_ctl(action=\"list\") to inspect active tasks."
        ));
    };
    match entry.background_kind() {
        Some(TaskKind::PromotedForeground | TaskKind::UserHandoff) => {}
        Some(TaskKind::DetachedService) => {
            return err(format!(
                "task_ctl: task `{task_id}` is a detached service and is not waitable; only promoted_foreground and user_handoff tasks support wait."
            ));
        }
        None => return err(format!("task_ctl: task `{task_id}` is not in background.")),
    }
    let mut terminal_rx = entry.subscribe_terminal();
    if let Some(outcome) =
        wait_for_terminal(&mut terminal_rx, Duration::from_millis(wait_ms), cancel).await
    {
        return ok(format_stopped(task_id, &outcome.reason));
    }
    let log_path = entry.log_path().unwrap_or_default();
    ok(format!(
        "Task [{task_id}] is still running after waiting {wait_ms}ms (log: {log_path}). Use the wait tool when no other independent work remains, or inspect the log."
    ))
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
    use crate::tools::bash_runtime::{new_terminal_channel, LiveBash, LiveTaskPhase, StopOrigin};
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
            stdout_log_pending: std::sync::Mutex::new(String::new()),
            stderr_log_pending: std::sync::Mutex::new(String::new()),
        });
        task.push_log_line("Compiling demo v0.1.0");
        rt.register_live_bash(Arc::clone(&task));
        task
    }

    #[tokio::test]
    async fn task_ctl_refuses_killing_user_handoff_task() {
        let rt = Arc::new(BashRuntimeState::new());
        let task = seed_task(&rt, "job_handoff", TaskKind::UserHandoff);
        let tool = TaskCtlTool::with_runtime_state(Arc::clone(&rt));
        let killed = tool
            .execute(r#"{"action":"kill","task_id":"job_handoff"}"#, &dummy_ctx())
            .await;
        assert!(killed.is_error, "agent kill must be refused");
        assert!(killed.content.contains("owned by the user"));
        assert!(!task.kill.is_cancelled());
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
    async fn task_ctl_wait_supports_non_pty_waitable_tasks() {
        let rt = Arc::new(BashRuntimeState::new());
        let promoted = seed_task(&rt, "job_promoted_wait", TaskKind::PromotedForeground);
        let handoff = seed_task(&rt, "job_handoff_wait", TaskKind::UserHandoff);
        let _detached = seed_task(&rt, "job_service_wait", TaskKind::DetachedService);
        let tool = TaskCtlTool::with_runtime_state(Arc::clone(&rt));

        let running = tool
            .execute(
                r#"{"action":"wait","task_id":"job_promoted_wait","yield_time_ms":0}"#,
                &dummy_ctx(),
            )
            .await;
        assert!(!running.is_error, "{}", running.content);
        assert!(
            running.content.contains("still running"),
            "{}",
            running.content
        );

        promoted.publish_terminal(TaskExitReason::NormalExit { code: 0 }, 2);
        let done = tool
            .execute(
                r#"{"action":"wait","task_id":"job_promoted_wait","yield_time_ms":1000}"#,
                &dummy_ctx(),
            )
            .await;
        assert!(!done.is_error, "{}", done.content);
        assert!(done.content.contains("exit code 0"), "{}", done.content);

        handoff.publish_terminal(TaskExitReason::InternalUserStop, 3);
        let handoff_done = tool
            .execute(
                r#"{"action":"wait","task_id":"job_handoff_wait","yield_time_ms":1000}"#,
                &dummy_ctx(),
            )
            .await;
        assert!(!handoff_done.is_error, "{}", handoff_done.content);
        assert!(
            handoff_done.content.contains("stopped by user"),
            "{}",
            handoff_done.content
        );

        let detached = tool
            .execute(
                r#"{"action":"wait","task_id":"job_service_wait","yield_time_ms":0}"#,
                &dummy_ctx(),
            )
            .await;
        assert!(detached.is_error);
        assert!(detached.content.contains("not waitable"));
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
}
