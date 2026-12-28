//! Live bash registry, session-scoped process tracking, process-tree vitals
//! sampling, and exit classification.

use crate::tools::bash_log::sanitize_session_component;
use jeikcode_kernel::task_coordinator::{CancelScope, TaskCoordinator};
use jeikcode_kernel::tool::{ProgressSink, TaskExitReason, TaskKind};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

/// One canonical, copy-pasteable recipe for stopping a background task by PID.
pub fn stop_hint(pid: u32) -> String {
    if cfg!(windows) {
        format!("`taskkill /F /T /PID {pid}`")
    } else {
        format!("`kill -TERM -{pid}`")
    }
}

/// 进程在 `BashRuntimeState` 内的生命周期阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveTaskPhase {
    ForegroundInitial,
    Background(TaskKind),
    DrainingExit,
}

/// 停止请求来源：必须与自然退出、外部强杀严格区分，先占位者生效。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum StopOrigin {
    Agent = 1,
    User = 2,
}

impl StopOrigin {
    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Agent),
            2 => Some(Self::User),
            _ => None,
        }
    }
}

/// 后台任务真实收口结果（供 `task_ctl` 同步确认进程结束，不再依赖 round 边界事件）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskTerminalOutcome {
    pub reason: TaskExitReason,
    pub duration_secs: u64,
}

/// 构建 per-task 终态广播通道（无接收者时 `send_replace` 仍可写入，后续订阅者立即可见）。
pub fn new_terminal_channel() -> watch::Sender<Option<TaskTerminalOutcome>> {
    watch::channel(None::<TaskTerminalOutcome>).0
}

/// 构建 per-task 日志/状态修订号通道（`watch<u64>` 天然合并高频输出且不丢变更）。
pub fn new_log_rev_channel() -> watch::Sender<u64> {
    watch::channel(0u64).0
}

/// Which child stream a decoded log chunk came from. Used to keep partial
/// lines separate so `total_lines_emitted` counts complete lines only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogStream {
    Stdout,
    Stderr,
}

const LOG_LINE_PENDING_MAX_BYTES: usize = 64 * 1024;

pub struct LiveBash {
    pub task_id: String,
    pub pid: u32,
    pub session_id: String,
    pub command: String,
    pub phase: Mutex<LiveTaskPhase>,
    pub log_path: RwLock<Option<String>>,
    pub total_lines_emitted: AtomicU64,
    pub last_reported_line: AtomicU64,
    pub hard_limit_secs: u64,
    pub started_at_ms: u64,
    /// 0=未请求停止，1=AgentStop，2=UserStop；由首个停止请求原子占位。
    pub stop_origin: AtomicU8,
    pub timed_out: AtomicBool,
    pub started_at: Instant,
    pub kill: CancellationToken,
    /// 「立即发送」或 API 抢占触发时用于提前将 `<20s` 前台命令升入后台看板，而不杀死进程。
    pub early_promote: CancellationToken,
    pub progress: ProgressSink,
    pub ring_buffer: Arc<Mutex<VecDeque<String>>>,
    /// 任务真实收口时写入终态；`task_ctl` 订阅该通道同步确认停止。
    pub terminal_tx: watch::Sender<Option<TaskTerminalOutcome>>,
    /// 任务输出、阶段或输入归属变化时递增；供 WebUI `/stream/ws` 与 TUI `TasksModal` 事件驱动刷新。
    pub log_rev_tx: watch::Sender<u64>,
    /// 半行缓冲：Chunk 解码可能把一行拆成多个片段，只有凑到 `\n` 才落一条
    /// 完整逻辑行，避免增量行数与区间虚高。
    pub stdout_log_pending: Mutex<String>,
    pub stderr_log_pending: Mutex<String>,
}

impl LiveBash {
    /// 原子占位停止来源；已存在来源时保持先到者，避免 Agent 覆盖用户停止等竞态。
    pub fn claim_stop_origin(&self, origin: StopOrigin) -> StopOrigin {
        match self.stop_origin.compare_exchange(
            0,
            origin.as_u8(),
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) => origin,
            Err(existing) => StopOrigin::from_u8(existing).unwrap_or(origin),
        }
    }

    pub fn stop_origin(&self) -> Option<StopOrigin> {
        StopOrigin::from_u8(self.stop_origin.load(Ordering::SeqCst))
    }

    pub fn subscribe_terminal(&self) -> watch::Receiver<Option<TaskTerminalOutcome>> {
        self.terminal_tx.subscribe()
    }

    pub fn publish_terminal(&self, reason: TaskExitReason, duration_secs: u64) {
        let _ = self.terminal_tx.send_replace(Some(TaskTerminalOutcome {
            reason,
            duration_secs,
        }));
        self.bump_log_rev();
    }

    pub fn bump_log_rev(&self) {
        self.log_rev_tx
            .send_modify(|rev| *rev = rev.wrapping_add(1));
    }

    pub fn subscribe_log_rev(&self) -> watch::Receiver<u64> {
        self.log_rev_tx.subscribe()
    }

    pub fn current_log_rev(&self) -> u64 {
        *self.log_rev_tx.borrow()
    }

    pub fn current_phase(&self) -> LiveTaskPhase {
        *self.phase.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn background_kind(&self) -> Option<TaskKind> {
        match self.current_phase() {
            LiveTaskPhase::Background(kind) => Some(kind),
            LiveTaskPhase::ForegroundInitial | LiveTaskPhase::DrainingExit => None,
        }
    }

    /// 切换阶段为可管理的后台运行态并登记磁盘日志路径。
    pub fn promote_to_background(&self, kind: TaskKind, log_path: impl Into<String>) {
        *self.log_path.write().unwrap_or_else(|e| e.into_inner()) = Some(log_path.into());
        let mut phase = self.phase.lock().unwrap_or_else(|e| e.into_inner());
        let promoted = if !matches!(*phase, LiveTaskPhase::DrainingExit) {
            *phase = LiveTaskPhase::Background(kind);
            true
        } else {
            false
        };
        drop(phase);
        if promoted && !self.session_id.trim().is_empty() {
            notify_tasks_changed(&self.session_id);
        }
        if promoted {
            self.bump_log_rev();
        }
    }

    /// 原子认领退出排空资格：首个调用方返回 `true`，后续重复进入返回 `false`。
    pub fn mark_draining_exit(&self) -> bool {
        let mut phase = self.phase.lock().unwrap_or_else(|e| e.into_inner());
        let marked = if matches!(*phase, LiveTaskPhase::DrainingExit) {
            false
        } else {
            *phase = LiveTaskPhase::DrainingExit;
            true
        };
        drop(phase);
        if marked {
            self.bump_log_rev();
        }
        marked
    }

    pub fn log_path(&self) -> Option<String> {
        self.log_path
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn push_log_line(&self, line: &str) {
        self.total_lines_emitted.fetch_add(1, Ordering::SeqCst);
        let mut g = self.ring_buffer.lock().unwrap_or_else(|e| e.into_inner());
        if g.len() >= crate::tools::bash_log::MAX_LOG_LINES {
            g.pop_front();
        }
        g.push_back(line.to_string());
        drop(g);
        self.bump_log_rev();
    }

    /// Feed a decoded output chunk into the logical-line splitter. Only complete
    /// newline-terminated lines increment `total_lines_emitted`; a trailing
    /// partial line waits in the stream-specific pending buffer for the next
    /// chunk (bounded to avoid unbounded growth on carriage-return progress).
    pub fn push_log_chunk(&self, stream: LogStream, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        let pending_mutex = match stream {
            LogStream::Stdout => &self.stdout_log_pending,
            LogStream::Stderr => &self.stderr_log_pending,
        };
        let mut pending = pending_mutex.lock().unwrap_or_else(|e| e.into_inner());
        pending.push_str(chunk);
        let mut ready = Vec::new();
        while let Some(pos) = pending.find('\n') {
            let mut line: String = pending.drain(..=pos).collect();
            line.pop();
            if line.ends_with('\r') {
                line.pop();
            }
            ready.push(line);
        }
        let overflow = if pending.len() > LOG_LINE_PENDING_MAX_BYTES {
            let mut line = std::mem::take(&mut *pending);
            if line.ends_with('\r') {
                line.pop();
            }
            Some(line)
        } else {
            None
        };
        drop(pending);
        for line in ready {
            self.push_log_line(&line);
        }
        if let Some(line) = overflow {
            self.push_log_line(&line);
        }
    }

    /// Flush any unterminated trailing lines at stream end (EOF / process exit).
    pub fn flush_log_chunks(&self) {
        let mut ready = Vec::new();
        for pending_mutex in [&self.stdout_log_pending, &self.stderr_log_pending] {
            let mut pending = pending_mutex.lock().unwrap_or_else(|e| e.into_inner());
            if !pending.is_empty() {
                let mut line = std::mem::take(&mut *pending);
                if line.ends_with('\r') {
                    line.pop();
                }
                ready.push(line);
            }
        }
        for line in ready {
            self.push_log_line(&line);
        }
    }

    /// Mark all lines emitted so far as already reported to the model (e.g. the
    /// 20s promotion snapshot / explicit background initial output). Later
    /// incremental pulses and terminal tails include only newer lines.
    pub fn seed_reported_cursor(&self) {
        let total = self.total_lines_emitted.load(Ordering::SeqCst);
        self.last_reported_line.store(total, Ordering::SeqCst);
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

    /// 消费上次巡检/汇报以来的新增逻辑行，返回 `(prev_line, total_lines, tail_slice)`。
    pub fn delta_tail_since_last_report(&self, max_lines: usize) -> (u64, u64, Vec<String>) {
        let total = self.total_lines_emitted.load(Ordering::SeqCst);
        let prev = self.last_reported_line.swap(total, Ordering::SeqCst);
        let delta = total.saturating_sub(prev) as usize;
        let take_n = delta.min(max_lines);
        let slice = if take_n == 0 {
            Vec::new()
        } else {
            self.tail_logs(take_n)
        };
        (prev, total, slice)
    }
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Clone, Copy, Default)]
struct PtyPulseCursor {
    output_offset: u64,
    input_seq: u64,
    agent_input: u64,
    user_input: u64,
}

const PTY_OUTPUT_EXCERPT_BYTES: usize = 1200;
const PTY_INPUT_PREVIEW_MAX_EVENTS: usize = 4;
const PTY_PULSE_SUMMARY_MAX_BYTES: usize = 4096;

/// Mutable bash runtime state owned by one CodingRuntime (or isolated child subagent).
#[derive(Default)]
pub struct BashRuntimeState {
    registry: Mutex<Vec<Arc<LiveBash>>>,
    session_id: RwLock<Option<String>>,
    /// 可选关联的会话级并发调度器（由 CodingParts 绑定；隔离子 Agent 禁止绑定）。
    coordinator: RwLock<Option<Arc<TaskCoordinator>>>,
    /// 可选关联的 `.tasks.json` 任务账本路径与当前 Daemon `boot_id`。
    task_ledger: RwLock<Option<(std::path::PathBuf, String)>>,
    /// Windows 作业对象弱引用映射：按 PID 绑定，零延后 `KILL_ON_JOB_CLOSE` 生命周期，专供周期巡检读取 CPU/I/O 与进程树数。
    #[cfg(windows)]
    windows_jobs: Mutex<HashMap<u32, Weak<crate::process_utils::JobHandle>>>,
    /// 上一次巡检/提升记录的累积 `(cpu_units, io_bytes)` 基线（按 `task_id` 索引），用于计算整段周期增量。
    last_pulse_totals: Mutex<HashMap<String, (u64, u64)>>,
    /// Per-PTY pulse cursor: last output offset, input event seq, and input byte totals.
    pty_pulse_cursors: Mutex<HashMap<String, PtyPulseCursor>>,
    /// 子 Agent 受限隔离标记：结构上禁止写入 `session_state_index` 或升入父级后台托管。
    child_isolated: bool,
}

/// Process-wide `session id -> owning runtime state` index (weak handles only).
fn session_state_index() -> &'static Mutex<HashMap<String, Weak<BashRuntimeState>>> {
    static INDEX: OnceLock<Mutex<HashMap<String, Weak<BashRuntimeState>>>> = OnceLock::new();
    INDEX.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Run `f` against the runtime state bound to `session_id`, if it is still alive.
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

/// 供 `bash_log::enforce_global_lru_pool` 校验活跃租约：若该 PID 或对应清洗后会话仍在活跃登记中则免疫淘汰。
pub fn has_active_session_or_pid(sanitized_session: &str, pid: u32) -> bool {
    let states: Vec<Arc<BashRuntimeState>> = {
        let mut index = session_state_index()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        index.retain(|_, weak| weak.strong_count() > 0);
        index.values().filter_map(Weak::upgrade).collect()
    };
    for st in states {
        if let Some(sid) = st.session_id() {
            if sanitize_session_component(&sid) == sanitized_session {
                return true;
            }
        }
        let reg = st.registry.lock().unwrap_or_else(|e| e.into_inner());
        if reg
            .iter()
            .any(|e| e.pid == pid && !matches!(e.current_phase(), LiveTaskPhase::DrainingExit))
        {
            return true;
        }
    }
    false
}

impl BashRuntimeState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 构造受限子 Agent 专用运行态：无 `session_id`、结构上禁止登记 `session_state_index`，且关闭后台脱离提升。
    pub fn child_isolated() -> Self {
        Self {
            registry: Mutex::new(Vec::new()),
            session_id: RwLock::new(None),
            coordinator: RwLock::new(None),
            task_ledger: RwLock::new(None),
            #[cfg(windows)]
            windows_jobs: Mutex::new(HashMap::new()),
            last_pulse_totals: Mutex::new(HashMap::new()),
            pty_pulse_cursors: Mutex::new(HashMap::new()),
            child_isolated: true,
        }
    }

    pub fn attach_task_ledger(&self, path: std::path::PathBuf, daemon_boot_id: impl Into<String>) {
        if self.child_isolated {
            return;
        }
        *self.task_ledger.write().unwrap_or_else(|e| e.into_inner()) =
            Some((path, daemon_boot_id.into()));
    }

    pub fn task_ledger_binding(&self) -> Option<(std::path::PathBuf, String)> {
        if self.child_isolated {
            None
        } else {
            self.task_ledger
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }
    }

    pub fn attach_coordinator(&self, coord: Arc<TaskCoordinator>) {
        if self.child_isolated {
            return;
        }
        *self.coordinator.write().unwrap_or_else(|e| e.into_inner()) = Some(coord);
    }

    pub fn coordinator(&self) -> Option<Arc<TaskCoordinator>> {
        if self.child_isolated {
            None
        } else {
            self.coordinator
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }
    }

    pub fn is_child_isolated(&self) -> bool {
        self.child_isolated
    }

    pub fn set_session_id(&self, session_id: impl Into<String>) {
        if self.child_isolated {
            return;
        }
        *self.session_id.write().unwrap_or_else(|e| e.into_inner()) = Some(session_id.into());
    }

    /// Bind this state to `session_id` and publish a weak handle in the process-wide session index.
    pub fn bind_session(self: &Arc<Self>, session_id: impl Into<String>) {
        if self.child_isolated {
            return;
        }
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
        let mut removed_ids = Vec::new();
        for entry in snapshot {
            if entry.session_id == session_id {
                entry.claim_stop_origin(StopOrigin::User);
                entry.kill.cancel();
                removed_ids.push(entry.task_id.clone());
                count += 1;
            }
        }
        self.registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|e| e.session_id != session_id);
        if !removed_ids.is_empty() {
            let mut totals = self
                .last_pulse_totals
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut pty_cursors = self
                .pty_pulse_cursors
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for tid in removed_ids {
                totals.remove(&tid);
                pty_cursors.remove(&tid);
            }
        }
        count
    }

    /// 登记 Windows 作业对象弱引用，用于后台定期巡检读取树级 CPU/I/O（不延长 Drop 回收时机）。
    #[cfg(windows)]
    pub fn attach_job_handle(&self, pid: u32, job: &Arc<crate::process_utils::JobHandle>) {
        if pid == 0 {
            return;
        }
        let mut jobs = self.windows_jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.retain(|_, w| w.strong_count() > 0);
        jobs.insert(pid, Arc::downgrade(job));
    }

    pub fn register_live_bash(&self, entry: Arc<LiveBash>) {
        let sid = entry.session_id.clone();
        self.registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(entry);
        if !sid.trim().is_empty() {
            notify_tasks_changed(&sid);
        }
    }

    pub fn unregister_live_bash(&self, pid: u32) {
        let mut reg = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        let removed_entries: Vec<(String, String)> = reg
            .iter()
            .filter(|e| e.pid == pid)
            .map(|e| (e.task_id.clone(), e.session_id.clone()))
            .collect();
        reg.retain(|e| e.pid != pid);
        drop(reg);
        #[cfg(windows)]
        {
            self.windows_jobs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&pid);
        }
        if !removed_entries.is_empty() {
            let mut totals = self
                .last_pulse_totals
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut pty_cursors = self
                .pty_pulse_cursors
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut notified_sessions = std::collections::HashSet::new();
            for (tid, sid) in removed_entries {
                totals.remove(&tid);
                pty_cursors.remove(&tid);
                if !sid.trim().is_empty() && notified_sessions.insert(sid.clone()) {
                    notify_tasks_changed(&sid);
                }
            }
        }
    }

    /// 当前仍登记在本运行态内的活跃 `LiveBash` 数量（只读，供闲置回收与内存探针使用）。
    pub fn live_process_count(&self) -> usize {
        self.registry
            .try_lock()
            .map(|guard| guard.len())
            .unwrap_or(1)
    }

    /// 返回当前运行态中所有仍在后台执行的任务（含 20s 升级的前台托管与 `run_mode="service"` 常驻服务）。
    pub fn active_background_tasks(&self) -> Vec<ActiveBackgroundTask> {
        let snapshot: Vec<Arc<LiveBash>> = self
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        snapshot
            .into_iter()
            .filter_map(|e| {
                let kind = e.background_kind()?;
                let pty = crate::tools::bash_pty::lookup(&e.task_id);
                Some(ActiveBackgroundTask {
                    task_id: e.task_id.clone(),
                    kind,
                    pid: e.pid,
                    command: e.command.clone(),
                    uptime_secs: e.started_at.elapsed().as_secs(),
                    log_path: e.log_path().unwrap_or_default(),
                    hard_limit_secs: e.hard_limit_secs,
                    started_at_ms: e.started_at_ms,
                    pty: pty.is_some(),
                    input_owner: pty.as_ref().map(|session| {
                        if kind == TaskKind::UserHandoff || session.user_input_takeover() {
                            "user".to_string()
                        } else {
                            "agent".to_string()
                        }
                    }),
                    owner_epoch: pty.as_ref().map_or(0, |session| session.owner_epoch()),
                })
            })
            .collect()
    }

    pub fn seed_pty_pulse_cursor(
        &self,
        task_id: &str,
        output_offset: u64,
        input_seq: u64,
        agent_input: u64,
        user_input: u64,
    ) {
        self.pty_pulse_cursors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                task_id.to_string(),
                PtyPulseCursor {
                    output_offset,
                    input_seq,
                    agent_input,
                    user_input,
                },
            );
    }

    /// 检查自上次 PTY 采样游标推进后是否存在尚未上报的新输出字节。
    pub fn has_unreported_pty_output(&self, task_id: &str, output_end: u64) -> bool {
        self.pty_pulse_cursors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(task_id)
            .map_or(true, |cursor| output_end > cursor.output_offset)
    }

    fn pty_pulse_delta(
        &self,
        task_id: &str,
        output_end: u64,
        input_seq: u64,
        agent_total: u64,
        user_total: u64,
    ) -> (u64, u64, u64, u64, u64) {
        let mut cursors = self
            .pty_pulse_cursors
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev = cursors.get(task_id).copied().unwrap_or(PtyPulseCursor {
            output_offset: output_end,
            input_seq,
            agent_input: agent_total,
            user_input: user_total,
        });
        let out_delta = output_end.saturating_sub(prev.output_offset);
        let agent_delta = agent_total.saturating_sub(prev.agent_input);
        let user_delta = user_total.saturating_sub(prev.user_input);
        cursors.insert(
            task_id.to_string(),
            PtyPulseCursor {
                output_offset: output_end,
                input_seq,
                agent_input: agent_total,
                user_input: user_total,
            },
        );
        (
            prev.output_offset,
            out_delta,
            agent_delta,
            user_delta,
            prev.input_seq,
        )
    }

    /// Build the model-facing PTY progress/update summary without repeating the command.
    pub fn sample_pty_progress_summary(
        &self,
        task_id: &str,
        _kind: TaskKind,
        elapsed_secs: u64,
        pid: u32,
        log_path: Option<&str>,
        vitals_line: Option<&str>,
    ) -> Option<(String, String, bool)> {
        let session = crate::tools::bash_pty::lookup(task_id)?;
        let (state, state_detail) = match session.exit_state() {
            crate::tools::bash_pty::PtyExitState::Running => (
                "running".to_string(),
                "running (outer process; check tail output for prompt)".to_string(),
            ),
            crate::tools::bash_pty::PtyExitState::Exited { code: Some(code) } => {
                let s = format!("exited (code {code})");
                (s.clone(), s)
            }
            crate::tools::bash_pty::PtyExitState::Exited { code: None } => {
                let s = "exited (code unknown)".to_string();
                (s.clone(), s)
            }
        };
        let output_end = session.output_end_offset();
        let input_seq = session.input_seq();
        let (agent_total, user_total) = session.input_totals();
        let (prev_output, out_delta, agent_delta, user_delta, prev_input_seq) =
            self.pty_pulse_delta(task_id, output_end, input_seq, agent_total, user_total);
        let had_delta = out_delta > 0 || agent_delta > 0 || user_delta > 0;
        let elapsed = jeikcode_kernel::task_coordinator::format_duration_compact(elapsed_secs);
        let log_display = log_path.unwrap_or("(in-memory log only)");
        let input_summary = match (agent_delta > 0, user_delta > 0) {
            (false, false) => "no new input".to_string(),
            (true, false) => format!("you +{agent_delta} bytes input"),
            (false, true) => format!("user +{user_delta} bytes input"),
            (true, true) => {
                format!("you +{agent_delta} bytes, user +{user_delta} bytes input")
            }
        };
        let output_summary = if out_delta == 0 {
            "no new output".to_string()
        } else {
            format!("+{out_delta} bytes output")
        };
        let progress_summary = format!(
            "Task [{task_id}] PTY {state} for {elapsed} (PID {pid}), {input_summary}, {output_summary}."
        );
        let mut summary = format!(
            "- Task [{task_id}] | PTY | PID {pid} | Elapsed {elapsed} | Log: `{log_display}`\n  - PTY State: {state_detail}\n"
        );
        let input_events = session.input_events_since(prev_input_seq);
        if input_events.is_empty() {
            summary.push_str("  - Input Since Last Check: no new input\n");
        } else {
            summary.push_str("  - Input Since Last Check:\n");
            let start = input_events
                .len()
                .saturating_sub(PTY_INPUT_PREVIEW_MAX_EVENTS);
            if start > 0 {
                summary.push_str(&format!("    - ... {} earlier input(s) omitted\n", start));
            }
            for event in &input_events[start..] {
                let source = match event.source {
                    crate::tools::bash_pty::PtyInputSource::Agent => "you",
                    crate::tools::bash_pty::PtyInputSource::User => "user",
                };
                match event.preview.as_deref() {
                    Some(preview) => {
                        summary.push_str(&format!(
                            "    - {source} +{} bytes: `{preview}`\n",
                            event.bytes
                        ));
                    }
                    None => {
                        summary.push_str(&format!(
                            "    - {source} +{} bytes: <redacted>\n",
                            event.bytes
                        ));
                    }
                }
            }
        }
        if out_delta == 0 {
            summary.push_str("  - Output Since Last Check: no new output\n");
        } else {
            let excerpt_start = if out_delta > PTY_OUTPUT_EXCERPT_BYTES as u64 {
                output_end.saturating_sub(PTY_OUTPUT_EXCERPT_BYTES as u64)
            } else {
                prev_output
            };
            let slice = session.output_since(Some(excerpt_start), PTY_OUTPUT_EXCERPT_BYTES);
            let total_lines = self
                .find_live_bash_by_task_id(task_id)
                .map(|live| live.total_lines_emitted.load(Ordering::SeqCst))
                .unwrap_or(0);
            let read_hint = if total_lines > 0 {
                let tail_start = total_lines.saturating_sub(120).max(1);
                format!(
                    "read the raw Log Path near line {tail_start} of {total_lines} if the full range is needed"
                )
            } else {
                "read the raw Log Path if the full range is needed".to_string()
            };
            let byte_truncated = out_delta > PTY_OUTPUT_EXCERPT_BYTES as u64;
            let truncated_note = if byte_truncated {
                format!("; showing latest {PTY_OUTPUT_EXCERPT_BYTES} bytes; {read_hint}")
            } else {
                String::new()
            };
            summary.push_str(&format!(
                "  - Output Since Last Check: +{out_delta} bytes{truncated_note}:\n"
            ));
            let trimmed = slice.data.trim_end_matches(['\r', '\n']);
            if trimmed.trim().is_empty() {
                summary.push_str("    (output contains only whitespace/control bytes)\n");
            } else {
                let lines: Vec<&str> = trimmed.lines().collect();
                let line_start = lines.len().saturating_sub(12);
                if line_start > 0 {
                    if byte_truncated {
                        summary
                            .push_str(&format!("    ... {} earlier line(s) omitted\n", line_start));
                    } else {
                        summary.push_str(&format!(
                            "    ... {} earlier line(s) omitted; {read_hint}\n",
                            line_start
                        ));
                    }
                }
                for line in &lines[line_start..] {
                    let clean = line.trim_end_matches('\r');
                    let limited: String = if clean.chars().count() > 300 {
                        let mut out: String = clean.chars().take(299).collect();
                        out.push('…');
                        out
                    } else {
                        clean.to_string()
                    };
                    summary.push_str("    ");
                    summary.push_str(&limited);
                    summary.push('\n');
                }
            }
        }
        if let Some(vitals) = vitals_line {
            summary.push_str(&format!("  - Process Vitals: {vitals}\n"));
        }
        let mut summary = summary.trim_end().to_string();
        if summary.len() > PTY_PULSE_SUMMARY_MAX_BYTES {
            const MARKER: &str =
                "\n  - [snapshot truncated to fit context budget; read the raw Log Path for full output]";
            let budget = PTY_PULSE_SUMMARY_MAX_BYTES.saturating_sub(MARKER.len());
            let mut cut = budget;
            while cut > 0 && !summary.is_char_boundary(cut) {
                cut -= 1;
            }
            summary.truncate(cut);
            summary.push_str(MARKER);
        }
        Some((progress_summary, summary, had_delta))
    }

    /// 生成用户连续操作交还 Agent 时的分段累计摘要：每条用户输入后紧跟该步对应的
    /// PTY 增量输出尾部 5 行，并同步推进 pulse 与 user_report 游标避免重复上报。
    pub fn build_user_pty_handoff_report(
        &self,
        task_id: &str,
        kind: TaskKind,
        elapsed_secs: u64,
        pid: u32,
        log_path: Option<&str>,
    ) -> Option<jeikcode_kernel::task_coordinator::InterruptEvent> {
        let live = self.find_live_bash_by_task_id(task_id)?;
        let session = crate::tools::bash_pty::lookup(task_id)?;
        let (baseline_seq, baseline_offset) = session.user_report_baseline();
        let output_end = session.output_end_offset();
        let input_seq = session.input_seq();
        let (agent_total, user_total) = session.input_totals();
        let user_events: Vec<_> = session
            .input_events_since(baseline_seq)
            .into_iter()
            .filter(|e| e.source == crate::tools::bash_pty::PtyInputSource::User)
            .collect();
        session.advance_user_report_baseline(input_seq, output_end);
        let _ = self.pty_pulse_delta(task_id, output_end, input_seq, agent_total, user_total);

        let elapsed = jeikcode_kernel::task_coordinator::format_duration_compact(elapsed_secs);
        let log_display = log_path.unwrap_or("(in-memory log only)");
        let format_tail = |raw: &str| -> String {
            let trimmed = raw.trim_end_matches(['\r', '\n']);
            if trimmed.trim().is_empty() {
                return String::new();
            }
            let lines: Vec<&str> = trimmed.lines().collect();
            let start = lines.len().saturating_sub(5);
            let mut out = String::new();
            for line in &lines[start..] {
                let clean = line.trim_end_matches('\r');
                let limited: String = if clean.chars().count() > 300 {
                    let mut s: String = clean.chars().take(299).collect();
                    s.push('…');
                    s
                } else {
                    clean.to_string()
                };
                out.push_str("      ");
                out.push_str(&limited);
                out.push('\n');
            }
            out
        };

        let mut summary = format!(
            "- Task [{task_id}] | PTY | PID {pid} | Elapsed {elapsed} | Log: `{log_display}`\n"
        );
        const RETURNED_NOTICE: &str =
            "The user has finished interacting and returned control to you.";
        let progress_summary = if user_events.is_empty() {
            summary.push_str("  - Input Log: no new user input\n");
            let tail = session.output_range(baseline_offset, output_end, PTY_OUTPUT_EXCERPT_BYTES);
            let formatted = format_tail(&tail);
            if !formatted.is_empty() {
                summary.push_str("  - pty delta output (last 5 lines):\n");
                summary.push_str(&formatted);
            }
            format!(
                "Task [{task_id}] PTY returned to you with no new user input. {RETURNED_NOTICE}"
            )
        } else {
            summary.push_str("  - Input Log:\n");
            let start = user_events
                .len()
                .saturating_sub(PTY_INPUT_PREVIEW_MAX_EVENTS);
            if start > 0 {
                summary.push_str(&format!("    - ... {} earlier input(s) omitted\n", start));
            }
            for (idx, event) in user_events[start..].iter().enumerate() {
                let input_label = event.preview.as_deref().unwrap_or("<redacted>");
                summary.push_str(&format!("    - user: {input_label}\n"));
                let next_offset = user_events[start..]
                    .get(idx + 1)
                    .map(|next| next.output_offset_before)
                    .unwrap_or(output_end);
                let seg = session.output_range(
                    event.output_offset_before,
                    next_offset,
                    PTY_OUTPUT_EXCERPT_BYTES,
                );
                let formatted = format_tail(&seg);
                if formatted.is_empty() {
                    summary.push_str("      pty delta output (last 5 lines): (no new output)\n");
                } else {
                    summary.push_str("      pty delta output (last 5 lines):\n");
                    summary.push_str(&formatted);
                }
            }
            format!(
                "Task [{task_id}] PTY returned to you with {} user input(s). {RETURNED_NOTICE}",
                user_events.len()
            )
        };
        summary.push_str("  - Control: ");
        summary.push_str(RETURNED_NOTICE);
        if summary.len() > PTY_PULSE_SUMMARY_MAX_BYTES {
            const MARKER: &str =
                "\n  - [snapshot truncated to fit context budget; read the raw Log Path for full output]";
            let budget = PTY_PULSE_SUMMARY_MAX_BYTES.saturating_sub(MARKER.len());
            let mut cut = budget;
            while cut > 0 && !summary.is_char_boundary(cut) {
                cut -= 1;
            }
            summary.truncate(cut);
            summary.push_str(MARKER);
        }
        Some(jeikcode_kernel::task_coordinator::InterruptEvent {
            task_id: live.task_id.clone(),
            kind,
            pty: true,
            input_owner: Some("agent".to_string()),
            event_kind: jeikcode_kernel::task_coordinator::SystemEventKind::TaskUpdate,
            command: live.command.clone(),
            exit_code: None,
            duration_secs: elapsed_secs,
            log_path: log_path.map(str::to_string),
            summary_text: summary,
            error_snippet: None,
            progress_summary: Some(progress_summary),
            is_terminal: false,
        })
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

    pub fn find_live_bash_by_task_id(&self, task_id: &str) -> Option<Arc<LiveBash>> {
        let target = task_id.trim();
        if target.is_empty() {
            return None;
        }
        self.registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|e| e.task_id == target)
            .cloned()
    }

    pub fn kill_by_task_id(&self, task_id: &str) -> Option<Arc<LiveBash>> {
        let entry = self.find_live_bash_by_task_id(task_id)?;
        // 已进入 DrainingExit 说明进程已自然退出或已在收口，不能再把来源改写成 AgentStop。
        if !matches!(entry.current_phase(), LiveTaskPhase::DrainingExit) {
            entry.claim_stop_origin(StopOrigin::Agent);
            entry.kill.cancel();
        }
        Some(entry)
    }

    pub fn kill_by_pid(&self, pid: u32) -> bool {
        if let Some(e) = self.find_live_bash(pid) {
            if !matches!(e.current_phase(), LiveTaskPhase::DrainingExit) {
                e.claim_stop_origin(StopOrigin::User);
                e.kill.cancel();
            }
            true
        } else {
            false
        }
    }

    fn entry_is_alive(&self, entry: &LiveBash) -> bool {
        #[cfg(windows)]
        {
            let job = self
                .windows_jobs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&entry.pid)
                .and_then(Weak::upgrade);
            if let Some(job) = job {
                if let Some(active) = job.active_processes() {
                    return active > 0;
                }
            }
            return crate::process_utils::pid_is_alive(entry.pid);
        }
        #[cfg(unix)]
        {
            if entry.pid == 0 {
                return false;
            }
            return crate::process_utils::pgroup_is_alive(entry.pid)
                || crate::process_utils::pid_is_alive(entry.pid);
        }
        #[cfg(not(any(windows, unix)))]
        {
            crate::process_utils::pid_is_alive(entry.pid)
        }
    }

    /// 真实存活探针：优先按 Job Object / 进程组检查，避免把已退出但仍在排管道的任务误判为存活。
    pub fn task_is_alive(&self, task_id: &str) -> bool {
        self.find_live_bash_by_task_id(task_id)
            .is_some_and(|entry| self.entry_is_alive(&entry))
    }

    /// 强制终止兜底：仅在确认仍存活时复用 Job Object / 进程组强杀，避免裸 PID 误杀。
    pub fn force_kill_task(&self, task_id: &str) -> bool {
        let Some(entry) = self.find_live_bash_by_task_id(task_id) else {
            return false;
        };
        if !self.entry_is_alive(&entry) {
            return false;
        }
        #[cfg(windows)]
        {
            let job = self
                .windows_jobs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&entry.pid)
                .and_then(Weak::upgrade);
            match job {
                Some(job) => job.terminate(),
                None if entry.pid != 0 => crate::process_utils::taskkill_tree(entry.pid),
                None => {}
            }
        }
        #[cfg(unix)]
        {
            if entry.pid != 0 {
                unsafe {
                    libc::killpg(entry.pid as i32, libc::SIGKILL);
                    libc::kill(entry.pid as i32, libc::SIGKILL);
                }
            }
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = &entry;
        }
        true
    }

    /// 按作用域取消当前运行时下的活跃任务并同步联动 `TaskCoordinator`；
    /// `TurnForegroundOnly` 仅终止尚未超过 20s 提升线的 `ForegroundInitial` 命令，
    /// 保留已进入任务看板的 `PromotedForeground` 与 `DetachedService` 存活。
    pub fn cancel_tasks(&self, scope: CancelScope) -> usize {
        if let Some(coord) = self.coordinator() {
            coord.cancel_tasks(scope.clone());
        }
        let current_sid = self.session_id();
        let snapshot = self
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut cancelled = 0;
        for entry in &snapshot {
            let phase = entry.current_phase();
            if matches!(phase, LiveTaskPhase::DrainingExit) {
                continue;
            }
            let matches_scope = match &scope {
                CancelScope::TurnForegroundOnly => {
                    if !matches!(phase, LiveTaskPhase::ForegroundInitial)
                        || entry.early_promote.is_cancelled()
                    {
                        false
                    } else if let Some(ref sid) = current_sid {
                        sid.is_empty() || &entry.session_id == sid
                    } else {
                        true
                    }
                }
                CancelScope::AllSessionTasks => {
                    if let Some(ref sid) = current_sid {
                        sid.is_empty() || &entry.session_id == sid
                    } else {
                        true
                    }
                }
                CancelScope::SingleTask(target_id) => entry.task_id == *target_id,
            };
            if matches_scope {
                entry.claim_stop_origin(StopOrigin::User);
                entry.kill.cancel();
                cancelled += 1;
            }
        }
        cancelled
    }

    /// 提前将当前运行中尚未超过 20s 的前台命令升入后台看板（不杀死进程）。
    pub fn early_promote_foreground(&self) -> usize {
        if let Some(coord) = self.coordinator() {
            coord.request_early_promote();
        }
        let current_sid = self.session_id();
        let snapshot = self
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut promoted = 0;
        for entry in &snapshot {
            if !matches!(entry.current_phase(), LiveTaskPhase::ForegroundInitial) {
                continue;
            }
            if let Some(ref sid) = current_sid {
                if !sid.is_empty() && &entry.session_id != sid {
                    continue;
                }
            }
            entry.early_promote.cancel();
            promoted += 1;
        }
        promoted
    }

    /// 定向按作用域取消指定会话的活跃任务。
    pub fn cancel_tasks_for_session(&self, target_sid: &str, scope: CancelScope) -> usize {
        if target_sid.trim().is_empty() {
            return 0;
        }
        if let Some(coord) = self.coordinator() {
            coord.cancel_tasks(scope.clone());
        }
        let snapshot = self
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut cancelled = 0;
        for entry in &snapshot {
            if entry.session_id != target_sid {
                continue;
            }
            let phase = entry.current_phase();
            if matches!(phase, LiveTaskPhase::DrainingExit) {
                continue;
            }
            let matches_scope = match &scope {
                CancelScope::TurnForegroundOnly => {
                    matches!(phase, LiveTaskPhase::ForegroundInitial)
                        && !entry.early_promote.is_cancelled()
                }
                CancelScope::AllSessionTasks => true,
                CancelScope::SingleTask(target_id) => entry.task_id == *target_id,
            };
            if matches_scope {
                entry.claim_stop_origin(StopOrigin::User);
                entry.kill.cancel();
                cancelled += 1;
            }
        }
        cancelled
    }

    pub fn cancel_all_live_bash(&self) -> usize {
        self.cancel_tasks(CancelScope::AllSessionTasks)
    }
}

/// 按 `session_id` 提前将尚未满 20s 的前台命令升入后台看板，返回触发数量。
pub fn early_promote_for_session(session_id: &str) -> usize {
    with_bound_session_state(session_id, |state| state.early_promote_foreground()).unwrap_or(0)
}

/// 按 `session_id` 与作用域路由取消关联会话的活跃命令（通过强类型 `CancelScope` 收口全库停机路径）。
pub fn cancel_tasks_for_session(session_id: &str, scope: CancelScope) -> usize {
    with_bound_session_state(session_id, |state| {
        state.cancel_tasks_for_session(session_id, scope)
    })
    .unwrap_or(0)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveBackgroundTask {
    pub task_id: String,
    pub kind: TaskKind,
    pub pid: u32,
    pub command: String,
    pub uptime_secs: u64,
    pub log_path: String,
    pub hard_limit_secs: u64,
    pub started_at_ms: u64,
    /// True when the task is backed by a persistent PTY session (`bash_pty`).
    #[serde(default)]
    pub pty: bool,
    /// Effective PTY input owner: `agent` by default for service PTYs, `user` for
    /// user_handoff or after explicit user takeover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_owner: Option<String>,
    /// Monotonic epoch incremented each time effective PTY input ownership flips.
    #[serde(default)]
    pub owner_epoch: u64,
}

fn tasks_changed_tx() -> &'static tokio::sync::broadcast::Sender<String> {
    static TX: std::sync::OnceLock<tokio::sync::broadcast::Sender<String>> =
        std::sync::OnceLock::new();
    TX.get_or_init(|| tokio::sync::broadcast::channel(256).0)
}

/// Broadcast that a session's background tasks or PTY ownership changed.
/// Both daemon (`publish_tasks_changed`) and TUI subscribe to this single signal.
pub fn notify_tasks_changed(session_id: &str) {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        return;
    }
    let _ = tasks_changed_tx().send(trimmed.to_string());
}

/// Subscribe to live task/PTY-ownership changes across all sessions in-process.
pub fn subscribe_tasks_changed() -> tokio::sync::broadcast::Receiver<String> {
    tasks_changed_tx().subscribe()
}

/// Structured failure reasons for checked PTY user stdin writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteUserStdinError {
    BadRequest(String),
    NotFound(String),
    NotBackground(String),
    NotPty(String),
    LockedByAgent {
        task_id: String,
        current_epoch: u64,
    },
    OwnerChanged {
        task_id: String,
        current_epoch: u64,
        current_owner: String,
    },
    WriteFailed(String),
}

impl std::fmt::Display for WriteUserStdinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadRequest(msg)
            | Self::NotFound(msg)
            | Self::NotBackground(msg)
            | Self::NotPty(msg)
            | Self::WriteFailed(msg) => f.write_str(msg),
            Self::LockedByAgent { task_id, .. } => write!(
                f,
                "task `{task_id}` is controlled by AI; take over input before sending"
            ),
            Self::OwnerChanged {
                task_id,
                current_owner,
                ..
            } => write!(
                f,
                "task `{task_id}` input owner changed to `{current_owner}` before send"
            ),
        }
    }
}

/// Snapshot of a task's live PTY output for interactive attach views.
#[derive(Clone, Debug)]
pub struct LivePtyOutputSnapshot {
    pub text: String,
    pub running: bool,
    pub input_owner: Option<String>,
    pub owner_epoch: u64,
    pub output_tail_for_mask: String,
    pub log_rev: u64,
}

/// 轻量变更签名 `(log_rev, owner_epoch, running, input_owner)`，供 TUI 在无变化时跳过重读与分行。
pub fn live_task_signature(task_id: &str) -> Option<(u64, u64, bool, Option<String>)> {
    let target = task_id.trim();
    if target.is_empty() {
        return None;
    }
    let found = find_session_runtime_owning_task(target);
    let pty = crate::tools::bash_pty::lookup(target);
    let (running, kind, log_rev) = match found {
        Some((_sid, _state, live)) => (true, live.background_kind(), live.current_log_rev()),
        None => (false, None, 0),
    };
    if !running && pty.is_none() {
        return None;
    }
    let input_owner = pty.as_ref().map(|session| {
        if kind == Some(TaskKind::UserHandoff) || session.user_input_takeover() {
            "user".to_string()
        } else {
            "agent".to_string()
        }
    });
    let owner_epoch = pty.as_ref().map_or(0, |session| session.owner_epoch());
    Some((log_rev, owner_epoch, running, input_owner))
}

/// Read live output directly from `PtySession::output_since` when available,
/// falling back to the tail of `log_path` if the PTY buffer is unavailable.
pub fn read_live_pty_output(task_id: &str, max_bytes: usize) -> Option<LivePtyOutputSnapshot> {
    let target = task_id.trim();
    if target.is_empty() {
        return None;
    }
    let found = find_session_runtime_owning_task(target);
    let pty = crate::tools::bash_pty::lookup(target);
    let (running, kind, log_path, log_rev) = match found {
        Some((_sid, _state, live)) => (
            true,
            live.background_kind(),
            live.log_path(),
            live.current_log_rev(),
        ),
        None => (false, None, None, 0),
    };
    let input_owner = pty.as_ref().map(|session| {
        if kind == Some(TaskKind::UserHandoff) || session.user_input_takeover() {
            "user".to_string()
        } else {
            "agent".to_string()
        }
    });
    let owner_epoch = pty.as_ref().map_or(0, |session| session.owner_epoch());
    let (text, tail_for_mask) = if let Some(session) = pty.as_ref() {
        let slice = session.output_since(None, max_bytes);
        let text = slice.data;
        let tail_start = text.len().saturating_sub(512);
        let mut safe_start = tail_start;
        while safe_start < text.len() && !text.is_char_boundary(safe_start) {
            safe_start += 1;
        }
        (text.clone(), text[safe_start..].to_string())
    } else if let Some(path) = log_path.as_deref().filter(|p| !p.is_empty()) {
        let bytes = std::fs::read(path).ok()?;
        let start = bytes.len().saturating_sub(max_bytes);
        let text = String::from_utf8_lossy(&bytes[start..]).into_owned();
        let tail_start = text.len().saturating_sub(512);
        let mut safe_start = tail_start;
        while safe_start < text.len() && !text.is_char_boundary(safe_start) {
            safe_start += 1;
        }
        (text.clone(), text[safe_start..].to_string())
    } else {
        return None;
    };
    Some(LivePtyOutputSnapshot {
        text,
        running,
        input_owner,
        owner_epoch,
        output_tail_for_mask: tail_for_mask,
        log_rev,
    })
}

/// 读取指定会话名下仍在后台运行的命令快照（按运行态隔离，供压缩 `<background-work>`、`<back_process>` 与看板共用）。
pub fn active_background_tasks_for_session(session_id: &str) -> Vec<ActiveBackgroundTask> {
    with_bound_session_state(session_id, |state| state.active_background_tasks())
        .unwrap_or_default()
}

/// Write user input into a live persistent PTY task with optional optimistic
/// `expected_owner_epoch` verification to prevent racing with auto-release.
pub fn write_user_stdin_for_task_checked(
    task_id: &str,
    expected_owner_epoch: Option<u64>,
    data: &str,
) -> Result<u64, WriteUserStdinError> {
    let target = task_id.trim();
    if target.is_empty() {
        return Err(WriteUserStdinError::BadRequest(
            "task_id is required".to_string(),
        ));
    }
    if data.is_empty() {
        return Err(WriteUserStdinError::BadRequest(
            "input data must not be empty".to_string(),
        ));
    }
    let Some((_session_id, state, live)) = find_session_runtime_owning_task(target) else {
        return Err(WriteUserStdinError::NotFound(format!(
            "task `{target}` not found or not running"
        )));
    };
    let kind = live.background_kind().ok_or_else(|| {
        WriteUserStdinError::NotBackground(format!("task `{target}` is not in background"))
    })?;
    let pty = crate::tools::bash_pty::lookup(target)
        .ok_or_else(|| WriteUserStdinError::NotPty(format!("task `{target}` is not a PTY task")))?;
    let current_epoch = pty.owner_epoch();
    let can_input = kind == TaskKind::UserHandoff || pty.user_input_takeover();
    let current_owner = if can_input { "user" } else { "agent" };
    if let Some(expected) = expected_owner_epoch {
        if current_epoch != expected {
            return Err(WriteUserStdinError::OwnerChanged {
                task_id: target.to_string(),
                current_epoch,
                current_owner: current_owner.to_string(),
            });
        }
    }
    if !can_input {
        return Err(WriteUserStdinError::LockedByAgent {
            task_id: target.to_string(),
            current_epoch,
        });
    }
    let end_off = pty.output_end_offset();
    let tail_for_mask = pty.output_range(end_off.saturating_sub(256), end_off, 256);
    pty.write_stdin_user(data)
        .map_err(WriteUserStdinError::WriteFailed)?;
    #[cfg(all(feature = "session", feature = "codeintel", not(test)))]
    if let Ok(db) = crate::session::telemetry_db::TelemetryDb::open_default() {
        let masked = if crate::tools::bash_pty::looks_sensitive_input(data, &tail_for_mask) {
            "[REDACTED]".to_string()
        } else {
            data.chars().take(500).collect()
        };
        db.record_named_event(
            &_session_id,
            "pty_input",
            target,
            "sent",
            0,
            0,
            None,
            None,
            serde_json::json!({
                "source": "bash_pty",
                "input": masked,
                "input_bytes": data.len(),
                "raw_log_persisted": false,
            }),
        );
    }
    let _ = tail_for_mask;
    if let Some(coord) = state.coordinator() {
        coord.note_pty_activity(target);
    }
    Ok(pty.owner_epoch())
}

/// Write user input into a live persistent PTY task (service or handoff).
/// Non-PTY tasks reject user input.
pub fn write_user_stdin_for_task(task_id: &str, data: &str) -> Result<(), String> {
    write_user_stdin_for_task_checked(task_id, None, data)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

/// Apply input-owner takeover to a live PTY task owned by `runtime`.
/// When returning control from user -> agent, returns the cumulative report event
/// (if control actually transitioned from user ownership) so callers can push it to the coordinator.
pub fn set_user_input_takeover_for_runtime_with_report(
    runtime: &BashRuntimeState,
    task_id: &str,
    user_owned: bool,
    collect_report: bool,
) -> Result<
    (
        &'static str,
        Option<jeikcode_kernel::task_coordinator::InterruptEvent>,
    ),
    String,
> {
    let target = task_id.trim();
    if target.is_empty() {
        return Err("task_id is required".to_string());
    }
    let Some(live) = runtime.find_live_bash_by_task_id(target) else {
        return Err(format!("task `{target}` not found or not running"));
    };
    let prev_kind = live
        .background_kind()
        .ok_or_else(|| format!("task `{target}` is not in background"))?;
    let pty = crate::tools::bash_pty::lookup(target)
        .ok_or_else(|| format!("task `{target}` is not a PTY task"))?;
    let was_user_owned = pty.user_input_takeover() || prev_kind == TaskKind::UserHandoff;
    let return_event = if collect_report && !user_owned && was_user_owned {
        let elapsed = live.started_at.elapsed().as_secs();
        let log_path = live.log_path();
        runtime.build_user_pty_handoff_report(
            target,
            TaskKind::DetachedService,
            elapsed,
            live.pid,
            log_path.as_deref(),
        )
    } else {
        None
    };
    let (flag_changed, _epoch) = pty.set_user_input_takeover(user_owned);
    // 交回 Agent 时同步把 UserHandoff 阶段收回为 DetachedService，确保各端不再继续显示「用户」。
    let phase_changed = if !user_owned {
        let mut phase = live.phase.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*phase, LiveTaskPhase::Background(TaskKind::UserHandoff)) {
            *phase = LiveTaskPhase::Background(TaskKind::DetachedService);
            true
        } else {
            false
        }
    } else {
        false
    };
    if let Some(coord) = runtime.coordinator() {
        coord.set_pty_input_owner(target, user_owned);
    }
    if flag_changed || phase_changed {
        live.bump_log_rev();
        let sid = if !live.session_id.trim().is_empty() {
            Some(live.session_id.clone())
        } else {
            runtime.session_id()
        };
        if let Some(sid) = sid {
            notify_tasks_changed(&sid);
        }
    }
    Ok((if user_owned { "user" } else { "agent" }, return_event))
}

/// Apply input-owner takeover to a live PTY task owned by `runtime`.
pub fn set_user_input_takeover_for_runtime(
    runtime: &BashRuntimeState,
    task_id: &str,
    user_owned: bool,
) -> Result<&'static str, String> {
    set_user_input_takeover_for_runtime_with_report(runtime, task_id, user_owned, false)
        .map(|(owner, _)| owner)
}

/// Toggle user input takeover for a live PTY task and return any cumulative report event.
pub fn set_user_input_takeover_for_task_with_report(
    task_id: &str,
    user_owned: bool,
) -> Result<
    (
        &'static str,
        Option<jeikcode_kernel::task_coordinator::InterruptEvent>,
        Arc<BashRuntimeState>,
    ),
    String,
> {
    let target = task_id.trim();
    if target.is_empty() {
        return Err("task_id is required".to_string());
    }
    let Some((_session_id, state, _live)) = find_session_runtime_owning_task(target) else {
        return Err(format!("task `{target}` not found or not running"));
    };
    let (owner, event) =
        set_user_input_takeover_for_runtime_with_report(&state, target, user_owned, true)?;
    Ok((owner, event, state))
}

/// Toggle user input takeover for a live PTY task. Returns the resulting input
/// owner (`user`/`agent`).
pub fn set_user_input_takeover_for_task(
    task_id: &str,
    user_owned: bool,
) -> Result<&'static str, String> {
    let target = task_id.trim();
    if target.is_empty() {
        return Err("task_id is required".to_string());
    }
    let Some((_session_id, state, _live)) = find_session_runtime_owning_task(target) else {
        return Err(format!("task `{target}` not found or not running"));
    };
    set_user_input_takeover_for_runtime(&state, target, user_owned)
}

/// 解析当前进程中绑定到 `session_id` 的 `BashRuntimeState`（弱引用索引）。
/// 供同一进程内 daemon/TUI 的 `/sessions/:id/tasks` 发现未进入 daemon
/// 共享表的 runtime（例如 TUI 初始 CLI runtime）。
pub fn session_runtime_state(session_id: &str) -> Option<Arc<BashRuntimeState>> {
    if session_id.trim().is_empty() {
        return None;
    }
    let mut index = session_state_index()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    index.retain(|_, weak| weak.strong_count() > 0);
    index.get(session_id).and_then(Weak::upgrade)
}

/// 在当前进程中按 `task_id` 查找绑定会话的 runtime 与活跃任务。
pub fn find_session_runtime_owning_task(
    task_id: &str,
) -> Option<(String, Arc<BashRuntimeState>, Arc<LiveBash>)> {
    let target = task_id.trim();
    if target.is_empty() {
        return None;
    }
    let states: Vec<(String, Arc<BashRuntimeState>)> = {
        let mut index = session_state_index()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        index.retain(|_, weak| weak.strong_count() > 0);
        index
            .iter()
            .filter_map(|(session_id, weak)| {
                weak.upgrade().map(|state| (session_id.clone(), state))
            })
            .collect()
    };
    for (session_id, state) in states {
        if let Some(live) = state.find_live_bash_by_task_id(target) {
            return Some((session_id, state, live));
        }
    }
    None
}

/// 级联终止指定会话登记的所有存活任务（供删会话/项目清理调用）。
pub fn kill_by_session_id(session_id: &str) -> usize {
    with_bound_session_state(session_id, |state| state.kill_by_session_id(session_id)).unwrap_or(0)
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

#[cfg(test)]
pub fn tcp_hex_state_is_inflight(st: &str) -> bool {
    matches!(st, "01" | "02" | "03" | "04" | "05" | "08" | "09" | "0B")
}

#[cfg(test)]
pub fn parse_proc_net_tcp_inflight_inode(line: &str) -> Option<u64> {
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() < 10 || cols[0] == "sl" {
        return None;
    }
    if !tcp_hex_state_is_inflight(cols[3]) {
        return None;
    }
    cols[9].parse().ok()
}

/// 进程树 250ms 客观体征采样结果（只向模型汇报客观事实，绝不因 0 吞吐私自强杀）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VitalsSample {
    pub cpu_delta_100ns: u64,
    pub io_delta_bytes: u64,
    pub active_processes: Option<u32>,
    pub alive: bool,
    pub cpu_busy: Option<bool>,
}

#[cfg(target_os = "linux")]
struct LinuxSnap {
    cpu: u64,
    io: u64,
    procs: u32,
    runnable: bool,
}

#[cfg(target_os = "linux")]
fn linux_pgroup_snapshot(pgid: u32) -> Option<LinuxSnap> {
    let mut cpu = 0u64;
    let mut io = 0u64;
    let mut procs = 0u32;
    let mut runnable = false;
    let dir = std::fs::read_dir("/proc").ok()?;
    for ent in dir.flatten() {
        let name = ent.file_name();
        let Some(s) = name.to_str() else { continue };
        if !s.as_bytes().iter().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if s.parse::<u32>().is_err() {
            continue;
        }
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
        procs = procs.saturating_add(1);
        cpu = cpu.saturating_add(ticks);
        if let Ok(io_raw) = std::fs::read_to_string(path.join("io")) {
            io = io.saturating_add(parse_linux_proc_io(&io_raw));
        }
        if state == 'R' {
            runnable = true;
        }
    }
    (procs > 0).then_some(LinuxSnap {
        cpu,
        io,
        procs,
        runnable,
    })
}

/// 定期巡检汇报的周期体征快照：同时包含本巡检间隔内的累积资源增量与当前 250ms 瞬时活性。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PulseVitalsReport {
    pub alive: bool,
    pub active_processes: Option<u32>,
    pub cpu_busy_now: Option<bool>,
    pub interval_cpu_ms: Option<u64>,
    pub interval_io_bytes: Option<u64>,
}

#[cfg(windows)]
async fn sample_windows_job_vitals(j: &crate::process_utils::JobHandle) -> Option<VitalsSample> {
    let (c1, io1) = j.cpu_and_io()?;
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    let (c2, io2) = j.cpu_and_io()?;
    let active_processes = j.active_processes();
    let cpu_delta_100ns = c2.saturating_sub(c1);
    let io_delta_bytes = io2.saturating_sub(io1);
    let alive = active_processes.map(|n| n > 0).unwrap_or(true);
    Some(VitalsSample {
        cpu_delta_100ns,
        io_delta_bytes,
        active_processes,
        alive,
        cpu_busy: Some(cpu_delta_100ns > 0),
    })
}

#[cfg(target_os = "linux")]
fn linux_ticks_to_ms(ticks: u64) -> u64 {
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let hz = u64::try_from(hz).ok().filter(|v| *v > 0).unwrap_or(100);
    ticks.saturating_mul(1000) / hz
}

impl BashRuntimeState {
    fn snapshot_cumulative_totals(&self, pid: u32) -> Option<(u64, u64)> {
        #[cfg(windows)]
        {
            let job = self
                .windows_jobs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&pid)
                .and_then(Weak::upgrade)?;
            return job.cpu_and_io();
        }
        #[cfg(target_os = "linux")]
        {
            return linux_pgroup_snapshot(pid).map(|s| (s.cpu, s.io));
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = pid;
            None
        }
    }

    /// 在 20s 转后台瞬间采集首个累积基线，使首次 2m 巡检仅统计后台阶段新增资源消耗。
    pub fn seed_pulse_vitals_baseline(&self, task_id: &str) {
        let Some(live) = self.find_live_bash_by_task_id(task_id) else {
            return;
        };
        if let Some(totals) = self.snapshot_cumulative_totals(live.pid) {
            self.last_pulse_totals
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(task_id.to_string(), totals);
        }
    }

    /// 采集单条后台任务的整段巡检增量与瞬时活性体征（所有休眠均在持锁之外执行）。
    pub async fn sample_pulse_vitals(&self, task_id: &str) -> Option<PulseVitalsReport> {
        let live = self.find_live_bash_by_task_id(task_id)?;
        let pid = live.pid;
        #[cfg(windows)]
        let job_arc = self
            .windows_jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&pid)
            .and_then(Weak::upgrade);

        let cur_totals = self.snapshot_cumulative_totals(pid);
        let (interval_cpu_ms, interval_io_bytes) = if let Some((cur_cpu, cur_io)) = cur_totals {
            let mut map = self
                .last_pulse_totals
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let prev = map.insert(task_id.to_string(), (cur_cpu, cur_io));
            let (base_cpu, base_io) = prev.unwrap_or((0, 0));
            let delta_raw_cpu = cur_cpu.saturating_sub(base_cpu);
            let delta_io = cur_io.saturating_sub(base_io);
            #[cfg(windows)]
            let delta_ms = delta_raw_cpu / 10_000;
            #[cfg(target_os = "linux")]
            let delta_ms = linux_ticks_to_ms(delta_raw_cpu);
            #[cfg(not(any(windows, target_os = "linux")))]
            let delta_ms = delta_raw_cpu;
            (Some(delta_ms), Some(delta_io))
        } else {
            (None, None)
        };

        #[cfg(windows)]
        let instant = match job_arc.as_ref() {
            Some(job) => sample_windows_job_vitals(job).await,
            None => Some(VitalsSample {
                cpu_delta_100ns: 0,
                io_delta_bytes: 0,
                active_processes: None,
                alive: crate::process_utils::pid_is_alive(pid),
                cpu_busy: None,
            }),
        };
        #[cfg(not(windows))]
        let instant = sample_process_vitals(Some(pid)).await;

        instant.map(|s| PulseVitalsReport {
            alive: s.alive,
            active_processes: s.active_processes,
            cpu_busy_now: s.cpu_busy,
            interval_cpu_ms,
            interval_io_bytes,
        })
    }
}

/// 采样进程树 CPU、I/O 增量与存活状态。
pub async fn sample_process_vitals(
    pgid: Option<u32>,
    #[cfg(windows)] job: &Option<crate::process_utils::JobHandle>,
) -> Option<VitalsSample> {
    sample_process_vitals_ref(
        pgid,
        #[cfg(windows)]
        job.as_ref(),
    )
    .await
}

pub async fn sample_process_vitals_ref(
    pgid: Option<u32>,
    #[cfg(windows)] job: Option<&crate::process_utils::JobHandle>,
) -> Option<VitalsSample> {
    #[cfg(windows)]
    {
        let _ = pgid;
        return sample_windows_job_vitals(job?).await;
    }
    #[cfg(target_os = "linux")]
    {
        let pgid = pgid?;
        let Some(a) = linux_pgroup_snapshot(pgid) else {
            return Some(VitalsSample {
                cpu_delta_100ns: 0,
                io_delta_bytes: 0,
                active_processes: Some(0),
                alive: false,
                cpu_busy: Some(false),
            });
        };
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        let Some(b) = linux_pgroup_snapshot(pgid) else {
            return Some(VitalsSample {
                cpu_delta_100ns: 0,
                io_delta_bytes: 0,
                active_processes: Some(0),
                alive: false,
                cpu_busy: Some(false),
            });
        };
        let cpu_delta_100ns = b.cpu.saturating_sub(a.cpu);
        let io_delta_bytes = b.io.saturating_sub(a.io);
        return Some(VitalsSample {
            cpu_delta_100ns,
            io_delta_bytes,
            active_processes: Some(b.procs),
            alive: b.procs > 0,
            cpu_busy: Some(a.runnable || b.runnable || b.cpu > a.cpu),
        });
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let pgid = pgid?;
        let alive = crate::process_utils::pgroup_is_alive(pgid);
        return Some(VitalsSample {
            cpu_delta_100ns: 0,
            io_delta_bytes: 0,
            active_processes: None,
            alive,
            cpu_busy: None,
        });
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = pgid;
        None
    }
}

/// 纯函数四象限退出归因（便于无 OS 子进程下对 Windows NTSTATUS 与 Unix Signal 做全量单测）。
pub fn classify_task_exit_parts(
    success: bool,
    code: Option<i32>,
    unix_signal: Option<i32>,
    stop_origin: Option<StopOrigin>,
    timed_out: bool,
) -> TaskExitReason {
    if let Some(origin) = stop_origin {
        return match origin {
            StopOrigin::Agent => TaskExitReason::AgentStop,
            StopOrigin::User => TaskExitReason::InternalUserStop,
        };
    }
    if timed_out {
        return TaskExitReason::HardTimeout;
    }
    if unix_signal.is_some() {
        return TaskExitReason::ExternalKillOrSignal {
            signal: unix_signal,
            code: None,
        };
    }
    if let Some(c) = code {
        let unsigned = c as u32;
        if unsigned >= 0xC000_0000 || unsigned == 0x4001_0004 {
            return TaskExitReason::ExternalKillOrSignal {
                signal: None,
                code: Some(c),
            };
        }
    }
    if success {
        TaskExitReason::NormalExit {
            code: code.unwrap_or(0),
        }
    } else {
        TaskExitReason::CommandErrorExit {
            code: code.unwrap_or(1),
        }
    }
}

/// 基于内部取消/超时标记与 OS `ExitStatus` 进行退出四象限判定。
pub fn classify_task_exit(
    status: Option<&std::process::ExitStatus>,
    stop_origin: Option<StopOrigin>,
    timed_out: bool,
) -> TaskExitReason {
    let success = status.is_some_and(std::process::ExitStatus::success);
    let code = status.and_then(std::process::ExitStatus::code);
    #[cfg(unix)]
    let unix_signal = {
        use std::os::unix::process::ExitStatusExt;
        status.and_then(ExitStatusExt::signal)
    };
    #[cfg(not(unix))]
    let unix_signal = None;
    classify_task_exit_parts(success, code, unix_signal, stop_origin, timed_out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_task(
        pid: u32,
        task_id: &str,
        command: &str,
        session_id: &str,
        kind: Option<TaskKind>,
    ) -> Arc<LiveBash> {
        Arc::new(LiveBash {
            task_id: task_id.into(),
            pid,
            session_id: session_id.into(),
            command: command.into(),
            phase: Mutex::new(match kind {
                Some(k) => LiveTaskPhase::Background(k),
                None => LiveTaskPhase::ForegroundInitial,
            }),
            log_path: RwLock::new(
                kind.map(|_| format!("/tmp/jeikcode-back-{session_id}-{pid}.log")),
            ),
            total_lines_emitted: AtomicU64::new(0),
            last_reported_line: AtomicU64::new(0),
            stdout_log_pending: Mutex::new(String::new()),
            stderr_log_pending: Mutex::new(String::new()),
            hard_limit_secs: 3600,
            started_at_ms: 1_700_000_000_000,
            stop_origin: AtomicU8::new(0),
            timed_out: AtomicBool::new(false),
            started_at: Instant::now(),
            kill: CancellationToken::new(),
            early_promote: CancellationToken::new(),
            progress: ProgressSink::default(),
            ring_buffer: Arc::new(Mutex::new(VecDeque::new())),
            terminal_tx: new_terminal_channel(),
            log_rev_tx: new_log_rev_channel(),
        })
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
        let line = "42 (gcc) R 1 42 42 0 -1 0 0 0 0 0 100 50 0 0 0";
        let (pgrp, state, cpu) = parse_linux_proc_stat(line).unwrap();
        assert_eq!(pgrp, 42);
        assert_eq!(state, 'R');
        assert_eq!(cpu, 150);
    }

    #[test]
    fn active_background_tasks_includes_promoted_and_detached_excludes_fg_and_draining() {
        let state = BashRuntimeState::new();
        let fg = make_task(1001, "job_fg", "echo 1", "s1", None);
        let promoted = make_task(
            1002,
            "job_prom",
            "cargo test",
            "s1",
            Some(TaskKind::PromotedForeground),
        );
        let detached = make_task(
            1003,
            "job_det",
            "npm run dev",
            "s1",
            Some(TaskKind::DetachedService),
        );
        let draining = make_task(
            1004,
            "job_drn",
            "cargo build",
            "s1",
            Some(TaskKind::PromotedForeground),
        );
        assert!(draining.mark_draining_exit());
        // 二次认领必须返回 false，防止重复发卡
        assert!(!draining.mark_draining_exit());

        for t in [&fg, &promoted, &detached, &draining] {
            state.register_live_bash(Arc::clone(t));
        }

        let active = state.active_background_tasks();
        assert_eq!(active.len(), 2);
        assert_eq!(active[0].task_id, "job_prom");
        assert_eq!(active[0].kind, TaskKind::PromotedForeground);
        assert_eq!(active[1].task_id, "job_det");
        assert_eq!(active[1].kind, TaskKind::DetachedService);
    }

    #[test]
    fn child_isolated_never_registers_session_state_index() {
        let child = Arc::new(BashRuntimeState::child_isolated());
        assert!(child.is_child_isolated());
        child.bind_session("child-isolated-should-not-bind");
        assert!(child.session_id().is_none());
        assert!(active_background_tasks_for_session("child-isolated-should-not-bind").is_empty());
    }

    #[test]
    fn user_origin_single_task_cancel_still_stops_user_handoff() {
        let state = BashRuntimeState::new();
        let handoff = make_task(
            2101,
            "job_handoff",
            "installer.exe",
            "s1",
            Some(TaskKind::UserHandoff),
        );
        state.register_live_bash(Arc::clone(&handoff));
        let cancelled = state.cancel_tasks(CancelScope::SingleTask("job_handoff".into()));
        assert_eq!(cancelled, 1);
        assert!(handoff.kill.is_cancelled());
        assert_eq!(handoff.stop_origin(), Some(StopOrigin::User));
    }

    #[test]
    fn cancel_tasks_turn_foreground_kills_unpromoted_only_and_keeps_promoted_and_detached() {
        let state = BashRuntimeState::new();
        let fg = make_task(2001, "job_fg", "sleep 5", "s1", None);
        let prom = make_task(
            2002,
            "job_prom",
            "cargo test",
            "s1",
            Some(TaskKind::PromotedForeground),
        );
        let bg = make_task(
            2003,
            "job_pty",
            "python -i -q",
            "s1",
            Some(TaskKind::DetachedService),
        );

        state.register_live_bash(Arc::clone(&fg));
        state.register_live_bash(Arc::clone(&prom));
        state.register_live_bash(Arc::clone(&bg));

        assert_eq!(state.cancel_tasks(CancelScope::TurnForegroundOnly), 1);
        assert!(fg.kill.is_cancelled());
        assert!(!prom.kill.is_cancelled());
        assert!(
            !bg.kill.is_cancelled(),
            "turn stop must preserve persistent PTY tasks"
        );
        assert_eq!(fg.stop_origin(), Some(StopOrigin::User));
        assert_eq!(prom.stop_origin(), None);

        assert_eq!(state.cancel_all_live_bash(), 3);
        assert!(prom.kill.is_cancelled());
        assert!(bg.kill.is_cancelled());
    }

    #[test]
    fn early_promote_foreground_marks_only_initial_foreground_tasks() {
        let state = BashRuntimeState::new();
        let fg = make_task(2101, "job_fg_ep", "cargo build", "s1", None);
        let prom = make_task(
            2102,
            "job_prom_ep",
            "cargo test",
            "s1",
            Some(TaskKind::PromotedForeground),
        );
        state.register_live_bash(Arc::clone(&fg));
        state.register_live_bash(Arc::clone(&prom));

        assert_eq!(state.early_promote_foreground(), 1);
        assert!(fg.early_promote.is_cancelled());
        assert!(!fg.kill.is_cancelled());
        assert!(!prom.early_promote.is_cancelled());
    }

    #[test]
    fn stop_of_one_session_never_kills_another_sessions_foreground() {
        let a = Arc::new(BashRuntimeState::new());
        let b = Arc::new(BashRuntimeState::new());
        a.bind_session("regression-stop-session-a");
        b.bind_session("regression-stop-session-b");
        let a_fg = make_task(
            7001,
            "job_a",
            "cargo test",
            "regression-stop-session-a",
            None,
        );
        let b_fg = make_task(
            7002,
            "job_b",
            "cargo test",
            "regression-stop-session-b",
            None,
        );
        a.register_live_bash(Arc::clone(&a_fg));
        b.register_live_bash(Arc::clone(&b_fg));

        assert_eq!(a.cancel_tasks(CancelScope::TurnForegroundOnly), 1);
        assert!(a_fg.kill.is_cancelled());
        assert!(!b_fg.kill.is_cancelled());
    }

    #[test]
    fn session_scoped_cancel_and_delete_route_via_weak_index() {
        let owner = Arc::new(BashRuntimeState::new());
        owner.bind_session("regression-routed-session");
        let fg = make_task(
            7101,
            "job_r1",
            "cargo build",
            "regression-routed-session",
            None,
        );
        owner.register_live_bash(Arc::clone(&fg));

        assert_eq!(
            cancel_tasks_for_session(
                "regression-unrelated-session",
                CancelScope::TurnForegroundOnly
            ),
            0
        );
        assert!(!fg.kill.is_cancelled());
        assert_eq!(
            cancel_tasks_for_session("regression-routed-session", CancelScope::TurnForegroundOnly),
            1
        );
        assert!(fg.kill.is_cancelled());

        let bg = make_task(
            7102,
            "job_r2",
            "npm run dev",
            "regression-routed-session",
            Some(TaskKind::DetachedService),
        );
        owner.register_live_bash(Arc::clone(&bg));
        assert_eq!(kill_by_session_id("regression-routed-session"), 2);
        assert!(bg.kill.is_cancelled());
    }

    #[test]
    fn classify_task_exit_parts_covers_all_four_quadrants() {
        assert_eq!(
            classify_task_exit_parts(false, Some(1), None, Some(StopOrigin::User), false),
            TaskExitReason::InternalUserStop
        );
        assert_eq!(
            classify_task_exit_parts(false, Some(1), None, Some(StopOrigin::Agent), false),
            TaskExitReason::AgentStop
        );
        assert_eq!(
            classify_task_exit_parts(false, Some(1), None, None, true),
            TaskExitReason::HardTimeout
        );
        assert_eq!(
            classify_task_exit_parts(false, None, Some(9), None, false),
            TaskExitReason::ExternalKillOrSignal {
                signal: Some(9),
                code: None
            }
        );
        let ctrl_c = 0xC000_013Au32 as i32;
        assert_eq!(
            classify_task_exit_parts(false, Some(ctrl_c), None, None, false),
            TaskExitReason::ExternalKillOrSignal {
                signal: None,
                code: Some(ctrl_c)
            }
        );
        // Windows 歧义退出码 1 保守归入 CommandErrorExit，不误报外部强杀
        assert_eq!(
            classify_task_exit_parts(false, Some(1), None, None, false),
            TaskExitReason::CommandErrorExit { code: 1 }
        );
        assert_eq!(
            classify_task_exit_parts(true, Some(0), None, None, false),
            TaskExitReason::NormalExit { code: 0 }
        );
    }

    #[test]
    fn stop_origin_first_claim_wins_and_terminal_broadcast_is_visible() {
        let task = make_task(3001, "job_stop", "sleep 5", "s1", None);
        assert_eq!(task.stop_origin(), None);
        assert_eq!(task.claim_stop_origin(StopOrigin::Agent), StopOrigin::Agent);
        assert_eq!(task.claim_stop_origin(StopOrigin::User), StopOrigin::Agent);
        assert_eq!(task.stop_origin(), Some(StopOrigin::Agent));

        let mut rx = task.subscribe_terminal();
        assert_eq!(*rx.borrow(), None);
        task.publish_terminal(TaskExitReason::AgentStop, 7);
        assert_eq!(
            *rx.borrow(),
            Some(TaskTerminalOutcome {
                reason: TaskExitReason::AgentStop,
                duration_secs: 7,
            })
        );
        // 晚订阅者也能读到已落定的终态
        assert_eq!(
            task.subscribe_terminal()
                .borrow()
                .clone()
                .unwrap()
                .duration_secs,
            7
        );
    }

    #[test]
    fn delta_tail_since_last_report_tracks_incremental_lines() {
        let task = make_task(
            8001,
            "job_delta",
            "cargo build",
            "s-delta",
            Some(TaskKind::PromotedForeground),
        );
        for i in 1..=8 {
            task.push_log_line(&format!("step {i}"));
        }
        let (prev1, total1, slice1) = task.delta_tail_since_last_report(5);
        assert_eq!(prev1, 0);
        assert_eq!(total1, 8);
        assert_eq!(
            slice1,
            vec!["step 4", "step 5", "step 6", "step 7", "step 8"]
        );

        task.push_log_line("step 9");
        let (prev2, total2, slice2) = task.delta_tail_since_last_report(5);
        assert_eq!(prev2, 8);
        assert_eq!(total2, 9);
        assert_eq!(slice2, vec!["step 9"]);
    }

    #[test]
    fn session_runtime_state_finds_bound_runtime_for_daemon_tasks_lookup() {
        let state = Arc::new(BashRuntimeState::new());
        state.bind_session("s-lookup-shared-runtime");
        let found = session_runtime_state("s-lookup-shared-runtime")
            .expect("bound runtime must be discoverable by session id");
        assert!(Arc::ptr_eq(&state, &found));
        assert!(session_runtime_state("s-lookup-missing").is_none());
    }

    #[test]
    fn log_chunks_count_complete_lines_and_cursor_seed_skips_initial_snapshot() {
        let task = make_task(
            8002,
            "job_chunks",
            "cargo build",
            "s-chunks",
            Some(TaskKind::PromotedForeground),
        );
        task.push_log_chunk(LogStream::Stdout, "line1\nline2\npart");
        assert_eq!(task.total_lines_emitted.load(Ordering::SeqCst), 2);

        // The 20s promotion snapshot already reported lines 1..2: seeding must
        // make the next pulse only include lines after this point.
        task.seed_reported_cursor();
        task.push_log_chunk(LogStream::Stderr, "err1\n");
        task.push_log_chunk(LogStream::Stdout, "ial\nline3\n");
        let (prev, total, slice) = task.delta_tail_since_last_report(5);
        assert_eq!(prev, 2);
        assert_eq!(total, 5);
        assert_eq!(slice, vec!["err1", "partial", "line3"]);

        task.push_log_chunk(LogStream::Stdout, "trailing-without-newline");
        assert_eq!(task.total_lines_emitted.load(Ordering::SeqCst), 5);
        task.flush_log_chunks();
        assert_eq!(task.total_lines_emitted.load(Ordering::SeqCst), 6);
        assert_eq!(task.tail_logs(1), vec!["trailing-without-newline"]);
    }

    #[test]
    fn unregister_live_bash_clears_last_pulse_totals() {
        let rt = BashRuntimeState::new();
        let task = make_task(
            9101,
            "job_pulse_cleanup",
            "cargo build",
            "s-pulse",
            Some(TaskKind::PromotedForeground),
        );
        rt.register_live_bash(task);
        rt.last_pulse_totals
            .lock()
            .unwrap()
            .insert("job_pulse_cleanup".into(), (1234, 5678));
        rt.unregister_live_bash(9101);
        assert!(
            !rt.last_pulse_totals
                .lock()
                .unwrap()
                .contains_key("job_pulse_cleanup"),
            "unregister_live_bash must reclaim pulse baseline state"
        );
    }

    #[test]
    fn has_unreported_pty_output_tracks_cursor_offset() {
        let rt = BashRuntimeState::new();
        assert!(rt.has_unreported_pty_output("job_pty_new", 1));
        rt.seed_pty_pulse_cursor("job_pty_new", 100, 1, 10, 0);
        assert!(!rt.has_unreported_pty_output("job_pty_new", 100));
        assert!(rt.has_unreported_pty_output("job_pty_new", 101));
    }
}
