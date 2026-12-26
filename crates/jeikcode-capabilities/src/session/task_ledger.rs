//! 会话级后台任务持久化账本（`<session_id>.tasks.json`）。
//!
//! 职责边界：
//! - 单一会话文件写锁保护写入（读旧表 → 内存更新 → 写 `.tmp` → `flush` + `sync_all` → 原子覆盖），并发读无锁；
//! - 记录活跃 `running_tasks`（含 `daemon_boot_id`）与待跨轮闭合 `pending_closure`；
//! - `reconcile_daemon_restart` 按 `daemon_boot_id != current_boot_id` 确定性将历史遗留任务转入 `pending_closure`
//!   （标记 `CloseReason::DaemonRestarted` 并摘取遗留日志尾行），不做跨重启进程接管。

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use jeikcode_kernel::task_coordinator::{format_duration_compact, InterruptEvent, SystemEventKind};
use jeikcode_kernel::tool::TaskKind;
use serde::{Deserialize, Serialize};

use super::manager::{SessionManager, SessionResult, SessionStoreError};
use super::now_ms;

/// 单条已闭合任务的尾部日志最大保留字节数（UTF-8 安全截断）。
pub const MAX_CLOSED_TAIL_BYTES: usize = 2048;
/// 单会话 `pending_closure` FIFO 上限，超额后淘汰最早条目并累计折叠计数。
pub const MAX_PENDING_CLOSURES: usize = 16;
/// 单会话历史任务日志索引上限，供任务完成退出后仍按绑定路径定位日志（不随 `running_tasks` 清理而丢失）。
pub const MAX_PERSISTED_TASK_LOGS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CloseReason {
    UserStopTurn,
    ClientDisconnected,
    DetachedExited {
        exit_code: Option<i32>,
    },
    HardTimeout,
    Killed,
    /// Agent 通过 `task_ctl` 主动停止：回放时不生成系统事件/卡片。
    AgentStopped,
    DaemonRestarted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedRunningTask {
    pub daemon_boot_id: String,
    pub task_id: String,
    pub kind: TaskKind,
    pub command: String,
    pub pid: u32,
    pub log_path: String,
    pub started_at_ms: u64,
    pub hard_limit_secs: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosedTaskRecord {
    pub task_id: String,
    pub kind: TaskKind,
    pub command: String,
    pub close_reason: CloseReason,
    pub duration_secs: u64,
    pub log_path: String,
    pub incremental_tail: String,
    pub closed_at_ms: u64,
    #[serde(default)]
    pub pty: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_owner: Option<String>,
    #[serde(default)]
    pub input_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedTaskLogRef {
    pub task_id: String,
    pub log_path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTaskLedger {
    #[serde(default)]
    pub running_tasks: Vec<PersistedRunningTask>,
    #[serde(default)]
    pub pending_closure: Vec<ClosedTaskRecord>,
    #[serde(default)]
    pub dropped_closure_count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub task_logs: Vec<PersistedTaskLogRef>,
}

fn ledger_write_locks() -> &'static Mutex<HashMap<PathBuf, Arc<Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_for_ledger_path(path: &Path) -> Arc<Mutex<()>> {
    let mut map = ledger_write_locks()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    Arc::clone(
        map.entry(path.to_path_buf())
            .or_insert_with(|| Arc::new(Mutex::new(()))),
    )
}

fn map_io(path: &Path, err: io::Error) -> SessionStoreError {
    SessionStoreError::Io {
        path: path.to_path_buf(),
        source: err,
    }
}

/// 在 UTF-8 字符边界安全截取末尾至多 `max_bytes` 字节。
pub fn truncate_tail_utf8(raw: &str, max_bytes: usize) -> String {
    if raw.len() <= max_bytes {
        return raw.to_string();
    }
    let mut start = raw.len().saturating_sub(max_bytes);
    while start < raw.len() && !raw.is_char_boundary(start) {
        start += 1;
    }
    raw[start..].to_string()
}

/// 从磁盘日志文件读取末尾最多 `max_bytes` 字节（最多取最后若干非空尾行）。
pub fn read_log_tail_bounded(log_path: &str, max_bytes: usize) -> String {
    let trimmed = log_path.trim();
    if trimmed.is_empty() || trimmed == "-" {
        return String::new();
    }
    let Ok(mut file) = File::open(trimmed) else {
        return String::new();
    };
    let Ok(meta) = file.metadata() else {
        return String::new();
    };
    let len = meta.len();
    let window = (max_bytes as u64).saturating_mul(2).max(4096);
    if len > window {
        let _ = file.seek(SeekFrom::Start(len - window));
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let lossy = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = lossy.lines().collect();
    if lines.len() > 16 {
        lines = lines.split_off(lines.len() - 16);
    }
    truncate_tail_utf8(&lines.join("\n"), max_bytes)
}

/// 分页读取日志文件指定行区间，返回 `(lines, total_lines, next_after_line)`。
///
/// Progress bars (curl/pipe output) rewrite the same line with lone `\r`
/// without emitting `\n`. Treat lone `\r` as a line boundary too (while CRLF
/// counts as one break) so each progress update becomes a new incrementally
/// fetchable line instead of mutating an already-consumed line forever.
/// Streaming log page: `lines` contains only complete lines (so `next_after_line`
/// never advances past an in-progress prompt/line), while `trailing_line` carries
/// the live unterminated line at EOF when the caller has reached the tail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogPage {
    pub lines: Vec<String>,
    pub total_lines: u64,
    pub next_after_line: u64,
    pub trailing_line: Option<String>,
}

fn scan_log_page(
    log_path: &str,
    after_line: u64,
    limit: usize,
    separate_trailing: bool,
) -> LogPage {
    let trimmed = log_path.trim();
    if trimmed.is_empty() || trimmed == "-" {
        return LogPage {
            lines: Vec::new(),
            total_lines: 0,
            next_after_line: 0,
            trailing_line: None,
        };
    }
    let Ok(bytes) = fs::read(trimmed) else {
        return LogPage {
            lines: Vec::new(),
            total_lines: 0,
            next_after_line: 0,
            trailing_line: None,
        };
    };
    let text = String::from_utf8_lossy(&bytes);
    let cap = limit.clamp(1, 2000);
    let mut out = Vec::new();
    let mut complete_total = 0u64;
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    let mut emit = |line: String| {
        complete_total = complete_total.saturating_add(1);
        if complete_total > after_line && out.len() < cap {
            out.push(line);
        }
    };
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                    emit(std::mem::take(&mut cur));
                } else if !cur.is_empty() {
                    // Lone CR is an in-place progress rewrite. It creates a new
                    // fetchable line only when it follows visible content; a
                    // bare CR right after LF just positions the cursor.
                    emit(std::mem::take(&mut cur));
                }
            }
            '\n' => emit(std::mem::take(&mut cur)),
            _ => cur.push(ch),
        }
    }
    if separate_trailing {
        let next_after = if out.is_empty() {
            complete_total
        } else {
            after_line.saturating_add(out.len() as u64)
        };
        let has_trailing = !cur.is_empty();
        let trailing_line = if has_trailing && next_after >= complete_total {
            Some(cur)
        } else {
            None
        };
        LogPage {
            lines: out,
            total_lines: complete_total.saturating_add(u64::from(has_trailing)),
            next_after_line: next_after,
            trailing_line,
        }
    } else {
        if !cur.is_empty() {
            emit(cur);
        }
        let next_after = if out.is_empty() {
            complete_total
        } else {
            after_line.saturating_add(out.len() as u64)
        };
        LogPage {
            lines: out,
            total_lines: complete_total,
            next_after_line: next_after,
            trailing_line: None,
        }
    }
}

pub fn read_log_lines_page_streaming(log_path: &str, after_line: u64, limit: usize) -> LogPage {
    scan_log_page(log_path, after_line, limit, true)
}

pub fn read_log_lines_page_if_exists_streaming(
    log_path: &str,
    after_line: u64,
    limit: usize,
) -> Option<LogPage> {
    let trimmed = log_path.trim();
    if trimmed.is_empty() || trimmed == "-" || !Path::new(trimmed).is_file() {
        return None;
    }
    Some(read_log_lines_page_streaming(trimmed, after_line, limit))
}

pub fn read_log_lines_page(
    log_path: &str,
    after_line: u64,
    limit: usize,
) -> (Vec<String>, u64, u64) {
    let page = scan_log_page(log_path, after_line, limit, false);
    (page.lines, page.total_lines, page.next_after_line)
}

/// 仅当磁盘日志文件仍真实存在时分页读取，若已被清洁工删除则明确返回 `None`。
pub fn read_log_lines_page_if_exists(
    log_path: &str,
    after_line: u64,
    limit: usize,
) -> Option<(Vec<String>, u64, u64)> {
    let trimmed = log_path.trim();
    if trimmed.is_empty() || trimmed == "-" || !Path::new(trimmed).is_file() {
        return None;
    }
    Some(read_log_lines_page(trimmed, after_line, limit))
}

#[cfg(feature = "codeintel")]
fn sqlite_tasks_target(path: &Path) -> Option<(PathBuf, String)> {
    let parent = path.parent()?;
    let fname = path.file_name()?.to_str()?;
    let sid = fname.strip_suffix(".tasks.json")?;
    let (data_dir, _) = super::sqlite_engine::sqlite_context_for_bucket(parent)?;
    Some((data_dir, sid.to_string()))
}

/// 无锁读取 `.tasks.json`；SQLite 模式下读取 `session_docs("tasks")`。
pub fn read_task_ledger_at(path: &Path) -> SessionResult<SessionTaskLedger> {
    #[cfg(feature = "codeintel")]
    if let Some((data_dir, sid)) = sqlite_tasks_target(path) {
        let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
            .map_err(|e| map_io(&data_dir, e))?;
        let Some(bytes) = store
            .load_session_doc(&sid, "tasks")
            .map_err(|e| map_io(&data_dir, e))?
        else {
            return Ok(SessionTaskLedger::default());
        };
        return serde_json::from_slice::<SessionTaskLedger>(&bytes).map_err(|error| {
            SessionStoreError::Corrupt {
                kind: "task ledger",
                message: format!("{}: {error}", path.display()),
            }
        });
    }
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<SessionTaskLedger>(&bytes).map_err(|error| {
            SessionStoreError::Corrupt {
                kind: "task ledger",
                message: format!("{}: {error}", path.display()),
            }
        }),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(SessionTaskLedger::default()),
        Err(err) => Err(map_io(path, err)),
    }
}

fn write_task_ledger_atomic(path: &Path, ledger: &SessionTaskLedger) -> SessionResult<()> {
    let payload =
        serde_json::to_vec_pretty(ledger).map_err(|error| SessionStoreError::Corrupt {
            kind: "task ledger",
            message: format!("{}: {error}", path.display()),
        })?;
    #[cfg(feature = "codeintel")]
    if let Some((data_dir, sid)) = sqlite_tasks_target(path) {
        let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
            .map_err(|e| map_io(&data_dir, e))?;
        return store
            .save_session_doc(&sid, "tasks", &payload)
            .map_err(|e| map_io(&data_dir, e));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| map_io(parent, e))?;
    }
    let tmp_name = format!(
        "{}.{}.{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("tasks.json"),
        std::process::id(),
        now_ms().max(0)
    );
    let tmp_path = path.with_file_name(tmp_name);
    {
        let mut f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp_path)
            .map_err(|e| map_io(&tmp_path, e))?;
        f.write_all(&payload).map_err(|e| map_io(&tmp_path, e))?;
        f.flush().map_err(|e| map_io(&tmp_path, e))?;
        f.sync_all().map_err(|e| map_io(&tmp_path, e))?;
    }
    match fs::rename(&tmp_path, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            if path.exists() {
                let _ = fs::remove_file(path);
                fs::rename(&tmp_path, path).map_err(|e| {
                    let _ = fs::remove_file(&tmp_path);
                    map_io(path, e)
                })
            } else {
                let _ = fs::remove_file(&tmp_path);
                Err(map_io(path, err))
            }
        }
    }
}

fn mutate_task_ledger_at<R: Send + 'static>(
    path: &Path,
    f: impl FnOnce(&mut SessionTaskLedger) -> R + Send + 'static,
) -> SessionResult<R> {
    #[cfg(feature = "codeintel")]
    if let Some((data_dir, sid)) = sqlite_tasks_target(path) {
        let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
            .map_err(|e| map_io(&data_dir, e))?;
        let display_path = path.to_path_buf();
        return store
            .update_session_doc_atomic(&sid, "tasks", move |existing| {
                let mut ledger = match existing {
                    Some(bytes) if !bytes.is_empty() => {
                        serde_json::from_slice::<SessionTaskLedger>(&bytes).map_err(|error| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                format!("{}: {error}", display_path.display()),
                            )
                        })?
                    }
                    _ => SessionTaskLedger::default(),
                };
                let out = f(&mut ledger);
                let payload = serde_json::to_vec_pretty(&ledger).map_err(|error| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("{}: {error}", display_path.display()),
                    )
                })?;
                Ok((super::sqlite_repo::SessionDocMutation::Set(payload), out))
            })
            .map_err(|e| map_io(&data_dir, e));
    }
    let lock = lock_for_ledger_path(path);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut ledger = read_task_ledger_at(path)?;
    let out = f(&mut ledger);
    write_task_ledger_atomic(path, &ledger)?;
    Ok(out)
}

fn record_task_log_ref(task_logs: &mut Vec<PersistedTaskLogRef>, task_id: &str, log_path: &str) {
    let tid = task_id.trim();
    let lp = log_path.trim();
    if tid.is_empty() || lp.is_empty() || lp == "-" {
        return;
    }
    task_logs.retain(|entry| entry.task_id != tid);
    task_logs.push(PersistedTaskLogRef {
        task_id: tid.to_string(),
        log_path: lp.to_string(),
    });
    if task_logs.len() > MAX_PERSISTED_TASK_LOGS {
        let overflow = task_logs.len() - MAX_PERSISTED_TASK_LOGS;
        task_logs.drain(..overflow);
    }
}

pub fn upsert_running_task_at(path: &Path, task: PersistedRunningTask) -> SessionResult<()> {
    mutate_task_ledger_at(path, move |ledger| {
        record_task_log_ref(&mut ledger.task_logs, &task.task_id, &task.log_path);
        if let Some(existing) = ledger
            .running_tasks
            .iter_mut()
            .find(|item| item.task_id == task.task_id)
        {
            *existing = task;
        } else {
            ledger.running_tasks.push(task);
        }
    })
}

pub fn remove_running_task_at(path: &Path, task_id: &str) -> SessionResult<bool> {
    let task_id = task_id.to_string();
    mutate_task_ledger_at(path, move |ledger| {
        let before = ledger.running_tasks.len();
        ledger.running_tasks.retain(|item| item.task_id != task_id);
        ledger.running_tasks.len() != before
    })
}

pub fn record_closed_task_at(path: &Path, mut record: ClosedTaskRecord) -> SessionResult<()> {
    record.incremental_tail = truncate_tail_utf8(&record.incremental_tail, MAX_CLOSED_TAIL_BYTES);
    mutate_task_ledger_at(path, move |ledger| {
        record_task_log_ref(&mut ledger.task_logs, &record.task_id, &record.log_path);
        ledger
            .running_tasks
            .retain(|item| item.task_id != record.task_id);
        if ledger
            .pending_closure
            .iter()
            .any(|item| item.task_id == record.task_id)
        {
            return;
        }
        ledger.pending_closure.push(record);
        if ledger.pending_closure.len() > MAX_PENDING_CLOSURES {
            let overflow = ledger.pending_closure.len() - MAX_PENDING_CLOSURES;
            ledger.pending_closure.drain(..overflow);
            ledger.dropped_closure_count = ledger
                .dropped_closure_count
                .saturating_add(u32::try_from(overflow).unwrap_or(u32::MAX));
        }
    })
}

/// 检查 `.tasks.json` 中的遗留运行项：凡 `daemon_boot_id != current_boot_id` 全部迁移至 `pending_closure`（`DaemonRestarted`）。
pub fn reconcile_daemon_restart_at(path: &Path, current_boot_id: &str) -> SessionResult<usize> {
    let cur = read_task_ledger_at(path)?;
    if cur
        .running_tasks
        .iter()
        .all(|t| t.daemon_boot_id == current_boot_id)
    {
        return Ok(0);
    }
    let now_u64 = u64::try_from(now_ms().max(0)).unwrap_or(0);
    let boot_id = current_boot_id.to_string();
    mutate_task_ledger_at(path, move |ledger| {
        let mut kept = Vec::with_capacity(ledger.running_tasks.len());
        let mut moved = 0usize;
        for entry in ledger.running_tasks.drain(..) {
            if entry.daemon_boot_id == boot_id {
                kept.push(entry);
                continue;
            }
            let duration_secs = now_u64.saturating_sub(entry.started_at_ms) / 1000;
            record_task_log_ref(&mut ledger.task_logs, &entry.task_id, &entry.log_path);
            let tail = read_log_tail_bounded(&entry.log_path, MAX_CLOSED_TAIL_BYTES);
            if !ledger
                .pending_closure
                .iter()
                .any(|c| c.task_id == entry.task_id)
            {
                ledger.pending_closure.push(ClosedTaskRecord {
                    task_id: entry.task_id,
                    kind: entry.kind,
                    command: entry.command,
                    close_reason: CloseReason::DaemonRestarted,
                    duration_secs,
                    log_path: entry.log_path,
                    incremental_tail: tail,
                    closed_at_ms: now_u64,
                    pty: false,
                    input_owner: (entry.kind == TaskKind::UserHandoff).then(|| "user".to_string()),
                    input_bytes: 0,
                });
                moved += 1;
            }
        }
        ledger.running_tasks = kept;
        if ledger.pending_closure.len() > MAX_PENDING_CLOSURES {
            let overflow = ledger.pending_closure.len() - MAX_PENDING_CLOSURES;
            ledger.pending_closure.drain(..overflow);
            ledger.dropped_closure_count = ledger
                .dropped_closure_count
                .saturating_add(u32::try_from(overflow).unwrap_or(u32::MAX));
        }
        moved
    })
}

/// Remove a single task from `pending_closure` after live interrupt delivery succeeds.
pub fn remove_pending_closure_at(path: &Path, task_id: &str) -> SessionResult<()> {
    let preview = read_task_ledger_at(path)?;
    if !preview.pending_closure.iter().any(|c| c.task_id == task_id) {
        return Ok(());
    }
    let task_id = task_id.to_string();
    mutate_task_ledger_at(path, move |ledger| {
        ledger.pending_closure.retain(|c| c.task_id != task_id);
    })
}

/// 原子抽干并清空 `pending_closure` 与 `dropped_closure_count`（若本来为空则免写盘）。
pub fn take_pending_closures_at(path: &Path) -> SessionResult<(Vec<ClosedTaskRecord>, u32)> {
    let preview = read_task_ledger_at(path)?;
    if preview.pending_closure.is_empty() && preview.dropped_closure_count == 0 {
        return Ok((Vec::new(), 0));
    }
    mutate_task_ledger_at(path, |ledger| {
        let items = std::mem::take(&mut ledger.pending_closure);
        let dropped = std::mem::take(&mut ledger.dropped_closure_count);
        (items, dropped)
    })
}

/// 将从 `.tasks.json` 抽出的待闭合记录转换为纯英文 `InterruptEvent`，供 `TaskCoordinator::format_interrupt_message` 统一排版。
pub fn format_closed_records_as_interrupt_events(
    records: &[ClosedTaskRecord],
    dropped_count: u32,
) -> Vec<InterruptEvent> {
    let included_total = records
        .iter()
        .filter(|rec| !matches!(rec.close_reason, CloseReason::AgentStopped))
        .count();
    let mut included_seen = 0usize;
    let mut events = Vec::with_capacity(included_total);
    for rec in records {
        let (event_kind, exit_code, status_label) = match &rec.close_reason {
            // Agent 主动停止由 task_ctl 同步回执，恢复/回放时静默跳过，不弹卡也不注入模型。
            CloseReason::AgentStopped => continue,
            CloseReason::DaemonRestarted => (
                SystemEventKind::DaemonRestarted,
                None,
                "Interrupted by Daemon restart",
            ),
            CloseReason::UserStopTurn | CloseReason::Killed => (
                SystemEventKind::UserTerminated,
                None,
                "Terminated by user stop",
            ),
            CloseReason::ClientDisconnected => (
                SystemEventKind::UserTerminated,
                None,
                "Stopped after client disconnected",
            ),
            CloseReason::HardTimeout => (
                SystemEventKind::TaskFailed,
                None,
                "Reached hard timeout while turn was idle",
            ),
            CloseReason::DetachedExited { exit_code } => match exit_code {
                Some(0) => (
                    SystemEventKind::TaskCompleted,
                    Some(0),
                    "Completed while turn was idle (Exit Code 0)",
                ),
                Some(_) | None => (
                    SystemEventKind::TaskFailed,
                    *exit_code,
                    "Failed while turn was idle",
                ),
            },
        };
        included_seen += 1;
        let dur_str = format_duration_compact(rec.duration_secs);
        let log_display = if rec.log_path.trim().is_empty() {
            "-"
        } else {
            rec.log_path.as_str()
        };
        let mut summary = format!(
            "- Task [{}]: {} ({dur_str})\n  - Retained Log: `{log_display}`",
            rec.task_id, status_label
        );
        if let Some(code) = exit_code {
            summary.push_str(&format!("\n  - Exit Code: {code}"));
        }
        if !rec.incremental_tail.trim().is_empty() {
            summary.push_str("\n  - Tail Snapshot:\n");
            for line in rec.incremental_tail.lines().take(12) {
                summary.push_str("    ");
                summary.push_str(line);
                summary.push('\n');
            }
        }
        if included_seen == included_total && dropped_count > 0 {
            summary.push_str(&format!(
                "\n- Note: {dropped_count} earlier closed background task entries exceeded the queue cap and were folded."
            ));
        }
        let error_snippet = matches!(
            event_kind,
            SystemEventKind::TaskFailed | SystemEventKind::DaemonRestarted
        )
        .then(|| rec.incremental_tail.trim().to_string())
        .filter(|s| !s.is_empty());
        events.push(InterruptEvent {
            task_id: rec.task_id.clone(),
            kind: rec.kind,
            pty: rec.pty,
            input_owner: rec.input_owner.clone(),
            event_kind,
            command: rec.command.clone(),
            exit_code,
            duration_secs: rec.duration_secs,
            log_path: (!rec.log_path.trim().is_empty()).then(|| rec.log_path.clone()),
            summary_text: summary.trim_end().to_string(),
            error_snippet,
            progress_summary: None,
            is_terminal: true,
        });
    }
    events
}

impl SessionManager {
    /// `<id>.tasks.json` 持久化任务账本路径。
    pub fn tasks_ledger_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "tasks.json")
    }

    pub fn read_task_ledger(&self, id: &str) -> SessionResult<SessionTaskLedger> {
        let path = self.tasks_ledger_path(id)?;
        read_task_ledger_at(&path)
    }

    pub fn reconcile_task_ledger_restart(
        &self,
        id: &str,
        current_boot_id: &str,
    ) -> SessionResult<usize> {
        let path = self.tasks_ledger_path(id)?;
        reconcile_daemon_restart_at(&path, current_boot_id)
    }

    pub fn take_pending_task_closures(
        &self,
        id: &str,
    ) -> SessionResult<(Vec<ClosedTaskRecord>, u32)> {
        let path = self.tasks_ledger_path(id)?;
        take_pending_closures_at(&path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn sample_running(task_id: &str, boot_id: &str, log_path: &str) -> PersistedRunningTask {
        PersistedRunningTask {
            daemon_boot_id: boot_id.into(),
            task_id: task_id.into(),
            kind: TaskKind::PromotedForeground,
            command: format!("cmd-{task_id}"),
            pid: 9001,
            log_path: log_path.into(),
            started_at_ms: 1_700_000_000_000,
            hard_limit_secs: 3600,
        }
    }

    #[test]
    fn concurrent_ledger_writes_are_serialized_without_data_loss() {
        let dir = TempDir::new().unwrap();
        let path = Arc::new(dir.path().join("sess-1.tasks.json"));
        let threads: Vec<_> = (0..8)
            .map(|idx| {
                let p = Arc::clone(&path);
                std::thread::spawn(move || {
                    upsert_running_task_at(&p, sample_running(&format!("job_{idx}"), "boot-a", ""))
                        .unwrap();
                })
            })
            .collect();
        for th in threads {
            th.join().unwrap();
        }
        let ledger = read_task_ledger_at(&path).unwrap();
        assert_eq!(ledger.running_tasks.len(), 8);
    }

    #[test]
    fn closed_task_record_caps_tail_2kib_and_fifo_16_entries() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sess-fifo.tasks.json");
        let giant_tail = "x".repeat(5000);
        for i in 0..20 {
            record_closed_task_at(
                &path,
                ClosedTaskRecord {
                    task_id: format!("job_{i}"),
                    kind: TaskKind::DetachedService,
                    command: "npm run dev".into(),
                    close_reason: CloseReason::DetachedExited { exit_code: Some(0) },
                    duration_secs: i as u64,
                    log_path: "/tmp/a.log".into(),
                    incremental_tail: giant_tail.clone(),
                    closed_at_ms: 100 + i as u64,
                    pty: false,
                    input_owner: None,
                    input_bytes: 0,
                },
            )
            .unwrap();
        }
        let ledger = read_task_ledger_at(&path).unwrap();
        assert_eq!(ledger.pending_closure.len(), MAX_PENDING_CLOSURES);
        assert_eq!(ledger.dropped_closure_count, 4);
        assert_eq!(ledger.pending_closure[0].task_id, "job_4");
        assert!(ledger.pending_closure[0].incremental_tail.len() <= MAX_CLOSED_TAIL_BYTES);
    }

    #[test]
    fn reconcile_daemon_restart_moves_stale_boot_tasks_to_pending_closure() {
        let dir = TempDir::new().unwrap();
        let ledger_path = dir.path().join("sess-boot.tasks.json");
        let log_path = dir.path().join("job-old.log");
        fs::write(&log_path, "line 1\nline 2\nlast error line\n").unwrap();

        upsert_running_task_at(
            &ledger_path,
            sample_running("job_old", "boot-1", log_path.to_str().unwrap()),
        )
        .unwrap();
        upsert_running_task_at(&ledger_path, sample_running("job_new", "boot-2", "")).unwrap();

        let moved = reconcile_daemon_restart_at(&ledger_path, "boot-2").unwrap();
        assert_eq!(moved, 1);

        let ledger = read_task_ledger_at(&ledger_path).unwrap();
        assert_eq!(ledger.running_tasks.len(), 1);
        assert_eq!(ledger.running_tasks[0].task_id, "job_new");
        assert_eq!(ledger.pending_closure.len(), 1);
        assert_eq!(ledger.pending_closure[0].task_id, "job_old");
        assert_eq!(
            ledger.pending_closure[0].close_reason,
            CloseReason::DaemonRestarted
        );
        assert!(ledger.pending_closure[0]
            .incremental_tail
            .contains("last error line"));

        let events = format_closed_records_as_interrupt_events(&ledger.pending_closure, 0);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_kind, SystemEventKind::DaemonRestarted);
    }

    #[test]
    fn user_handoff_kind_survives_daemon_restart_reconcile() {
        let dir = TempDir::new().unwrap();
        let ledger_path = dir.path().join("sess-handoff.tasks.json");
        let mut task = sample_running("job_handoff", "boot-1", "");
        task.kind = TaskKind::UserHandoff;
        upsert_running_task_at(&ledger_path, task).unwrap();
        assert_eq!(
            reconcile_daemon_restart_at(&ledger_path, "boot-2").unwrap(),
            1
        );
        let ledger = read_task_ledger_at(&ledger_path).unwrap();
        assert_eq!(ledger.pending_closure.len(), 1);
        assert_eq!(ledger.pending_closure[0].kind, TaskKind::UserHandoff);
        let events = format_closed_records_as_interrupt_events(&ledger.pending_closure, 0);
        assert_eq!(events[0].kind, TaskKind::UserHandoff);
        assert_eq!(events[0].event_kind, SystemEventKind::DaemonRestarted);
    }

    #[test]
    fn consecutive_user_handoff_closures_replay_as_multiple_blocks() {
        let records = vec![
            ClosedTaskRecord {
                task_id: "job_handoff_ok".into(),
                kind: TaskKind::UserHandoff,
                command: "installer-a".into(),
                close_reason: CloseReason::DetachedExited { exit_code: Some(0) },
                duration_secs: 12,
                log_path: "a.log".into(),
                incremental_tail: String::new(),
                closed_at_ms: 100,
                pty: true,
                input_owner: Some("user".into()),
                input_bytes: 12,
            },
            ClosedTaskRecord {
                task_id: "job_handoff_fail".into(),
                kind: TaskKind::UserHandoff,
                command: "installer-b".into(),
                close_reason: CloseReason::DetachedExited { exit_code: Some(2) },
                duration_secs: 7,
                log_path: "b.log".into(),
                incremental_tail: "error line".into(),
                closed_at_ms: 101,
                pty: true,
                input_owner: Some("user".into()),
                input_bytes: 0,
            },
        ];
        let events = format_closed_records_as_interrupt_events(&records, 0);
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|e| e.kind == TaskKind::UserHandoff));
        let blocks =
            jeikcode_kernel::task_coordinator::TaskCoordinator::format_interrupt_messages(&events);
        assert_eq!(
            blocks.len(),
            2,
            "different terminal reasons keep separate blocks"
        );
        assert!(blocks.iter().all(|(_, meta)| {
            meta.tasks
                .iter()
                .all(|t| t.owner.as_deref() == Some("user"))
        }));
    }

    #[test]
    fn agent_stopped_closure_is_skipped_during_replay() {
        let records = vec![
            ClosedTaskRecord {
                task_id: "job_agent_stop".into(),
                kind: TaskKind::DetachedService,
                command: "npm run dev".into(),
                close_reason: CloseReason::AgentStopped,
                duration_secs: 5,
                log_path: "/tmp/a.log".into(),
                incremental_tail: String::new(),
                closed_at_ms: 100,
                pty: false,
                input_owner: None,
                input_bytes: 0,
            },
            ClosedTaskRecord {
                task_id: "job_user_stop".into(),
                kind: TaskKind::DetachedService,
                command: "npm run dev".into(),
                close_reason: CloseReason::Killed,
                duration_secs: 6,
                log_path: "/tmp/a.log".into(),
                incremental_tail: String::new(),
                closed_at_ms: 101,
                pty: false,
                input_owner: None,
                input_bytes: 0,
            },
        ];
        let events = format_closed_records_as_interrupt_events(&records, 0);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].task_id, "job_user_stop");
        assert_eq!(events[0].event_kind, SystemEventKind::UserTerminated);
    }

    #[test]
    fn task_log_ref_survives_task_completion_and_detects_cleaned_disk_file() {
        let dir = TempDir::new().unwrap();
        let ledger_path = dir.path().join("sess-log.tasks.json");
        let log_path = dir.path().join("jeikcode-back-sess-123.log");
        fs::write(&log_path, "first line\nsecond line\n").unwrap();

        upsert_running_task_at(
            &ledger_path,
            sample_running("job_done_1", "boot-1", log_path.to_str().unwrap()),
        )
        .unwrap();
        assert!(remove_running_task_at(&ledger_path, "job_done_1").unwrap());

        let ledger = read_task_ledger_at(&ledger_path).unwrap();
        assert!(ledger.running_tasks.is_empty());
        assert_eq!(ledger.task_logs.len(), 1);
        assert_eq!(ledger.task_logs[0].task_id, "job_done_1");
        assert_eq!(ledger.task_logs[0].log_path, log_path.to_str().unwrap());

        let page = read_log_lines_page_if_exists(log_path.to_str().unwrap(), 0, 50);
        assert_eq!(
            page,
            Some((
                vec!["first line".to_string(), "second line".to_string()],
                2,
                2
            ))
        );

        fs::remove_file(&log_path).unwrap();
        assert!(read_log_lines_page_if_exists(log_path.to_str().unwrap(), 0, 50).is_none());
    }

    #[test]
    fn task_log_page_splits_cr_progress_updates_for_live_follow() {
        let dir = TempDir::new().unwrap();
        let log_path = dir.path().join("progress.log");
        fs::write(&log_path, "start\r10%\r20%\r\nnext\n").unwrap();
        let path = log_path.to_str().unwrap();
        assert_eq!(
            read_log_lines_page(path, 0, 50),
            (
                vec!["start".into(), "10%".into(), "20%".into(), "next".into()],
                4,
                4
            )
        );
        // A progress update appended as a lone CR must advance the line cursor.
        let mut file = OpenOptions::new().append(true).open(&log_path).unwrap();
        file.write_all(b"\r30%").unwrap();
        file.flush().unwrap();
        assert_eq!(read_log_lines_page(path, 4, 50), (vec!["30%".into()], 5, 5));
    }

    #[test]
    fn read_log_lines_page_streaming_keeps_unterminated_tail_out_of_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("pty.log");
        let path = log_path.to_str().unwrap();

        fs::write(path, "prompt> ").unwrap();
        let first = read_log_lines_page_streaming(path, 0, 50);
        assert_eq!(
            first,
            LogPage {
                lines: Vec::new(),
                total_lines: 1,
                next_after_line: 0,
                trailing_line: Some("prompt> ".into()),
            }
        );

        fs::write(path, "prompt> 1+1\ncomputing... ").unwrap();
        let second = read_log_lines_page_streaming(path, first.next_after_line, 50);
        assert_eq!(
            second,
            LogPage {
                lines: vec!["prompt> 1+1".into()],
                total_lines: 2,
                next_after_line: 1,
                trailing_line: Some("computing... ".into()),
            }
        );

        fs::write(path, "prompt> 1+1\ncomputing... done\n").unwrap();
        let third = read_log_lines_page_streaming(path, second.next_after_line, 50);
        assert_eq!(
            third,
            LogPage {
                lines: vec!["computing... done".into()],
                total_lines: 2,
                next_after_line: 2,
                trailing_line: None,
            }
        );
    }
}
