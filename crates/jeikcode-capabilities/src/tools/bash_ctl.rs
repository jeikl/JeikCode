//! `task_ctl` — model-facing lifecycle control for promoted & detached bash tasks.

use super::bash_runtime::{BashRuntimeState, LiveTaskPhase};
use super::{err, ok};
use async_trait::async_trait;
use jeikcode_kernel::tool::{RiskLevel, TaskKind, Tool, ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::json;
use std::sync::atomic::Ordering;
use std::sync::Arc;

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
}

#[async_trait]
impl Tool for TaskCtlTool {
    fn name(&self) -> &str {
        "task_ctl"
    }

    fn description(&self) -> &str {
        "Manage running background bash tasks: list active tasks, confirm continued background waiting for a promoted task, or stop a stuck/unneeded task by task_id."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["kill", "confirm_promote", "list"],
                    "description": "Control action: 'list' active background tasks, 'confirm_promote' a promoted task to keep waiting in background, or 'kill' a running task by task_id."
                },
                "task_id": {
                    "type": "string",
                    "description": "Target task ID (e.g. job_xxxxxxxx). Required for 'kill' and 'confirm_promote'."
                },
                "reason": {
                    "type": "string",
                    "description": "Optional reason when killing a task (e.g. infinite loop or interactive prompt stall)."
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

    async fn execute(&self, args: &str, _ctx: &ToolContext) -> ToolResult {
        let runtime = self.runtime_state();
        let a: TaskCtlArgs = match serde_json::from_str(args) {
            Ok(a) => a,
            Err(e) => {
                return err(format!(
                    "task_ctl: invalid arguments: {e}. Expected {{\"action\":\"list|confirm_promote|kill\",\"task_id\":\"...\"}}."
                ))
            }
        };

        match a.action.trim().to_ascii_lowercase().as_str() {
            "list" => execute_list(runtime.as_ref()),
            "confirm_promote" => {
                let Some(tid) = a
                    .task_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return err("task_ctl: 'task_id' is required for action='confirm_promote'.");
                };
                execute_confirm_promote(runtime.as_ref(), tid)
            }
            "kill" => {
                let Some(tid) = a
                    .task_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return err("task_ctl: 'task_id' is required for action='kill'.");
                };
                execute_kill(runtime.as_ref(), tid, a.reason.as_deref())
            }
            other => err(format!(
                "task_ctl: unknown action `{other}`. Expected one of: list, confirm_promote, kill."
            )),
        }
    }
}

fn format_kind_label(kind: TaskKind) -> &'static str {
    match kind {
        TaskKind::PromotedForeground => "promoted_foreground",
        TaskKind::DetachedService => "detached_service",
    }
}

fn execute_list(runtime: &BashRuntimeState) -> ToolResult {
    let tasks = runtime.active_background_tasks();
    if tasks.is_empty() {
        return ok("No active background tasks in this session.");
    }
    let mut out = format!("Active background tasks ({}):\n", tasks.len());
    for t in tasks {
        out.push_str(&format!(
            "- task_id={} kind={} pid={} uptime_secs={} hard_limit_secs={} log_path=\"{}\" command=`{}`\n",
            t.task_id,
            format_kind_label(t.kind),
            t.pid,
            t.uptime_secs,
            t.hard_limit_secs,
            t.log_path,
            t.command
        ));
    }
    ok(out.trim_end().to_string())
}

fn execute_confirm_promote(runtime: &BashRuntimeState, task_id: &str) -> ToolResult {
    if let Some(coord) = runtime.coordinator() {
        let _gate = coord.enter_promotion_gate();
        if coord.has_pending_interrupts() || !coord.is_task_running(task_id) {
            return ok(format!(
                "Task [{task_id}] has already completed or is draining output; check incoming system interrupts or active task list."
            ));
        }
        coord.record_api_activity();
    }
    let Some(entry) = runtime.find_live_bash_by_task_id(task_id) else {
        return ok(format!(
            "Task [{task_id}] has already completed or is no longer active; check incoming system interrupts or active task list."
        ));
    };
    if matches!(entry.current_phase(), LiveTaskPhase::DrainingExit) {
        return ok(format!(
            "Task [{task_id}] is already finishing and draining its final output."
        ));
    }
    entry.model_confirmed.store(true, Ordering::SeqCst);
    let log_path = entry.log_path().unwrap_or_default();
    ok(format!(
        "Confirmed background monitoring for task [{task_id}] (pid={}, uptime={}s, hard_limit={}s).\n\
         Stop calling tools when ready to suspend and wait for the completion interrupt, or continue other independent work.\n\
         Log path: {log_path}",
        entry.pid,
        entry.started_at.elapsed().as_secs(),
        entry.hard_limit_secs
    ))
}

fn execute_kill(runtime: &BashRuntimeState, task_id: &str, reason: Option<&str>) -> ToolResult {
    let Some(entry) = runtime.kill_by_task_id(task_id) else {
        return err(format!(
            "task_ctl: no active task found with task_id `{task_id}`. Run task_ctl(action=\"list\") to inspect active tasks."
        ));
    };
    let tail = entry.tail_logs(10).join("\n");
    let log_path = entry.log_path().unwrap_or_default();
    let reason_line = reason
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|r| format!("\nReason: {r}"))
        .unwrap_or_default();
    let tail_section = if tail.is_empty() {
        String::new()
    } else {
        format!("\n\nLatest captured tail:\n{tail}")
    };
    let read_hint = if log_path.is_empty() {
        String::new()
    } else {
        format!(
            "\n\nInspect saved log with `read`: \
             read(path=\"{log_path}\", offset=-50, limit=50) or \
             read(path=\"{log_path}\", keyword=\"error\", upward=10, downward=20)."
        )
    };
    ok(format!(
        "Stop signal sent to task [{task_id}] (pid={}, command=`{}`).{reason_line}\nLog path: {log_path}{tail_section}{read_hint}",
        entry.pid, entry.command
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::bash_runtime::LiveBash;
    use jeikcode_kernel::tool::ProgressSink;
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64};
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
            pid: 4242,
            session_id: "sess-ctl".into(),
            command: "cargo test --workspace".into(),
            phase: std::sync::Mutex::new(LiveTaskPhase::Background(kind)),
            log_path: std::sync::RwLock::new(Some("/tmp/jeikcode-back-sess-ctl-4242.log".into())),
            total_lines_emitted: AtomicU64::new(0),
            last_reported_line: AtomicU64::new(0),
            hard_limit_secs: 3600,
            started_at_ms: 1_700_000_000_000,
            model_confirmed: AtomicBool::new(false),
            user_stopped: AtomicBool::new(false),
            timed_out: AtomicBool::new(false),
            started_at: Instant::now(),
            kill: CancellationToken::new(),
            progress: ProgressSink::noop(),
            ring_buffer: Arc::new(std::sync::Mutex::new(VecDeque::new())),
        });
        task.push_log_line("Compiling demo v0.1.0");
        rt.register_live_bash(Arc::clone(&task));
        task
    }

    #[tokio::test]
    async fn task_ctl_list_confirm_and_kill_roundtrip() {
        let rt = Arc::new(BashRuntimeState::new());
        let task = seed_task(&rt, "job_ctl1", TaskKind::PromotedForeground);
        let tool = TaskCtlTool::with_runtime_state(Arc::clone(&rt));

        let listed = tool.execute(r#"{"action":"list"}"#, &dummy_ctx()).await;
        assert!(!listed.is_error);
        assert!(listed.content.contains("job_ctl1"));
        assert!(listed.content.contains("promoted_foreground"));

        let confirmed = tool
            .execute(
                r#"{"action":"confirm_promote","task_id":"job_ctl1"}"#,
                &dummy_ctx(),
            )
            .await;
        assert!(!confirmed.is_error);
        assert!(task.model_confirmed.load(Ordering::SeqCst));

        let killed = tool
            .execute(
                r#"{"action":"kill","task_id":"job_ctl1","reason":"infinite loop"}"#,
                &dummy_ctx(),
            )
            .await;
        assert!(!killed.is_error);
        assert!(task.kill.is_cancelled());
        assert!(task.user_stopped.load(Ordering::SeqCst));
        assert!(killed.content.contains("keyword=\"error\""));
        assert!(killed.content.contains("offset=-50"));
    }
}
