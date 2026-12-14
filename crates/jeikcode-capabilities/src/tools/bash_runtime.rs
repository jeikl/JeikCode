//! Live bash registry, session-scoped long-job keywords, idle-decision
//! sentinels, and process-tree busy sampling.
//!
//! Session overlay (`global=false`) is written to the bound session sidecar
//! (`<id>.bashkw.json`) so `/resume` after a JeikCode restart still sees it.
//! `config.toml` is only touched when the model passes `global: true`.

use jeikcode_kernel::tool::ProgressSink;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::time::Instant;
use tokio_util::sync::CancellationToken;

/// Marker in bash output / tool result: the process is still running and the
/// model must promote or kill it. WebUI/TUI keep the original pane inflight.
pub const AWAIT_DECISION_MARK: &str = "[bash-await-decision]";
/// Written to the original pane when the runtime's kill path wins (see `kill_by_pid`).
pub const KILLED_BY_TOOL_MARK: &str = "[task was canceled by bash kill tool]";
/// Written to the original pane when a keyword promote lands on a live task.
pub const PROMOTED_MARK: &str = "[bash promoted to long job]";

/// One canonical, copy-pasteable recipe for stopping a background task by the PID
/// its `run_command` start message reports (also shown by the per-turn
/// `[Active Background Tasks]` reminder).
///
/// The reported pid is the OS process id of the **wrapper shell** — a Windows
/// process id on Windows, a process-group leader on Unix — which closes two traps:
/// - Windows: MSYS `kill` CANNOT signal the wrapper (it runs in a foreign MSYS
///   session — verified: `kill <wrapper msys pid>` → "No such process"), and a bare
///   `taskkill /F /PID <pid>` ORPHANS the workload because the real process
///   (python/node/…) is a CHILD of the wrapper — `/T` is what makes it complete.
///   The start message therefore reports the wrapper's `WinPID` alongside the
///   WORKLOAD's own `WinPID` + MSYS pid (which `kill` CAN signal) and keeps this
///   wrapper form as the tree-kill recipe.
/// - Unix: the wrapper leads its own process group, so the negative-pid form stops
///   the whole tree.
pub fn stop_hint(pid: u32) -> String {
    if cfg!(windows) {
        format!("`taskkill /F /T /PID {pid}`")
    } else {
        format!("`kill -TERM -{pid}`")
    }
}

pub struct LiveBash {
    pub pid: u32,
    pub session_id: String,
    pub command: String,
    pub promoted: AtomicBool,
    /// First-level idle already elapsed with output but 0 CPU; now on
    /// `second_levell_secs` grace in case a silent compile is about to start.
    pub second_level: AtomicBool,
    pub is_background: AtomicBool,
    pub started_at: Instant,
    pub kill: CancellationToken,
    pub progress: ProgressSink,
    pub ring_buffer: Arc<Mutex<VecDeque<String>>>,
}

impl LiveBash {
    pub fn push_log_line(&self, line: &str) {
        let mut g = self.ring_buffer.lock().unwrap_or_else(|e| e.into_inner());
        if g.len() >= 200 {
            g.pop_front();
        }
        g.push_back(line.to_string());
    }

    pub fn tail_logs(&self, n: usize) -> Vec<String> {
        let g = self.ring_buffer.lock().unwrap_or_else(|e| e.into_inner());
        g.iter()
            .rev()
            .take(n)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusyKind {
    Yes,
    No,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleAction {
    /// Keep running; treat this invocation as a batch job.
    AutoPromote,
    /// CPU idle with no new bytes. The driver kills only when an interactive
    /// fingerprint is present; otherwise this is a wait recheck.
    #[allow(dead_code)]
    KillStuck,
    /// Foreground server. Kill and tell the model to detach.
    #[allow(dead_code)]
    KillResident,
    /// Could not sample CPU; ask the model.
    AwaitDecision,
}

/// Idle expiry: bytes already decided there was no new output.
/// CPU-busy work is promoted. Resident servers are killed regardless of
/// whether they printed anything: with stdout/stderr redirected (`>> log`)
/// `has_output` is always false, and gating the resident kill on output made a
/// foreground dev server occupy the bash pane until `max_timeout_secs` while
/// the UI showed `运行中` forever. Everything else (including platforms that
/// cannot sample CPU, e.g. macOS) is a wait recheck in the driver unless an
/// interactive fingerprint is present.
pub fn classify_idle(_has_output: bool, busy: BusyKind, resident: bool) -> IdleAction {
    match busy {
        BusyKind::Yes => IdleAction::AutoPromote,
        BusyKind::No if resident => IdleAction::KillResident,
        BusyKind::No | BusyKind::Unknown => IdleAction::KillStuck,
    }
}

#[derive(Default)]
struct SessionKeywordBinding {
    /// Bound `<id>.bashkw.json` for this CodingRuntime session.
    path: Option<PathBuf>,
    /// Session overlay only — not seeded from global config.toml.
    keywords: Vec<String>,
}

/// Mutable bash runtime state owned by one CodingRuntime.
///
/// The process may host multiple sessions concurrently, so live tasks, crash
/// alerts, and session keyword persistence must never be process-global. Callers
/// that compose one runtime should share one `Arc<BashRuntimeState>` across the
/// bash tool, its control tools, child bash tools, and the status reminder hook.
///
/// Ownership contract: one `CodingRuntime` = one state. A state-bound session id
/// makes every task it registers belong to that session, so a stop issued for one
/// session can never reach another session's foreground command.
#[derive(Default)]
pub struct BashRuntimeState {
    registry: Mutex<Vec<Arc<LiveBash>>>,
    background_alerts: Mutex<Vec<BackgroundAlert>>,
    /// Keep path + keywords under one lock so a rebind cannot pair one
    /// session's keyword list with another session's sidecar path.
    keyword_binding: RwLock<SessionKeywordBinding>,
    session_id: RwLock<Option<String>>,
}

/// Process-wide `session id -> owning runtime state` index (weak handles only).
///
/// Session-scoped cancel/delete endpoints in the drivers only know a session id;
/// this index is how they reach the state that actually owns that session's live
/// bash jobs instead of falling back to a process-global kill.
fn session_state_index() -> &'static Mutex<HashMap<String, Weak<BashRuntimeState>>> {
    static INDEX: OnceLock<Mutex<HashMap<String, Weak<BashRuntimeState>>>> = OnceLock::new();
    INDEX.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Run `f` against the runtime state bound to `session_id`, if it is still alive.
///
/// Dead weak entries are pruned here so a torn-down runtime cannot resurrect.
fn with_bound_session_state<R>(
    session_id: &str,
    f: impl FnOnce(&BashRuntimeState) -> R,
) -> Option<R> {
    if session_id.trim().is_empty() {
        return None;
    }
    let state = {
        let mut index = session_state_index()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        index.retain(|_, weak| weak.strong_count() > 0);
        index.get(session_id).and_then(Weak::upgrade)
    };
    state.map(|state| f(state.as_ref()))
}

impl BashRuntimeState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_session_id(&self, session_id: impl Into<String>) {
        *self.session_id.write().unwrap_or_else(|e| e.into_inner()) = Some(session_id.into());
    }

    /// Bind this state (and every live task spawned through it) to `session_id`
    /// and publish a weak handle in the process-wide session index.
    ///
    /// Rebinding is intentional: one runtime can switch sessions via reprepare,
    /// and its state must follow the session it now owns.
    pub fn bind_session(self: &Arc<Self>, session_id: impl Into<String>) {
        let session_id = session_id.into();
        if session_id.trim().is_empty() {
            return;
        }
        self.set_session_id(session_id.clone());
        let mut index = session_state_index()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        index.retain(|_, weak| weak.strong_count() > 0);
        index.insert(session_id, Arc::downgrade(self));
    }

    pub fn session_id(&self) -> Option<String> {
        self.session_id
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn kill_by_session_id(&self, session_id: &str) -> usize {
        let snapshot: Vec<Arc<LiveBash>> = self
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut count = 0;
        for entry in snapshot {
            if entry.session_id == session_id {
                entry.kill.cancel();
                count += 1;
            }
        }
        self.registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|e| e.session_id != session_id);
        count
    }

    pub fn register_live_bash(&self, entry: Arc<LiveBash>) {
        self.registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(entry);
    }

    pub fn unregister_live_bash(&self, pid: u32) {
        self.registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|e| e.pid != pid);
    }

    pub fn push_background_alert(&self, alert: BackgroundAlert) {
        self.background_alerts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(alert);
    }

    /// Drains this runtime's pending background alerts for one-shot reminder injection.
    pub fn drain_background_alerts(&self) -> Vec<BackgroundAlert> {
        let mut g = self
            .background_alerts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *g)
    }

    /// Returns a snapshot of background tasks owned by this runtime.
    pub fn active_background_tasks(&self) -> Vec<ActiveBackgroundTask> {
        let snapshot: Vec<Arc<LiveBash>> = self
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        snapshot
            .into_iter()
            .filter(|e| e.is_background.load(Ordering::SeqCst))
            .map(|e| ActiveBackgroundTask {
                pid: e.pid,
                command: e.command.clone(),
                uptime_secs: e.started_at.elapsed().as_secs(),
            })
            .collect()
    }

    pub fn get_background_logs(&self, pid: u32, lines: usize) -> Option<Vec<String>> {
        let entry = self.find_live_bash(pid)?;
        Some(entry.tail_logs(lines))
    }

    pub fn find_live_bash(&self, pid: u32) -> Option<Arc<LiveBash>> {
        self.registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|e| e.pid == pid)
            .cloned()
    }

    pub fn session_long_keywords(&self) -> Vec<String> {
        self.keyword_binding
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .keywords
            .clone()
    }

    /// Atomically replace both the session sidecar binding and its loaded overlay.
    pub fn bind_session_long_keywords(&self, path: PathBuf, keywords: Vec<String>) {
        *self
            .keyword_binding
            .write()
            .unwrap_or_else(|e| e.into_inner()) = SessionKeywordBinding {
            path: Some(path),
            keywords,
        };
    }

    fn flush_session_keywords_locked(binding: &SessionKeywordBinding) {
        let Some(path) = binding.path.as_ref() else {
            return;
        };
        let payload = serde_json::json!({
            "v": 1,
            "keywords": binding.keywords,
        });
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, payload.to_string());
    }

    /// Disk config ∪ this runtime's session overlay.
    pub fn effective_long_keywords(&self) -> Vec<String> {
        let mut v = crate::tools::bash::resolve_bash_timeout_config().long_bash_command_keyword;
        for k in self.session_long_keywords() {
            if !v.iter().any(|x| x.eq_ignore_ascii_case(&k)) {
                v.push(k);
            }
        }
        v
    }

    pub fn live_long_keywords(&self) -> Vec<String> {
        self.effective_long_keywords()
    }

    /// Replace the in-memory overlay without writing its sidecar. Primarily used
    /// by tests and callers that already own persistence.
    pub fn set_live_long_keywords(&self, keywords: Vec<String>) {
        self.keyword_binding
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .keywords = keywords;
    }

    pub fn add_live_long_keyword(&self, keyword: &str) -> bool {
        let keyword = keyword.trim();
        if keyword.is_empty() {
            return false;
        }
        let mut binding = self
            .keyword_binding
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if binding
            .keywords
            .iter()
            .any(|k| k.eq_ignore_ascii_case(keyword))
        {
            return false;
        }
        binding.keywords.push(keyword.to_string());
        Self::flush_session_keywords_locked(&binding);
        true
    }

    pub fn remove_live_long_keyword(&self, keyword: &str) -> bool {
        let keyword = keyword.trim();
        if keyword.is_empty() {
            return false;
        }
        let mut binding = self
            .keyword_binding
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let before = binding.keywords.len();
        binding
            .keywords
            .retain(|k| !k.eq_ignore_ascii_case(keyword));
        let changed = binding.keywords.len() != before;
        if changed {
            Self::flush_session_keywords_locked(&binding);
        }
        changed
    }

    /// Promote live bash tasks owned by this runtime whose command contains `keyword`.
    pub fn promote_matching(&self, keyword: &str) -> usize {
        let snapshot: Vec<Arc<LiveBash>> = self
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut n = 0;
        for e in snapshot {
            if command_matches_keyword(&e.command, keyword)
                && !e.promoted.swap(true, Ordering::SeqCst)
            {
                e.progress
                    .emit(format!("{PROMOTED_MARK} keyword={keyword}\n"));
                n += 1;
            }
        }
        n
    }

    pub fn kill_by_pid(&self, pid: u32) -> bool {
        if let Some(e) = self.find_live_bash(pid) {
            e.kill.cancel();
            true
        } else {
            false
        }
    }

    /// Cancel only foreground live bash tasks owned by this runtime.
    ///
    /// Detached background tasks (`is_background == true`) are exempted, allowing
    /// resident services (dev servers, daemons, FastAPI) to stay alive when a turn
    /// or prompt is cancelled by user stop, steer preemption, or network reconnect.
    ///
    /// 会话隔离：仅取消**本状态所绑定会话**登记的前台命令。
    ///
    /// 每个 `CodingRuntime` 持有独立的 `BashRuntimeState`（`prepare` 默认新建），
    /// 因此本方法的删除范围天然是单会话的；绑定 session_id 后再按任务标签过滤一次，
    /// 彻底根除「另一个会话点 Stop / 会话被回收 → 误杀本会话前台 run_command」的秒停 Bug。
    pub fn cancel_foreground_live_bash(&self) -> usize {
        let current_sid = self.session_id();
        let snapshot = self
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut cancelled = 0;
        for entry in &snapshot {
            if entry.is_background.load(Ordering::SeqCst) {
                continue;
            }
            if let Some(ref sid) = current_sid {
                if !sid.is_empty() && &entry.session_id != sid {
                    continue;
                }
            }
            entry.kill.cancel();
            cancelled += 1;
        }
        cancelled
    }

    /// 定向取消指定会话的前台任务。
    pub fn cancel_foreground_live_bash_for_session(&self, target_sid: &str) -> usize {
        if target_sid.trim().is_empty() {
            return 0;
        }
        let snapshot = self
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut cancelled = 0;
        for entry in &snapshot {
            if !entry.is_background.load(Ordering::SeqCst) && entry.session_id == target_sid {
                entry.kill.cancel();
                cancelled += 1;
            }
        }
        cancelled
    }

    /// Cancel every live bash task owned by this runtime.
    ///
    /// Session/project transitions allocate a fresh `BashRuntimeState`. Detached
    /// background tasks do not observe the agent/request cancellation token after
    /// startup, so the outgoing runtime must explicitly signal their task-local
    /// kill tokens at the irrevocable transition boundary.
    pub fn cancel_all_live_bash(&self) -> usize {
        let snapshot = self
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for entry in &snapshot {
            entry.kill.cancel();
        }
        snapshot.len()
    }
}

/// Compatibility state for direct standalone uses of the historical unit tools.
/// Production CodingRuntime assembly should inject its own `Arc<BashRuntimeState>`.
pub fn legacy_bash_runtime_state() -> Arc<BashRuntimeState> {
    static STATE: OnceLock<Arc<BashRuntimeState>> = OnceLock::new();
    Arc::clone(STATE.get_or_init(|| Arc::new(BashRuntimeState::new())))
}

/// Interpreters that must not be auto-promoted as long-job keywords
/// (`python script.py` stays a short probe). Explicit `action=add` still works.
pub fn is_generic_long_keyword(keyword: &str) -> bool {
    matches!(
        keyword.trim().to_ascii_lowercase().as_str(),
        "python"
            | "python3"
            | "python2"
            | "py"
            | "node"
            | "nodejs"
            | "bun"
            | "deno"
            | "java"
            | "javaw"
            | "bash"
            | "sh"
            | "zsh"
            | "dash"
            | "fish"
            | "cmd"
            | "cmd.exe"
            | "powershell"
            | "pwsh"
            | "ruby"
            | "perl"
            | "php"
            | "lua"
    )
}

pub fn cancel_foreground_live_bash() -> usize {
    // 坚固安全防线：未绑定明确会话的全局静态调用，绝不允许无差别盲目秒杀其他会话正在运行的前台任务！
    // 必须调用 cancel_foreground_live_bash_for_session 定向清理。
    0
}

/// Cancel the foreground bash of exactly one session.
///
/// Routed to the runtime state that owns the session (per-runtime isolation), with
/// the legacy singleton kept for direct standalone tool uses. Never touches other
/// sessions' foreground commands.
pub fn cancel_foreground_live_bash_for_session(session_id: &str) -> usize {
    let mut cancelled =
        legacy_bash_runtime_state().cancel_foreground_live_bash_for_session(session_id);
    if let Some(routed) = with_bound_session_state(session_id, |state| {
        state.cancel_foreground_live_bash_for_session(session_id)
    }) {
        cancelled += routed;
    }
    cancelled
}

pub fn cancel_all_live_bash() -> usize {
    legacy_bash_runtime_state().cancel_all_live_bash()
}

pub fn register_live_bash(entry: Arc<LiveBash>) {
    legacy_bash_runtime_state().register_live_bash(entry);
}

pub fn unregister_live_bash(pid: u32) {
    legacy_bash_runtime_state().unregister_live_bash(pid);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundAlert {
    pub pid: u32,
    pub command: String,
    pub exit_code: Option<i32>,
    pub error_tail: String,
}

pub fn push_background_alert(alert: BackgroundAlert) {
    legacy_bash_runtime_state().push_background_alert(alert);
}

/// Drains all pending background alerts for one-shot injection into the next turn reminder.
pub fn drain_background_alerts() -> Vec<BackgroundAlert> {
    legacy_bash_runtime_state().drain_background_alerts()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveBackgroundTask {
    pub pid: u32,
    pub command: String,
    pub uptime_secs: u64,
}

/// Returns a snapshot of currently running background tasks.
pub fn active_background_tasks() -> Vec<ActiveBackgroundTask> {
    legacy_bash_runtime_state().active_background_tasks()
}

/// 读取指定会话名下仍在后台运行的命令快照（按运行态隔离，供压缩提交时注入 `<background-work>`）。
pub fn active_background_tasks_for_session(session_id: &str) -> Vec<ActiveBackgroundTask> {
    with_bound_session_state(session_id, |state| state.active_background_tasks())
        .unwrap_or_default()
}

/// Returns the last `lines` logs for a background task by pid.
pub fn get_background_logs(pid: u32, lines: usize) -> Option<Vec<String>> {
    legacy_bash_runtime_state().get_background_logs(pid, lines)
}

pub fn find_live_bash(pid: u32) -> Option<Arc<LiveBash>> {
    legacy_bash_runtime_state().find_live_bash(pid)
}

pub fn kill_by_pid(pid: u32) -> bool {
    legacy_bash_runtime_state().kill_by_pid(pid)
}

pub fn session_long_keywords() -> Vec<String> {
    legacy_bash_runtime_state().session_long_keywords()
}

/// Bind this process to a session sidecar and load its keywords.
/// Called from CodingRuntime `prepare` on Fresh/Resume/Draft.
pub fn bind_session_long_keywords(path: PathBuf, keywords: Vec<String>) {
    legacy_bash_runtime_state().bind_session_long_keywords(path, keywords);
}

/// Disk config ∪ session overlay. Config wins as persistence; session covers
/// this process without writing `config.toml`.
pub fn effective_long_keywords() -> Vec<String> {
    legacy_bash_runtime_state().effective_long_keywords()
}

pub fn live_long_keywords() -> Vec<String> {
    effective_long_keywords()
}

pub fn set_live_long_keywords(keywords: Vec<String>) {
    legacy_bash_runtime_state().set_live_long_keywords(keywords);
}

pub fn add_live_long_keyword(keyword: &str) -> bool {
    legacy_bash_runtime_state().add_live_long_keyword(keyword)
}

pub fn remove_live_long_keyword(keyword: &str) -> bool {
    legacy_bash_runtime_state().remove_live_long_keyword(keyword)
}

/// Whole-word match (alphanumeric / `_` / `-` / `.`). `a` does not match `cat`.
pub fn command_matches_keyword(command: &str, keyword: &str) -> bool {
    let k = keyword.trim();
    if k.is_empty() {
        return false;
    }
    command
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.'))
        .any(|w| !w.is_empty() && w.eq_ignore_ascii_case(k))
}

pub fn command_matches_any_keyword(command: &str, keywords: &[String]) -> bool {
    keywords.iter().any(|k| command_matches_keyword(command, k))
}

/// Cascade-terminate every live bash task (foreground + background) of one
/// session, routed to its owning runtime state. Used by session deletion.
pub fn kill_by_session_id(session_id: &str) -> usize {
    let mut killed = legacy_bash_runtime_state().kill_by_session_id(session_id);
    if let Some(routed) =
        with_bound_session_state(session_id, |state| state.kill_by_session_id(session_id))
    {
        killed += routed;
    }
    killed
}

/// Promote every live bash whose command contains `keyword`. Returns how many
/// were newly promoted (already-promoted entries are skipped).
pub fn promote_matching(keyword: &str) -> usize {
    legacy_bash_runtime_state().promote_matching(keyword)
}

/// Parse Linux `/proc/<pid>/stat`. Returns `(pgrp, state, utime+stime ticks)`.
pub fn parse_linux_proc_stat(stat: &str) -> Option<(u32, char, u64)> {
    let after = stat.rsplit_once(')')?.1;
    let mut parts = after.split_whitespace();
    let state = parts.next()?.chars().next()?;
    let _ppid = parts.next()?;
    let pgrp: u32 = parts.next()?.parse().ok()?;
    for _ in 0..8 {
        parts.next()?;
    }
    let utime: u64 = parts.next()?.parse().ok()?;
    let stime: u64 = parts.next()?.parse().ok()?;
    Some((pgrp, state, utime.saturating_add(stime)))
}

#[cfg(test)]
pub fn parse_linux_proc_io(io: &str) -> u64 {
    let mut rchar = 0u64;
    let mut wchar = 0u64;
    for line in io.lines() {
        if let Some(v) = line.strip_prefix("rchar:") {
            rchar = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("wchar:") {
            wchar = v.trim().parse().unwrap_or(0);
        }
    }
    rchar.saturating_add(wchar)
}

/// TCP hex state that means data or a handshake is in flight — not LISTEN
/// (servers sitting idle) and not TIME_WAIT/CLOSE.
#[cfg(test)]
pub fn tcp_hex_state_is_inflight(st: &str) -> bool {
    matches!(st, "01" | "02" | "03" | "04" | "05" | "08" | "09" | "0B")
}

/// `/proc/net/tcp` (and tcp6) line → inode if the connection is in-flight.
#[cfg(test)]
pub fn parse_proc_net_tcp_inflight_inode(line: &str) -> Option<u64> {
    let cols: Vec<&str> = line.split_whitespace().collect();
    // sl local rem st tx:rx tr tm->when retrnsmt uid timeout inode
    if cols.len() < 10 || cols[0] == "sl" {
        return None;
    }
    if !tcp_hex_state_is_inflight(cols[3]) {
        return None;
    }
    cols[9].parse().ok()
}

#[cfg(target_os = "linux")]
struct LinuxSnap {
    cpu: u64,
    runnable: bool,
}

#[cfg(target_os = "linux")]
fn linux_pgroup_snapshot(pgid: u32) -> Option<LinuxSnap> {
    let mut cpu = 0u64;
    let mut runnable = false;
    let mut any = false;
    let dir = std::fs::read_dir("/proc").ok()?;
    for ent in dir.flatten() {
        let name = ent.file_name();
        let Some(s) = name.to_str() else { continue };
        if !s.as_bytes().iter().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let _pid: u32 = match s.parse() {
            Ok(p) => p,
            Err(_) => continue,
        };
        let path = ent.path();
        let Ok(stat) = std::fs::read_to_string(path.join("stat")) else {
            continue;
        };
        let Some((pgrp, state, ticks)) = parse_linux_proc_stat(&stat) else {
            continue;
        };
        if pgrp != pgid {
            continue;
        }
        any = true;
        cpu = cpu.saturating_add(ticks);
        // Runnable on CPU only. Disk-sleep (D) and ESTABLISHED-TCP-without-CPU
        // are ordinary short-command idle and go through first+second rounds.
        if state == 'R' {
            runnable = true;
        }
    }
    any.then_some(LinuxSnap { cpu, runnable })
}

/// Two 250ms samples of the process tree. `Unknown` when the platform cannot
/// observe CPU (caller should await-decision if there was output).
pub async fn tree_is_busy(
    pgid: Option<u32>,
    #[cfg(windows)] job: &Option<crate::process_utils::JobHandle>,
) -> BusyKind {
    #[cfg(windows)]
    {
        let _ = pgid;
        let Some(j) = job.as_ref() else {
            return BusyKind::Unknown;
        };
        let Some((c1, _)) = j.cpu_and_io() else {
            return BusyKind::Unknown;
        };
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        let Some((c2, _)) = j.cpu_and_io() else {
            return BusyKind::Unknown;
        };
        // CPU only. Disk/network byte counters must not auto-promote: those
        // commands take the first+second idle path and the model decides.
        return if c2 > c1 { BusyKind::Yes } else { BusyKind::No };
    }
    #[cfg(target_os = "linux")]
    {
        let Some(pgid) = pgid else {
            return BusyKind::Unknown;
        };
        let Some(a) = linux_pgroup_snapshot(pgid) else {
            return BusyKind::Unknown;
        };
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        let Some(b) = linux_pgroup_snapshot(pgid) else {
            return BusyKind::Unknown;
        };
        return if a.runnable || b.runnable || b.cpu > a.cpu {
            BusyKind::Yes
        } else {
            BusyKind::No
        };
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = pgid;
        BusyKind::Unknown
    }
}

pub fn decision_prompt(idle_secs: u64, second_secs: u64, suggested_keyword: &str) -> String {
    format!(
        "{AWAIT_DECISION_MARK}\n\
         This command already printed output, then went silent through first idle \
         ({idle_secs}s) and second-level grace ({second_secs}s). \
         It is STILL RUNNING in this pane.\n\
         If you were running a network-IO or disk-IO command, this likely means the \
         task has timed out — stop the process if unneeded.\n\
         Only if after careful consideration you still believe it is making progress, \
         upgrade it to a temporary long bash with `long_bash_keyword_actions` \
         {{\"action\":\"add\",\"keyword\":\"{suggested_keyword}\"}} \
         (global defaults to false: this session only, survives JeikCode restart on resume).\n\
         Do not start a replacement bash. Output of add stays on this pane."
    )
}

/// 判断输出是否包含运行时真正生成的等待决定协议，而不是任意子串。
/// 普通命令输出、测试名称或日志都可能引用标记本身，不能因此保持假运行态。
pub fn is_await_decision_output(output: &str) -> bool {
    let lines: Vec<&str> = output.lines().collect();
    let mut index = 0;
    while index + 1 < lines.len() {
        if lines[index] != AWAIT_DECISION_MARK {
            index += 1;
            continue;
        }
        let prompt_start = lines[index + 1];
        if !prompt_start.starts_with(
            "This command already printed output, then went silent through first idle ",
        ) {
            index += 1;
            continue;
        }
        let mut saw_running = false;
        for prompt_line in &lines[index + 1..] {
            if *prompt_line == "It is STILL RUNNING in this pane."
                || prompt_line.ends_with(" It is STILL RUNNING in this pane.")
            {
                saw_running = true;
            }
            if saw_running
                && *prompt_line
                    == "Do not start a replacement bash. Output of add stays on this pane."
            {
                return true;
            }
        }
        index += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn await_decision_protocol_requires_the_complete_runtime_prompt() {
        let prompt = decision_prompt(15, 30, "sleep");
        assert!(is_await_decision_output(&prompt));
        assert!(is_await_decision_output(&format!("build log\n{prompt}\n")));
        assert!(is_await_decision_output(&format!(
            "[bash-await-decision]\nIt is STILL RUNNING in this pane.\n{prompt}"
        )));
        assert!(is_await_decision_output(&format!(
            "build log\r\n{}\r\n",
            prompt.replace('\n', "\r\n")
        )));
        assert!(!is_await_decision_output(
            "✔ quoting [bash-await-decision] in a non-bash tool does not keep it running"
        ));
        assert!(!is_await_decision_output(
            "[bash-await-decision]\nPID: 1001"
        ));
        assert!(!is_await_decision_output(
            "[bash-await-decision]\nIt is STILL RUNNING in this pane."
        ));
    }

    #[test]
    fn classify_idle_matrix() {
        use BusyKind::*;
        use IdleAction::*;
        assert_eq!(classify_idle(false, Yes, false), AutoPromote);
        assert_eq!(classify_idle(true, Yes, false), AutoPromote);
        assert_eq!(classify_idle(false, No, false), KillStuck);
        assert_eq!(classify_idle(true, No, false), KillStuck);
        assert_eq!(classify_idle(true, No, true), KillResident);
        // Redirected resident service (`npm run dev >> log 2>&1`) prints
        // nothing, but it is still a foreground server and must be killed.
        assert_eq!(classify_idle(false, No, true), KillResident);
        assert_eq!(classify_idle(true, Unknown, false), KillStuck);
        assert_eq!(classify_idle(false, Unknown, false), KillStuck);
    }

    #[test]
    fn parse_linux_proc_io_sums_rchar_wchar() {
        let io = "rchar: 100\nwchar: 23\nsyscr: 1\nread_bytes: 0\nwrite_bytes: 0\n";
        assert_eq!(parse_linux_proc_io(io), 123);
    }

    #[test]
    fn inflight_tcp_excludes_listen() {
        assert!(tcp_hex_state_is_inflight("01"));
        assert!(tcp_hex_state_is_inflight("02"));
        assert!(!tcp_hex_state_is_inflight("0A"));
        assert!(!tcp_hex_state_is_inflight("06"));
        let line = "   0: 0100007F:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 12345 1";
        assert_eq!(parse_proc_net_tcp_inflight_inode(line), None);
        let est = "   1: 0100007F:0050 0100007F:E24A 01 00000000:00000000 00:00000000 00000000     0        0 99999 1";
        assert_eq!(parse_proc_net_tcp_inflight_inode(est), Some(99999));
    }

    #[test]
    fn parse_linux_stat_extracts_pgrp_state_cpu() {
        // fields 14-15 (utime/stime) sit after state,ppid,pgrp + 8 more.
        let line = "42 (gcc) R 1 42 42 0 -1 0 0 0 0 0 100 50 0 0 0";
        let (pgrp, state, cpu) = parse_linux_proc_stat(line).unwrap();
        assert_eq!(pgrp, 42);
        assert_eq!(state, 'R');
        assert_eq!(cpu, 150);
    }

    #[test]
    fn generic_interpreters_are_not_auto_keyword_material() {
        assert!(is_generic_long_keyword("python"));
        assert!(is_generic_long_keyword("Node"));
        assert!(!is_generic_long_keyword("ninja"));
        assert!(!is_generic_long_keyword("webpack"));
    }

    #[test]
    fn session_sidecar_round_trips_keywords() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sess.bashkw.json");
        let state = BashRuntimeState::new();
        state.bind_session_long_keywords(path.clone(), Vec::new());
        assert!(state.add_live_long_keyword("ninja"));
        assert!(!state.add_live_long_keyword("Ninja"));
        let raw = std::fs::read_to_string(&path).expect("sidecar written");
        assert!(raw.contains("ninja"), "{raw}");
        assert!(state.remove_live_long_keyword("ninja"));
        let raw2 = std::fs::read_to_string(&path).unwrap();
        assert!(!raw2.contains("ninja"), "{raw2}");
    }

    #[test]
    fn runtime_states_isolate_keyword_sidecars() {
        let dir = tempfile::tempdir().unwrap();
        let a_path = dir.path().join("a.bashkw.json");
        let b_path = dir.path().join("b.bashkw.json");
        let a = BashRuntimeState::new();
        let b = BashRuntimeState::new();
        a.bind_session_long_keywords(a_path.clone(), Vec::new());
        b.bind_session_long_keywords(b_path.clone(), Vec::new());

        assert!(a.add_live_long_keyword("ninja"));
        assert_eq!(a.session_long_keywords(), vec!["ninja"]);
        assert!(b.session_long_keywords().is_empty());
        assert!(std::fs::read_to_string(&a_path).unwrap().contains("ninja"));
        assert!(!b_path.exists(), "B sidecar must not be touched by A");
    }

    #[test]
    fn keyword_rebind_replaces_path_and_keywords_as_one_binding() {
        let dir = tempfile::tempdir().unwrap();
        let first_path = dir.path().join("first.bashkw.json");
        let second_path = dir.path().join("second.bashkw.json");
        let state = BashRuntimeState::new();

        state.bind_session_long_keywords(first_path.clone(), Vec::new());
        assert!(state.add_live_long_keyword("first"));
        let first_before = std::fs::read_to_string(&first_path).unwrap();

        state.bind_session_long_keywords(second_path.clone(), vec!["second".into()]);
        assert!(state.add_live_long_keyword("third"));

        assert_eq!(
            std::fs::read_to_string(&first_path).unwrap(),
            first_before,
            "rebind must never flush the new overlay to the old path"
        );
        let second = std::fs::read_to_string(&second_path).unwrap();
        assert!(second.contains("second"), "{second}");
        assert!(second.contains("third"), "{second}");
        assert!(!second.contains("first"), "{second}");
    }

    #[test]
    fn background_alerts_are_runtime_scoped() {
        let a = BashRuntimeState::new();
        let b = BashRuntimeState::new();
        a.push_background_alert(BackgroundAlert {
            pid: 101,
            command: "a-cmd".into(),
            exit_code: Some(1),
            error_tail: "a-error".into(),
        });
        b.push_background_alert(BackgroundAlert {
            pid: 102,
            command: "b-cmd".into(),
            exit_code: Some(2),
            error_tail: "b-error".into(),
        });

        assert_eq!(a.drain_background_alerts()[0].pid, 101);
        assert_eq!(b.drain_background_alerts()[0].pid, 102);
        assert!(a.drain_background_alerts().is_empty());
    }

    fn live(pid: u32, command: &str) -> Arc<LiveBash> {
        Arc::new(LiveBash {
            pid,
            session_id: "test-sess".into(),
            command: command.into(),
            promoted: AtomicBool::new(false),
            second_level: AtomicBool::new(false),
            is_background: AtomicBool::new(true),
            started_at: Instant::now(),
            kill: CancellationToken::new(),
            progress: ProgressSink::default(),
            ring_buffer: Arc::new(Mutex::new(VecDeque::new())),
        })
    }

    #[test]
    fn live_registry_control_is_runtime_scoped() {
        let a = BashRuntimeState::new();
        let b = BashRuntimeState::new();
        let a_task = live(1001, "ninja -C build");
        let b_task = live(1002, "ninja -C build");
        a.register_live_bash(Arc::clone(&a_task));
        b.register_live_bash(Arc::clone(&b_task));

        assert!(b.find_live_bash(1001).is_none());
        assert!(!b.kill_by_pid(1001));
        assert!(!a_task.kill.is_cancelled());
        assert_eq!(a.promote_matching("ninja"), 1);
        assert!(a_task.promoted.load(Ordering::SeqCst));
        assert!(!b_task.promoted.load(Ordering::SeqCst));
        assert_eq!(a.active_background_tasks().len(), 1);
        assert_eq!(b.active_background_tasks().len(), 1);

        assert!(a.kill_by_pid(1001));
        assert!(a_task.kill.is_cancelled());
        assert!(!b_task.kill.is_cancelled());
    }

    #[test]
    fn kill_by_session_id_terminates_only_matching_session() {
        let state = BashRuntimeState::new();
        let s1_task = Arc::new(LiveBash {
            pid: 4001,
            session_id: "session-1".into(),
            command: "python -m uvicorn s1:app".into(),
            promoted: AtomicBool::new(false),
            second_level: AtomicBool::new(false),
            is_background: AtomicBool::new(true),
            started_at: Instant::now(),
            kill: CancellationToken::new(),
            progress: ProgressSink::default(),
            ring_buffer: Arc::new(Mutex::new(VecDeque::new())),
        });
        let s2_task = Arc::new(LiveBash {
            pid: 4002,
            session_id: "session-2".into(),
            command: "python -m uvicorn s2:app".into(),
            promoted: AtomicBool::new(false),
            second_level: AtomicBool::new(false),
            is_background: AtomicBool::new(true),
            started_at: Instant::now(),
            kill: CancellationToken::new(),
            progress: ProgressSink::default(),
            ring_buffer: Arc::new(Mutex::new(VecDeque::new())),
        });

        state.register_live_bash(Arc::clone(&s1_task));
        state.register_live_bash(Arc::clone(&s2_task));

        assert_eq!(state.kill_by_session_id("session-1"), 1);
        assert!(s1_task.kill.is_cancelled());
        assert!(!s2_task.kill.is_cancelled());
        assert!(state.find_live_bash(4001).is_none());
        assert!(state.find_live_bash(4002).is_some());
    }

    #[test]
    fn cancel_foreground_live_bash_exempts_background_tasks() {
        let state = BashRuntimeState::new();
        let mut fg_task = live(2001, "cargo test");
        // Make fg an actual foreground task
        Arc::get_mut(&mut fg_task)
            .unwrap()
            .is_background
            .store(false, Ordering::SeqCst);
        let bg_task = live(2002, "python -m uvicorn main:app");

        state.register_live_bash(Arc::clone(&fg_task));
        state.register_live_bash(Arc::clone(&bg_task));

        // Cancelling foreground only kills fg, leaves bg intact
        assert_eq!(state.cancel_foreground_live_bash(), 1);
        assert!(fg_task.kill.is_cancelled());
        assert!(!bg_task.kill.is_cancelled());

        // cancel_all_live_bash kills all including background
        assert_eq!(state.cancel_all_live_bash(), 2);
        assert!(bg_task.kill.is_cancelled());
    }

    #[test]
    fn cancelling_outgoing_runtime_only_signals_its_own_live_tasks() {
        let outgoing = BashRuntimeState::new();
        let incoming = BashRuntimeState::new();
        let a = live(3001, "server-a");
        let b = live(3002, "server-b");
        let next = live(3003, "server-next");
        outgoing.register_live_bash(Arc::clone(&a));
        outgoing.register_live_bash(Arc::clone(&b));
        incoming.register_live_bash(Arc::clone(&next));

        assert_eq!(outgoing.cancel_all_live_bash(), 2);
        assert!(a.kill.is_cancelled());
        assert!(b.kill.is_cancelled());
        assert!(!next.kill.is_cancelled());
    }

    fn live_bg(pid: u32, command: &str, session_id: &str) -> Arc<LiveBash> {
        Arc::new(LiveBash {
            pid,
            session_id: session_id.into(),
            command: command.into(),
            promoted: AtomicBool::new(false),
            second_level: AtomicBool::new(false),
            is_background: AtomicBool::new(true),
            started_at: Instant::now(),
            kill: CancellationToken::new(),
            progress: ProgressSink::default(),
            ring_buffer: Arc::new(Mutex::new(VecDeque::new())),
        })
    }

    fn live_fg(pid: u32, command: &str, session_id: &str) -> Arc<LiveBash> {
        Arc::new(LiveBash {
            pid,
            session_id: session_id.into(),
            command: command.into(),
            promoted: AtomicBool::new(false),
            second_level: AtomicBool::new(false),
            is_background: AtomicBool::new(false),
            started_at: Instant::now(),
            kill: CancellationToken::new(),
            progress: ProgressSink::default(),
            ring_buffer: Arc::new(Mutex::new(VecDeque::new())),
        })
    }

    /// Regression: session A's Stop used to cancel every foreground task in the
    /// process-global registry, instantly killing session B's `run_command` with
    /// `[task was canceled by bash kill tool]`.
    #[test]
    fn stop_of_one_session_never_kills_another_sessions_foreground() {
        let a = Arc::new(BashRuntimeState::new());
        let b = Arc::new(BashRuntimeState::new());
        a.bind_session("regression-stop-session-a");
        b.bind_session("regression-stop-session-b");
        let a_fg = live_fg(7001, "cargo test", "regression-stop-session-a");
        let b_fg = live_fg(7002, "cargo test", "regression-stop-session-b");
        a.register_live_bash(Arc::clone(&a_fg));
        b.register_live_bash(Arc::clone(&b_fg));

        assert_eq!(a.cancel_foreground_live_bash(), 1);
        assert!(a_fg.kill.is_cancelled());
        assert!(
            !b_fg.kill.is_cancelled(),
            "A's stop must not kill B's foreground command"
        );
    }

    #[test]
    fn session_scoped_cancel_routes_to_the_owning_runtime_state() {
        let owner = Arc::new(BashRuntimeState::new());
        owner.bind_session("regression-routed-session");
        let fg = live_fg(7101, "cargo build", "regression-routed-session");
        owner.register_live_bash(Arc::clone(&fg));

        assert_eq!(
            cancel_foreground_live_bash_for_session("regression-unrelated-session"),
            0
        );
        assert!(!fg.kill.is_cancelled());

        assert_eq!(
            cancel_foreground_live_bash_for_session("regression-routed-session"),
            1
        );
        assert!(fg.kill.is_cancelled());
    }

    #[test]
    fn session_delete_routes_to_the_owning_state_only() {
        let a = Arc::new(BashRuntimeState::new());
        let b = Arc::new(BashRuntimeState::new());
        a.bind_session("regression-delete-session-a");
        b.bind_session("regression-delete-session-b");
        let a_bg = live_bg(
            7201,
            "python -m uvicorn a:app",
            "regression-delete-session-a",
        );
        let b_bg = live_bg(
            7202,
            "python -m uvicorn b:app",
            "regression-delete-session-b",
        );
        a.register_live_bash(Arc::clone(&a_bg));
        b.register_live_bash(Arc::clone(&b_bg));

        assert_eq!(kill_by_session_id("regression-delete-session-a"), 1);
        assert!(a_bg.kill.is_cancelled());
        assert!(!b_bg.kill.is_cancelled());
        assert!(a.find_live_bash(7201).is_none());
        assert!(b.find_live_bash(7202).is_some());
    }

    #[test]
    fn keyword_is_whole_word() {
        assert!(command_matches_keyword("systemctl status foo", "status"));
        assert!(command_matches_keyword("./ninja -C build", "ninja"));
        assert!(!command_matches_keyword("cat file", "a"));
        assert!(!command_matches_keyword("catch me", "cat"));
        assert!(command_matches_keyword("CAT file", "cat"));
    }
}
