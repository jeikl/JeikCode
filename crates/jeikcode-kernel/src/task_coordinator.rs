//! Adaptive-Sentry 2.0 进程级内存并发调度核（L0 零环依赖）。
//!
//! 职责边界：
//! - 使用单一 `std::sync::Mutex<CoordState>` 统管活跃后台任务账本、中断邮箱与 `held_turn` 挂起状态；
//! - 严格禁止跨 `.await` 或 OS syscall 持锁；
//! - 提供 `enter_promotion_gate` 优先举手门闸、`claim_task_exit` 单发退出认领、`cancel_tasks` 分域停机
//!   以及 `120s -> 240s` 梯度保活心跳时间推进；
//! - 定义跨 `jeikcode-kernel` / `jeikcode-capabilities` / `jeikcode-coding` / `jeikcode-daemon`
//!   共享的强类型系统事件元数据 `SystemEventMeta` 与 `SystemEventKind`。

use crate::tool::TaskKind;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Notify};
use tokio_util::sync::CancellationToken;

/// 默认梯度保活脉冲初始间隔（首检 2 分钟）。
pub const INITIAL_PULSE_STEP_SECS: u64 = 120;
/// 默认梯度保活脉冲封顶间隔（4 分钟，低于主流 Provider 5 分钟 Prompt Cache TTL）。
pub const MAX_PULSE_STEP_SECS: u64 = 240;
/// 唤醒阶梯最大允许秒数（低于 300s Prompt Cache TTL）。
pub const MAX_WAKEUP_LADDER_SECS: u64 = 270;
/// 默认 Bash 唤醒阶梯：`[60s 转后台, 120s 首检, 240s 封顶]`。
pub const DEFAULT_WAKEUP_LADDER_SECS: [u64; 3] = [60, 120, 240];

/// 归一化唤醒阶梯：钳位 1..=270 并强制 `s1 <= s2 <= s3`。
pub fn normalize_wakeup_ladder_secs(mut ladder: [u64; 3]) -> [u64; 3] {
    for step in &mut ladder {
        *step = (*step).clamp(1, MAX_WAKEUP_LADDER_SECS);
    }
    if ladder[1] < ladder[0] {
        ladder[1] = ladder[0];
    }
    if ladder[2] < ladder[1] {
        ladder[2] = ladder[1];
    }
    ladder
}

/// 强类型可见系统事件分类（全端统一渲染与事件路由基准，严禁文本猜想）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemEventKind {
    TaskCompleted,
    TaskFailed,
    UserTerminated,
    ExternalKilled,
    HardTimeout,
    HardTimeoutWarning,
    DaemonRestarted,
    ProgressPulse,
    /// Event-driven non-terminal update (handoff user input settled / agent PTY change).
    TaskUpdate,
}

impl SystemEventKind {
    /// 判断是否为阶段进度脉冲（用于关键细节折叠策略与冷折叠区别对待）。
    pub const fn is_progress_pulse(self) -> bool {
        matches!(self, Self::ProgressPulse)
    }

    /// 返回对应的 `<system-event type="...">` 属性值。
    pub const fn wire_event_type(self) -> &'static str {
        match self {
            Self::ProgressPulse => "background_task_progress",
            Self::TaskUpdate => "background_task_update",
            Self::HardTimeoutWarning => "hard_timeout_warning",
            Self::TaskCompleted
            | Self::TaskFailed
            | Self::UserTerminated
            | Self::ExternalKilled
            | Self::HardTimeout
            | Self::DaemonRestarted => "background_tasks_interrupt",
        }
    }

    /// 返回对应的 `<system-event priority="...">` 属性值。
    pub const fn wire_priority(self) -> &'static str {
        match self {
            Self::HardTimeoutWarning => "urgent",
            Self::ProgressPulse | Self::TaskUpdate => "normal",
            Self::TaskCompleted
            | Self::TaskFailed
            | Self::UserTerminated
            | Self::ExternalKilled
            | Self::HardTimeout
            | Self::DaemonRestarted => "immediate",
        }
    }
}

/// 系统事件卡片关联的单个后台任务快照（供 UI 结构化渲染卡片与日志抽屉联动）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemEventTaskRef {
    pub task_id: String,
    pub kind: TaskKind,
    pub command: String,
    /// True for persistent PTY tasks (UI pulse accounting / display).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pty: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub duration_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_snippet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_summary: Option<String>,
    /// Generic ownership: "agent" or "user" (external program handoff).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Generic reason code (e.g. external_program_terminated/user_terminated_process).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_detail: Option<String>,
}

/// 挂在 `Message` / `DisplayRecord` / `AgentEvent::VisibleSystemEvent` 上的强类型事件元数据。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemEventMeta {
    pub kind: SystemEventKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<SystemEventTaskRef>,
}

/// 任务在协调器内部的单发退出互斥状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveState {
    Running,
    DrainingExit,
}

/// 统一停机作用域，取代旧版散落的裸杀函数。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CancelScope {
    /// 仅停止当前 Turn 尚未提升的 `<20s` 前台命令；严格保留 `PromotedForeground`、
    /// `DetachedService` 以及持久 PTY 进程（PTY 只能由 `SingleTask` 或 `AllSessionTasks` 终止）。
    TurnForegroundOnly,
    /// 会话删除、项目清理或显式全局关闭：连同常驻 `DetachedService` 一并停止。
    AllSessionTasks,
    /// 指定 `task_id` 精准停机（UI 卡片点停 / `task_ctl action=kill`）。
    SingleTask(String),
}

/// 投递至 `TaskCoordinator` 中断邮箱的后台事件条目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterruptEvent {
    pub task_id: String,
    pub kind: TaskKind,
    pub pty: bool,
    /// Dynamic PTY input owner snapshot: "agent" or "user".
    pub input_owner: Option<String>,
    pub event_kind: SystemEventKind,
    pub command: String,
    pub exit_code: Option<i32>,
    pub duration_secs: u64,
    pub log_path: Option<String>,
    pub summary_text: String,
    pub error_snippet: Option<String>,
    pub progress_summary: Option<String>,
    pub is_terminal: bool,
}

/// 注册在协调器共享账本中的活跃任务记录。
#[derive(Clone, Debug)]
pub struct TrackedTaskEntry {
    pub task_id: String,
    pub kind: TaskKind,
    /// Persistent PTY tasks share foreground-monitor waitability; agent-owned
    /// PTY tasks also share the periodic progress-pulse cadence. User-owned
    /// handoff PTYs stay event-driven (no periodic pulse).
    pub pty: bool,
    pub state: LiveState,
    pub command: String,
    pub pid: u32,
    pub log_path: Option<String>,
    pub hard_limit_secs: u64,
    pub started_at_ms: u64,
    pub started_at: Instant,
    pub warning_sent: bool,
    pub kill: CancellationToken,
}

fn is_regular_pulse_task(task: &TrackedTaskEntry) -> bool {
    matches!(task.kind, TaskKind::PromotedForeground)
}

fn is_pty_pulse_task(task: &TrackedTaskEntry) -> bool {
    task.pty
}

const DEFAULT_PTY_PULSE_INTERVAL_SECS: u64 = 30;
const MIN_PTY_PULSE_INTERVAL_SECS: u64 = 5;
const MAX_PTY_PULSE_INTERVAL_SECS: u64 = 240;
const PTY_PULSE_BACKOFF_MAX_SECS: u64 = 240;

/// 后台任务调度与等待纪律文案（升后台卡片与系统事件卡统一复用，避免多端措辞漂移）。
pub const BACKGROUND_SCHEDULING_GUIDANCE: &str = "Scheduling:\n- Continue other independent work if you have any; if you have no other work at hand, call `wait` and wait according to the actual situation.\n  Do not use `sleep`, because the system automatically shows you the latest incremental log for background tasks and reports their running status and results. Call `read` on the raw log file if and only if all information provided so far is insufficient to judge the situation.";

/// 交互终端（PTY）任务专用的调度与等待纪律文案，补充可主动用 `write_stdin` 接管输入。
pub const PTY_BACKGROUND_SCHEDULING_GUIDANCE: &str = "Scheduling:\n- Continue other independent work if you have any; if you have no other work at hand, call `wait` and wait according to the actual situation, or use `write_stdin` to take over input proactively according to the actual situation.\n  Do not use `sleep`, because the system automatically shows you the latest incremental log for background tasks and reports their running status and results. Call `read` on the raw log file if and only if all information provided so far is insufficient to judge the situation.";

fn scheduling_guidance_for(events: &[InterruptEvent]) -> &'static str {
    if events.iter().any(|ev| ev.pty) {
        PTY_BACKGROUND_SCHEDULING_GUIDANCE
    } else {
        BACKGROUND_SCHEDULING_GUIDANCE
    }
}

/// 交互终端（PTY）运行异常或长时间静默时的主动终止指引；`task_id` 可传具体 ID 或占位符。
fn pty_termination_guidance(task_id: &str) -> String {
    format!(
        "- If this terminal runs much longer than expected (e.g. should finish in 1 minute but has run 5 minutes), outputs or behaves abnormally, or has no input/output for over 5 minutes with no user takeover activity, no user approval is needed: please terminate it directly to save system resources and finish:\n  `task_ctl(action=\"kill\", task_id=\"{task_id}\", reason=\"...\")`."
    )
}

fn normalize_pty_pulse_interval_secs(secs: u64) -> u64 {
    secs.clamp(MIN_PTY_PULSE_INTERVAL_SECS, MAX_PTY_PULSE_INTERVAL_SECS)
}

#[derive(Clone, Copy)]
struct PtyPulseState {
    current_interval_secs: u64,
    next_pulse_at: Instant,
    user_owned: bool,
    paused_remaining: Option<Duration>,
}

fn is_waitable_task(task: &TrackedTaskEntry) -> bool {
    matches!(
        task.kind,
        TaskKind::PromotedForeground | TaskKind::UserHandoff
    ) || task.pty
}

fn merge_task_update_summary(existing: &str, incoming: &str) -> String {
    const MERGED_MAX_BYTES: usize = 12_000;
    if existing.trim().is_empty() {
        return incoming.to_string();
    }
    if incoming.trim().is_empty() {
        return existing.to_string();
    }
    let combined = format!("{}\n{}", existing.trim_end(), incoming.trim_start());
    if combined.len() <= MERGED_MAX_BYTES {
        return combined;
    }
    let mut cut = incoming.len().min(MERGED_MAX_BYTES);
    while cut > 0 && !incoming.is_char_boundary(cut) {
        cut -= 1;
    }
    format!(
        "[earlier update omitted to fit context budget]\n{}",
        &incoming[..cut]
    )
}

fn current_pulse_deadline(state: &CoordState) -> Option<(Instant, u64)> {
    let mut best: Option<(Instant, u64)> = None;
    if state
        .tasks
        .values()
        .any(|t| is_regular_pulse_task(t) && matches!(t.state, LiveState::Running))
    {
        let deadline = state.last_api_activity_at + Duration::from_secs(state.pulse_step_secs);
        best = Some((deadline, state.pulse_step_secs));
    }
    for task in state.tasks.values() {
        if !is_pty_pulse_task(task) || !matches!(task.state, LiveState::Running) {
            continue;
        }
        if let Some(pty) = state.pty_pulses.get(&task.task_id) {
            if pty.user_owned {
                continue;
            }
            if best.map_or(true, |(existing, _)| pty.next_pulse_at < existing) {
                best = Some((pty.next_pulse_at, pty.current_interval_secs));
            }
        }
    }
    best
}

fn due_pulse_tasks_locked(state: &CoordState, now: Instant) -> Vec<TrackedTaskEntry> {
    let has_regular = state
        .tasks
        .values()
        .any(|t| is_regular_pulse_task(t) && matches!(t.state, LiveState::Running));
    let regular_due = has_regular
        && now >= state.last_api_activity_at + Duration::from_secs(state.pulse_step_secs);
    let mut due: Vec<TrackedTaskEntry> = Vec::new();
    for task in state.tasks.values() {
        if !matches!(task.state, LiveState::Running) || task.kill.is_cancelled() {
            continue;
        }
        if regular_due && is_regular_pulse_task(task) {
            due.push(task.clone());
            continue;
        }
        if is_pty_pulse_task(task) {
            if let Some(pty) = state.pty_pulses.get(&task.task_id) {
                if !pty.user_owned && now >= pty.next_pulse_at {
                    due.push(task.clone());
                }
            }
        }
    }
    due
}

struct CoordState {
    events: Vec<InterruptEvent>,
    tasks: HashMap<String, TrackedTaskEntry>,
    waiting_in_held_turn: bool,
    turn_active: bool,
    held_epoch: u64,
    wakeup_tx: Option<mpsc::UnboundedSender<()>>,
    pulse_step_secs: u64,
    pulse_ladder_secs: [u64; 3],
    last_api_activity_at: Instant,
    pty_pulse_base_interval_secs: u64,
    pty_pulses: HashMap<String, PtyPulseState>,
}

/// RAII 提升门闸守卫：构造时点亮 `promoting_active`，析构时熄灯并唤醒阻塞中的中断投递。
pub struct PromotionGateGuard<'a> {
    coord: &'a TaskCoordinator,
}

impl Drop for PromotionGateGuard<'_> {
    fn drop(&mut self) {
        self.coord.promoting_active.fetch_sub(1, Ordering::Release);
        self.coord.barrier_notify.notify_waiters();
    }
}

/// Adaptive-Sentry 2.0 核心并发协调器（`std::sync::Mutex` + 优先门闸 + 唤醒门铃）。
pub struct TaskCoordinator {
    state_mutex: Mutex<CoordState>,
    promoting_active: AtomicUsize,
    barrier_notify: Notify,
    scheduler_notify: Notify,
    early_promote_tx: tokio::sync::watch::Sender<u64>,
}

impl Default for TaskCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskCoordinator {
    pub fn new() -> Self {
        let (early_promote_tx, _) = tokio::sync::watch::channel(0u64);
        Self {
            state_mutex: Mutex::new(CoordState {
                events: Vec::new(),
                tasks: HashMap::new(),
                waiting_in_held_turn: false,
                turn_active: false,
                held_epoch: 0,
                wakeup_tx: None,
                pulse_step_secs: DEFAULT_WAKEUP_LADDER_SECS[1],
                pulse_ladder_secs: DEFAULT_WAKEUP_LADDER_SECS,
                last_api_activity_at: Instant::now(),
                pty_pulse_base_interval_secs: DEFAULT_PTY_PULSE_INTERVAL_SECS,
                pty_pulses: HashMap::new(),
            }),
            promoting_active: AtomicUsize::new(0),
            barrier_notify: Notify::new(),
            scheduler_notify: Notify::new(),
            early_promote_tx,
        }
    }

    /// 绑定外层调度器（`CodingRuntime`）持有的唤醒门铃发送端。
    pub fn bind_wakeup_channel(&self, tx: mpsc::UnboundedSender<()>) {
        let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.wakeup_tx = Some(tx);
    }

    /// 检查当前是否仍有存活的外层 `CodingRuntime` 事件循环监听器。
    pub fn has_live_wakeup_channel(&self) -> bool {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.wakeup_tx.as_ref().is_some_and(|tx| !tx.is_closed())
    }

    /// 记录外层运行时是否正在执行活跃回合（未进 `held_turn` 休眠前也算可即时送达中断）。
    pub fn set_turn_active(&self, active: bool) {
        {
            let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
            g.turn_active = active;
        }
        self.scheduler_notify.notify_one();
    }

    /// 后台任务退出时是否可即时唤醒或并入当前对话（仅当监听器存活且处于活跃回合或 `held_turn` 休眠时为真）。
    pub fn can_deliver_live_interrupt(&self) -> bool {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.wakeup_tx.as_ref().is_some_and(|tx| !tx.is_closed())
            && (g.turn_active || g.waiting_in_held_turn)
    }

    /// 查询当前是否处于 `held_turn` 休眠，若是则返回当前代际版本号以防跨代误投脉冲。
    pub fn current_held_epoch(&self) -> Option<u64> {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.waiting_in_held_turn.then_some(g.held_epoch)
    }

    /// 订阅 `<20s` 前台命令提前转后台信号（供 `bash` 在「立即发送」或 API 抢占时立即升级进看板）。
    pub fn subscribe_early_promote(&self) -> tokio::sync::watch::Receiver<u64> {
        self.early_promote_tx.subscribe()
    }

    /// 通知当前正在运行 `<20s` 前台命令的工具立刻提前升级进后台看板，而不是被硬杀。
    pub fn request_early_promote(&self) {
        self.early_promote_tx
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
        self.scheduler_notify.notify_one();
    }

    /// 进入 20s 提升 / `held_turn` 优先门闸（微秒级同步临界区）。
    pub fn enter_promotion_gate(&self) -> PromotionGateGuard<'_> {
        self.promoting_active.fetch_add(1, Ordering::Release);
        PromotionGateGuard { coord: self }
    }

    /// 更新 Bash 进程唤醒阶梯（来自配置）；自动归一化后立即影响后续脉冲步长。
    pub fn set_pulse_ladder_secs(&self, ladder: [u64; 3]) {
        let normalized = normalize_wakeup_ladder_secs(ladder);
        {
            let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
            let at_max = g.pulse_step_secs >= g.pulse_ladder_secs[2];
            g.pulse_ladder_secs = normalized;
            g.pulse_step_secs = if at_max { normalized[2] } else { normalized[1] };
        }
        self.scheduler_notify.notify_one();
    }

    /// 更新交互终端（agent-owned PTY）基础巡视间隔（秒，归一化 5..=240）。
    pub fn set_pty_pulse_interval_secs(&self, secs: u64) {
        let normalized = normalize_pty_pulse_interval_secs(secs);
        {
            let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
            g.pty_pulse_base_interval_secs = normalized;
            let now = Instant::now();
            for pty in g.pty_pulses.values_mut() {
                pty.current_interval_secs = normalized;
                if pty.user_owned {
                    pty.paused_remaining = Some(Duration::from_secs(normalized));
                } else {
                    pty.next_pulse_at = now + Duration::from_secs(normalized);
                }
            }
        }
        self.scheduler_notify.notify_one();
    }

    /// Switch a PTY task's input owner. User takeover pauses the periodic
    /// countdown while preserving remaining time; returning to agent resumes it.
    pub fn set_pty_input_owner(&self, task_id: &str, user_owned: bool) {
        let mut changed = false;
        {
            let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
            let base = g.pty_pulse_base_interval_secs;
            let now = Instant::now();
            let is_pty = g.tasks.get(task_id).is_some_and(|t| t.pty);
            if is_pty {
                let pty =
                    g.pty_pulses
                        .entry(task_id.to_string())
                        .or_insert_with(|| PtyPulseState {
                            current_interval_secs: base,
                            next_pulse_at: now + Duration::from_secs(base),
                            user_owned: false,
                            paused_remaining: None,
                        });
                if pty.user_owned != user_owned {
                    if user_owned {
                        pty.paused_remaining =
                            Some(pty.next_pulse_at.saturating_duration_since(now));
                        pty.user_owned = true;
                    } else {
                        let remaining = pty.paused_remaining.take().unwrap_or_else(|| {
                            Duration::from_secs(pty.current_interval_secs.min(base))
                        });
                        pty.user_owned = false;
                        pty.next_pulse_at = now + remaining;
                    }
                    changed = true;
                }
            }
        }
        if changed {
            self.scheduler_notify.notify_one();
        }
    }

    /// Record real PTY input/output activity: reset the task's backoff to base.
    /// Ownership/waits/toggles alone must not call this.
    pub fn note_pty_activity(&self, task_id: &str) {
        let mut changed = false;
        {
            let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
            let base = g.pty_pulse_base_interval_secs;
            let now = Instant::now();
            if let Some(pty) = g.pty_pulses.get_mut(task_id) {
                pty.current_interval_secs = base;
                if pty.user_owned {
                    pty.paused_remaining = Some(Duration::from_secs(base));
                } else {
                    pty.next_pulse_at = now + Duration::from_secs(base);
                }
                changed = true;
            }
        }
        if changed {
            self.scheduler_notify.notify_one();
        }
    }

    /// Record the delta result of a periodic PTY pulse: activity resets to base,
    /// silence grows the interval by base up to 240s.
    pub fn record_pty_pulse_result(&self, task_id: &str, had_delta: bool) {
        let mut changed = false;
        {
            let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
            let base = g.pty_pulse_base_interval_secs;
            let now = Instant::now();
            if let Some(pty) = g.pty_pulses.get_mut(task_id) {
                if had_delta {
                    pty.current_interval_secs = base;
                } else {
                    pty.current_interval_secs = pty
                        .current_interval_secs
                        .saturating_add(base)
                        .clamp(base, PTY_PULSE_BACKOFF_MAX_SECS);
                }
                if pty.user_owned {
                    pty.paused_remaining = Some(Duration::from_secs(pty.current_interval_secs));
                } else {
                    pty.next_pulse_at = now + Duration::from_secs(pty.current_interval_secs);
                }
                changed = true;
            }
        }
        if changed {
            self.scheduler_notify.notify_one();
        }
    }

    /// 注册后台任务（升级阈值或 `background: true` 常驻）；当新增首个升级后台任务时复位首检脉冲步长。
    pub fn register_task(&self, entry: TrackedTaskEntry) {
        {
            let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
            let had_regular = g.tasks.values().any(is_regular_pulse_task);
            let is_regular = is_regular_pulse_task(&entry);
            let is_pty = entry.pty;
            let task_id = entry.task_id.clone();
            let legacy_user_owned = entry.kind == TaskKind::UserHandoff;
            g.tasks.insert(task_id.clone(), entry);
            let now = Instant::now();
            let base = g.pty_pulse_base_interval_secs;
            if is_regular && !had_regular {
                g.pulse_step_secs = g.pulse_ladder_secs[1];
                g.last_api_activity_at = now;
            }
            if is_pty {
                g.pty_pulses.insert(
                    task_id,
                    PtyPulseState {
                        current_interval_secs: base,
                        next_pulse_at: now + Duration::from_secs(base),
                        user_owned: legacy_user_owned,
                        paused_remaining: legacy_user_owned.then(|| Duration::from_secs(base)),
                    },
                );
            }
        }
        self.scheduler_notify.notify_one();
    }

    /// 原子认领后台任务退出通知签发权（`Running -> DrainingExit`），杜绝 2s 排空窗重复发卡。
    pub fn claim_task_exit(&self, task_id: &str) -> bool {
        let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = g.tasks.get_mut(task_id) {
            if matches!(entry.state, LiveState::Running) {
                entry.state = LiveState::DrainingExit;
                return true;
            }
        }
        false
    }

    /// 将单个中断事件推送到邮箱（[`Self::push_interrupt_batch_blocking_gate`] 的便捷封装）。
    pub async fn push_interrupt_blocking_gate(&self, event: InterruptEvent) {
        self.push_interrupt_batch_blocking_gate(vec![event]).await;
    }

    /// 原子推送一批中断事件到邮箱：若 `promoting_active > 0` 则异步礼让至提升门闸退出后执行；
    /// 终结事件同步从活跃账本摘除，过滤已退出任务的陈旧脉冲，并在处于 `held_turn` 时仅按响一次唤醒门铃。
    pub async fn push_interrupt_batch_blocking_gate(&self, events: Vec<InterruptEvent>) {
        self.push_interrupt_batch_for_held_epoch(events, None).await;
    }

    /// 带 `held_epoch` 代际校验的批量中断推送：仅当仍处于预期的休眠代际时才允许 `ProgressPulse` / 预警落箱，
    /// 防止采样期间回合被取消或退出休眠后陈旧脉冲误冲进非休眠会话。
    pub async fn push_interrupt_batch_for_held_epoch(
        &self,
        events: Vec<InterruptEvent>,
        expected_held_epoch: Option<u64>,
    ) {
        self.push_interrupt_batch_inner(events, expected_held_epoch, false, false, false)
            .await;
    }

    /// 推送定时巡检产出的 `ProgressPulse`：仅当仍处于预期的 `held_epoch` 休眠代际且至少提交一条脉冲时，
    /// 才原子推进 `last_api_activity_at` 与 `pulse_step_secs`，避免并发 `Submit` 抢先唤醒时丢失到期脉冲。
    pub async fn push_sleep_pulse_batch_for_held_epoch(
        &self,
        events: Vec<InterruptEvent>,
        expected_held_epoch: u64,
    ) {
        self.push_interrupt_batch_inner(events, Some(expected_held_epoch), true, false, false)
            .await;
    }

    /// 用户在活跃回合内主动发起转向（`Steer` / `UrgentSteer`）且恰好沙漏到期时，将已生成的 `ProgressPulse`
    /// 直接压入邮箱顶部（豁免 `waiting_in_held_turn` 限制），确保模型在下轮优先看到脉冲再看到转向消息。
    pub async fn push_interrupts_for_active_turn(&self, events: Vec<InterruptEvent>) {
        self.push_interrupt_batch_inner(events, None, false, true, false)
            .await;
    }

    /// Event-driven non-terminal task update (handoff user input settled /
    /// agent PTY change). Accepted even while idle; wakes a synthetic turn.
    pub async fn push_task_update(&self, events: Vec<InterruptEvent>) {
        self.push_interrupt_batch_inner(events, None, false, true, true)
            .await;
    }

    /// Backward-compatible alias for handoff-specific callers.
    pub async fn push_handoff_update(&self, events: Vec<InterruptEvent>) {
        self.push_task_update(events).await;
    }

    async fn push_interrupt_batch_inner(
        &self,
        events: Vec<InterruptEvent>,
        expected_held_epoch: Option<u64>,
        advance_pulse_on_commit: bool,
        allow_active_turn_pulse: bool,
        allow_idle_pulse: bool,
    ) {
        if events.is_empty() {
            return;
        }
        let batch_has_regular_pulse = events.iter().any(|event| {
            event.event_kind == SystemEventKind::ProgressPulse
                && matches!(event.kind, TaskKind::PromotedForeground)
        });
        let (pushed_any, should_wake, wakeup_tx) = loop {
            let notified = self.barrier_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.promoting_active.load(Ordering::Acquire) == 0 {
                let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
                if self.promoting_active.load(Ordering::Acquire) == 0 {
                    let mut pushed = 0usize;
                    let mut pushed_pulses = 0usize;
                    for mut event in events {
                        if event.event_kind == SystemEventKind::ProgressPulse {
                            let epoch_valid = if allow_idle_pulse {
                                true
                            } else if allow_active_turn_pulse {
                                g.turn_active || g.waiting_in_held_turn
                            } else {
                                g.waiting_in_held_turn
                                    && expected_held_epoch.map_or(true, |ep| ep == g.held_epoch)
                            };
                            let task_running = matches!(
                                g.tasks.get(&event.task_id),
                                Some(entry) if matches!(entry.state, LiveState::Running)
                            );
                            if !epoch_valid || !task_running {
                                continue;
                            }
                            pushed_pulses += 1;
                        } else if event.event_kind == SystemEventKind::HardTimeoutWarning {
                            if let Some(ep) = expected_held_epoch {
                                if !g.waiting_in_held_turn || ep != g.held_epoch {
                                    continue;
                                }
                            } else if !g.waiting_in_held_turn && !g.turn_active {
                                continue;
                            }
                        }
                        if event.event_kind == SystemEventKind::TaskUpdate {
                            let task_running = matches!(
                                g.tasks.get(&event.task_id),
                                Some(entry) if matches!(entry.state, LiveState::Running)
                            );
                            if !task_running {
                                continue;
                            }
                            if let Some(existing) = g.events.iter_mut().rev().find(|ev| {
                                ev.event_kind == SystemEventKind::TaskUpdate
                                    && ev.task_id == event.task_id
                            }) {
                                existing.summary_text = merge_task_update_summary(
                                    &existing.summary_text,
                                    &event.summary_text,
                                );
                                if event.progress_summary.is_some() {
                                    existing.progress_summary = event.progress_summary;
                                }
                                existing.duration_secs = event.duration_secs;
                                if event.log_path.is_some() {
                                    existing.log_path = event.log_path;
                                }
                                existing.exit_code = event.exit_code;
                                pushed += 1;
                                continue;
                            }
                        }
                        if event.is_terminal {
                            g.tasks.remove(&event.task_id);
                            g.pty_pulses.remove(&event.task_id);
                            // 终结事件入箱时同步清除同任务尚未消费的非终结旧更新，避免退出卡后仍展示 running。
                            g.events.retain(|ev| {
                                !(ev.task_id == event.task_id
                                    && matches!(
                                        ev.event_kind,
                                        SystemEventKind::TaskUpdate
                                            | SystemEventKind::ProgressPulse
                                            | SystemEventKind::HardTimeoutWarning
                                    ))
                            });
                        }
                        g.events.push(event);
                        pushed += 1;
                    }
                    if advance_pulse_on_commit && pushed_pulses > 0 {
                        let now = Instant::now();
                        if batch_has_regular_pulse {
                            g.last_api_activity_at = now;
                            g.pulse_step_secs = g.pulse_ladder_secs[2];
                        }
                    }
                    if pushed > 0 && !g.tasks.values().any(is_regular_pulse_task) {
                        g.pulse_step_secs = INITIAL_PULSE_STEP_SECS;
                    }
                    let (wake, tx) = if pushed > 0 {
                        let held_wake = std::mem::replace(&mut g.waiting_in_held_turn, false);
                        if held_wake {
                            g.held_epoch = g.held_epoch.wrapping_add(1);
                        }
                        // An idle native session (no active turn, no held turn) still needs a
                        // wake so terminal/handoff-update events become a visible system-event
                        // turn. Active turns drain pending interrupts at the next model boundary.
                        let idle_wake = !held_wake && !g.turn_active;
                        let should_wake = held_wake || idle_wake;
                        let tx = if should_wake {
                            g.wakeup_tx.clone()
                        } else {
                            None
                        };
                        (should_wake, tx)
                    } else {
                        (false, None)
                    };
                    break (pushed > 0, wake, tx);
                }
            }
            notified.await;
        };
        if pushed_any {
            self.scheduler_notify.notify_one();
            if should_wake {
                if let Some(tx) = wakeup_tx {
                    let _ = tx.send(());
                }
            }
        }
    }

    /// 离线（非活跃/非休眠）任务退出并已直写持久化 `PendingClosure` 后，从活跃台账摘除条目且不投递实时中断。
    pub fn finish_task_without_interrupt(&self, task_id: &str) {
        {
            let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
            g.tasks.remove(task_id);
            g.pty_pulses.remove(task_id);
            if !g.tasks.values().any(is_regular_pulse_task) {
                g.pulse_step_secs = g.pulse_ladder_secs[1];
            }
        }
        self.scheduler_notify.notify_one();
    }

    /// 在 `StopReason::Stopped` 检查点持优先门闸尝试切入 `held_turn` 挂起态。
    /// 若邮箱已有待交付事件或已无运行中的可等待任务（前台托管 / handoff / PTY），立即撤销挂起并返回待交付事件切片。
    pub fn try_enter_held_turn(&self) -> Result<(), Vec<InterruptEvent>> {
        let _gate = self.enter_promotion_gate();
        let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        let has_running_waitable = g
            .tasks
            .values()
            .any(|t| is_waitable_task(t) && matches!(t.state, LiveState::Running));
        if !g.events.is_empty() || !has_running_waitable {
            g.waiting_in_held_turn = false;
            g.held_epoch = g.held_epoch.wrapping_add(1);
            Err(std::mem::take(&mut g.events))
        } else {
            g.waiting_in_held_turn = true;
            g.held_epoch = g.held_epoch.wrapping_add(1);
            drop(g);
            self.scheduler_notify.notify_one();
            Ok(())
        }
    }

    /// 状态 C / 状态 E：解除 `held_turn` 挂起标记并一次性抽干中断邮箱。
    pub fn clear_held_turn_and_drain(&self) -> Vec<InterruptEvent> {
        let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.waiting_in_held_turn = false;
        g.held_epoch = g.held_epoch.wrapping_add(1);
        std::mem::take(&mut g.events)
    }

    /// 回合取消/手动停止时解除 `held_turn`，丢弃无消费价值的 `ProgressPulse`，并推进休眠代际阻止在途脉冲回灌。
    pub fn clear_held_turn_and_discard_pulses(&self) -> Vec<InterruptEvent> {
        let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.waiting_in_held_turn = false;
        g.held_epoch = g.held_epoch.wrapping_add(1);
        let mut drained = std::mem::take(&mut g.events);
        drained.retain(|ev| ev.event_kind != SystemEventKind::ProgressPulse);
        drained
    }

    /// 清理邮箱中残余的 `ProgressPulse`（如非休眠或取消窗口中滞留的巡检脉冲）。
    pub fn discard_progress_pulses(&self) {
        let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.events
            .retain(|ev| ev.event_kind != SystemEventKind::ProgressPulse);
    }

    /// 无阻塞检查邮箱中是否存在未消费的中断事件。
    pub fn has_pending_interrupts(&self) -> bool {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        !g.events.is_empty()
    }

    /// 一次性抽干邮箱中全部已就绪中断事件（Epoch Drain）。
    pub fn drain_pending_interrupts(&self) -> Vec<InterruptEvent> {
        let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut g.events)
    }

    /// 查询当前是否仍有处于 `Running` 态的前台托管任务。
    pub fn has_running_promoted(&self) -> bool {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.tasks.values().any(|t| {
            t.kind == TaskKind::PromotedForeground && matches!(t.state, LiveState::Running)
        })
    }

    /// 查询是否有处于 `Running` 态的用户 handoff 任务（completion-only wait）。
    pub fn has_running_user_handoff(&self) -> bool {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.tasks
            .values()
            .any(|t| t.kind == TaskKind::UserHandoff && matches!(t.state, LiveState::Running))
    }

    /// 查询当前是否存在任意可 wait 的任务（PromotedForeground、UserHandoff 或 PTY）。
    pub fn has_running_waitable(&self) -> bool {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.tasks
            .values()
            .any(|t| is_waitable_task(t) && matches!(t.state, LiveState::Running))
    }

    /// 查询当前是否存在已退出、正在 2s 排空日志中的后台任务（供唤醒聚合短等窗口判定）。
    pub fn has_draining_exit_tasks(&self) -> bool {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.tasks
            .values()
            .any(|t| matches!(t.state, LiveState::DrainingExit))
    }

    /// 查询当前是否仍有任意存活的 `DetachedService` 常驻后台任务（供看门狗豁免判定）。
    pub fn has_running_detached(&self) -> bool {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.tasks
            .values()
            .any(|t| t.kind == TaskKind::DetachedService && matches!(t.state, LiveState::Running))
    }

    /// 仅拷贝当前处于 `Running` 态的 `PromotedForeground` 任务快照（供锁外体检与超限裁决）。
    pub fn running_promoted_snapshot(&self) -> Vec<TrackedTaskEntry> {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.tasks
            .values()
            .filter(|t| {
                t.kind == TaskKind::PromotedForeground && matches!(t.state, LiveState::Running)
            })
            .cloned()
            .collect()
    }

    /// 查询指定任务是否仍注册且处于 `Running` 态。
    pub fn is_task_running(&self, task_id: &str) -> bool {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        matches!(
            g.tasks.get(task_id),
            Some(entry) if matches!(entry.state, LiveState::Running)
        )
    }

    /// 记录一次真实模型 API 交互，顺延全局唯一保活心跳时钟。
    pub fn record_api_activity(&self) {
        {
            let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
            g.last_api_activity_at = Instant::now();
        }
        self.scheduler_notify.notify_one();
    }

    /// 计算最早到期的脉冲检查时刻（promoted foreground 与 agent-owned PTY 使用独立时钟）。
    pub fn next_pulse_deadline(&self) -> Option<Instant> {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        current_pulse_deadline(&g).map(|(deadline, _)| deadline)
    }

    /// 仅当当前真实处于 `held_turn` 休眠态且有活跃监控任务时返回下次脉冲触发时刻，
    /// 避免非休眠或已停止会话上的调度循环空转或误投脉冲。
    pub fn next_sleep_pulse_deadline(&self) -> Option<Instant> {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        if !g.waiting_in_held_turn {
            return None;
        }
        current_pulse_deadline(&g).map(|(deadline, _)| deadline)
    }

    /// 返回下次保底脉冲的剩余时间与对应步长（秒），供任务面板沙漏展示。
    pub fn next_pulse_countdown(&self) -> Option<(Duration, u64)> {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        let (deadline, step) = current_pulse_deadline(&g)?;
        Some((deadline.saturating_duration_since(Instant::now()), step))
    }

    /// 检查当前邮箱里是否已有一条等待消费的 `ProgressPulse`。
    pub fn has_pending_progress_pulse(&self) -> bool {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.events
            .iter()
            .any(|ev| ev.event_kind == SystemEventKind::ProgressPulse)
    }

    /// 当定时休眠巡检到达阈值时快照待采样的活跃前台任务列表（不提前拨快时钟，待提交时原子推进）。
    pub fn due_pulse_tasks_for_sleep(&self, expected_held_epoch: u64) -> Vec<TrackedTaskEntry> {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        if !g.waiting_in_held_turn || g.held_epoch != expected_held_epoch {
            return Vec::new();
        }
        due_pulse_tasks_locked(&g, Instant::now())
    }

    /// 在用户消息/转向边界检查沙漏是否已到期：若到期则原子推进梯度时钟并认领待采样任务列表，
    /// 让调用方把本次到期的 `ProgressPulse` 插入到用户消息之前。
    pub fn claim_due_pulse_tasks(&self) -> Vec<TrackedTaskEntry> {
        let tasks = {
            let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let due = due_pulse_tasks_locked(&g, now);
            if due.is_empty() {
                return Vec::new();
            }
            if due.iter().any(is_regular_pulse_task) {
                g.last_api_activity_at = now;
                g.pulse_step_secs = g.pulse_ladder_secs[2];
            }
            due
        };
        self.scheduler_notify.notify_one();
        tasks
    }

    /// 推送完一次阶段巡检后推进心跳时钟到配置阶梯封顶步长并刷新活动时间戳。
    pub fn advance_pulse_after_emit(&self) {
        {
            let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            g.last_api_activity_at = now;
            g.pulse_step_secs = g.pulse_ladder_secs[2];
        }
        self.scheduler_notify.notify_one();
    }

    #[doc(hidden)]
    pub fn backdate_pulse_activity_for_test(&self, ago: Duration) {
        let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(past) = Instant::now().checked_sub(ago) {
            g.last_api_activity_at = past;
        }
    }

    #[doc(hidden)]
    pub fn pty_pulse_current_interval_for_test(&self, task_id: &str) -> Option<u64> {
        let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        g.pty_pulses
            .get(task_id)
            .map(|pty| pty.current_interval_secs)
    }

    #[doc(hidden)]
    pub fn backdate_pty_pulse_activity_for_test(&self, ago: Duration) {
        let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(past) = Instant::now().checked_sub(ago) {
            for pty in g.pty_pulses.values_mut() {
                pty.next_pulse_at = past;
                pty.user_owned = false;
                pty.paused_remaining = None;
            }
        }
    }

    /// 原子认领任务一次性 120s 临界预警发送资格；仅首个调用方返回 `true`。
    pub fn mark_warning_sent(&self, task_id: &str) -> bool {
        let mut g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
        match g.tasks.get_mut(task_id) {
            Some(entry) if matches!(entry.state, LiveState::Running) && !entry.warning_sent => {
                entry.warning_sent = true;
                true
            }
            _ => false,
        }
    }

    /// 订阅全局脉冲调度器的账本变化通知。
    pub fn scheduler_notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.scheduler_notify.notified()
    }

    /// 按作用域取消后台任务并触发内部取消令牌；所有阻塞 syscall 都在锁外由调用方处理。
    pub fn cancel_tasks(&self, scope: CancelScope) -> Vec<TrackedTaskEntry> {
        let matched: Vec<TrackedTaskEntry> = {
            let g = self.state_mutex.lock().unwrap_or_else(|e| e.into_inner());
            g.tasks
                .values()
                .filter(|entry| match &scope {
                    // 手动停轮仅清理未升级的 `<20s` 前台命令；已转入看板的 `PromotedForeground` 与 `DetachedService` 均保留存活。
                    CancelScope::TurnForegroundOnly => false,
                    CancelScope::AllSessionTasks => true,
                    CancelScope::SingleTask(target_id) => entry.task_id == *target_id,
                })
                .cloned()
                .collect()
        };
        for entry in &matched {
            entry.kill.cancel();
        }
        self.scheduler_notify.notify_one();
        matched
    }

    /// 按事件语义类型拆组并批格式化就绪中断事件：同类事件合并入同一张消息卡，异类事件保持各自语义卡一次打包下发。
    pub fn format_interrupt_messages(events: &[InterruptEvent]) -> Vec<(String, SystemEventMeta)> {
        if events.is_empty() {
            return Vec::new();
        }
        let mut kinds: Vec<SystemEventKind> = Vec::new();
        for ev in events {
            if !kinds.contains(&ev.event_kind) {
                kinds.push(ev.event_kind);
            }
        }
        kinds.sort_by_key(|k| std::cmp::Reverse(event_kind_rank(*k)));
        kinds
            .into_iter()
            .map(|kind| {
                let bucket: Vec<InterruptEvent> = events
                    .iter()
                    .filter(|ev| ev.event_kind == kind)
                    .cloned()
                    .collect();
                Self::format_interrupt_message(&bucket)
            })
            .collect()
    }

    /// 将一批就绪中断事件合并格式化为纯净英文 `<system-event>` 正文与强类型元数据。
    pub fn format_interrupt_message(events: &[InterruptEvent]) -> (String, SystemEventMeta) {
        let dominant_kind = dominant_event_kind(events);
        let task_refs: Vec<SystemEventTaskRef> = events
            .iter()
            .map(|ev| SystemEventTaskRef {
                task_id: ev.task_id.clone(),
                kind: ev.kind,
                command: ev.command.clone(),
                pty: ev.pty,
                exit_code: ev.exit_code,
                duration_secs: ev.duration_secs,
                log_path: ev.log_path.clone(),
                error_snippet: ev.error_snippet.clone(),
                progress_summary: ev.progress_summary.clone(),
                owner: ev.input_owner.clone().or_else(|| {
                    Some(match ev.kind {
                        TaskKind::UserHandoff => "user".to_string(),
                        _ => "agent".to_string(),
                    })
                }),
                reason_code: Some(
                    match ev.event_kind {
                        SystemEventKind::TaskCompleted => "external_program_exited",
                        SystemEventKind::TaskFailed => "external_program_failed",
                        SystemEventKind::ExternalKilled => "external_program_terminated",
                        SystemEventKind::UserTerminated => "user_terminated_process",
                        SystemEventKind::HardTimeout => "hard_timeout",
                        SystemEventKind::DaemonRestarted => "daemon_restarted",
                        SystemEventKind::HardTimeoutWarning => "hard_timeout_warning",
                        SystemEventKind::ProgressPulse => "progress_pulse",
                        SystemEventKind::TaskUpdate => "background_task_update",
                    }
                    .to_string(),
                ),
                reason_detail: ev.summary_text.clone().into(),
            })
            .collect();
        let meta = SystemEventMeta {
            kind: dominant_kind,
            tasks: task_refs,
        };

        let mut body = String::new();
        body.push_str(&format!(
            "<system-event type=\"{}\" priority=\"{}\">\n\n",
            dominant_kind.wire_event_type(),
            dominant_kind.wire_priority()
        ));

        match dominant_kind {
            SystemEventKind::ProgressPulse => {
                body.push_str("[System Notice: Background Task Progress Check]\n\n");
                for ev in events {
                    if !ev.summary_text.trim().is_empty() {
                        body.push_str(ev.summary_text.trim());
                        body.push_str("\n\n");
                    } else {
                        body.push_str(&format!(
                            "- Task [{}] running for {}\n",
                            ev.task_id,
                            format_duration_compact(ev.duration_secs)
                        ));
                    }
                }
                body.push_str(scheduling_guidance_for(events));
                if events.iter().any(|ev| ev.pty) {
                    body.push('\n');
                    body.push_str(&pty_termination_guidance("<task_id>"));
                }
            }
            SystemEventKind::TaskUpdate => {
                body.push_str("[System Notice: Background Task Update]\n\n");
                for ev in events {
                    if !ev.summary_text.trim().is_empty() {
                        body.push_str(ev.summary_text.trim());
                        body.push_str("\n\n");
                    } else {
                        body.push_str(&format!(
                            "- Task [{}] updated ({})\n",
                            ev.task_id,
                            format_duration_compact(ev.duration_secs)
                        ));
                    }
                }
                body.push_str(scheduling_guidance_for(events));
            }
            SystemEventKind::HardTimeoutWarning => {
                body.push_str("[System Warning: Background Task Approaching Hard Timeout]\n\n");
                for ev in events {
                    body.push_str(ev.summary_text.trim());
                    body.push_str("\n\n");
                }
                body.push_str(
                    "[Action Required]: If the process is nearly finished and still producing output, call `wait` to enter sleep and wait for the next notification; otherwise call `task_ctl(action=\"kill\", task_id=...)`.",
                );
            }
            SystemEventKind::UserTerminated => {
                body.push_str("[System Interrupt: Background Task Terminated by User]\n\n");
                for ev in events {
                    body.push_str(ev.summary_text.trim());
                    body.push_str("\n\n");
                }
                body.push_str(
                    "[Core Execution Discipline]: Respect the user's explicit cancellation intent. Do NOT automatically rerun the stopped command; pause and confirm the next step with the user.",
                );
            }
            SystemEventKind::ExternalKilled => {
                body.push_str(
                    "[System Interrupt: Background Task Terminated by External Process/Signal]\n\n",
                );
                for ev in events {
                    body.push_str(ev.summary_text.trim());
                    body.push_str("\n\n");
                }
                body.push_str(
                    "[Action Required]: Do NOT blindly retry the terminated process; inspect the retained log path above and clarify the cause with the user before restarting.",
                );
            }
            SystemEventKind::HardTimeout => {
                body.push_str(
                    "[System Interrupt: Background Task Killed at Configured Hard Timeout]\n\n",
                );
                for ev in events {
                    body.push_str(ev.summary_text.trim());
                    body.push_str("\n\n");
                }
                body.push_str(
                    "[Action Required]: Inspect the preserved log file above, adjust scope or parameters, and report the timeout cause before continuing.",
                );
            }
            SystemEventKind::DaemonRestarted => {
                body.push_str(
                    "[System Interrupt: Prior Daemon Restart Ended Unfinished Tasks]\n\n",
                );
                for ev in events {
                    body.push_str(ev.summary_text.trim());
                    body.push_str("\n\n");
                }
                body.push_str(
                    "[Action Required]: Review the preserved log tails above and decide with the user whether to rerun any interrupted task.",
                );
            }
            SystemEventKind::TaskFailed | SystemEventKind::TaskCompleted => {
                body.push_str("[System Interrupt: Background Tasks Finished]\n\n");
                for ev in events {
                    if !ev.summary_text.trim().is_empty() {
                        body.push_str(ev.summary_text.trim());
                        body.push_str("\n\n");
                    } else {
                        let status = match ev.exit_code {
                            Some(0) => "Completed (Exit Code 0)".to_string(),
                            Some(code) => format!("Failed (Exit Code {code})"),
                            None => "Terminated".to_string(),
                        };
                        body.push_str(&format!(
                            "- Task [{}]: {} ({})\n",
                            ev.task_id,
                            status,
                            format_duration_compact(ev.duration_secs)
                        ));
                    }
                }
                body.push_str(
                    "[Instruction]: The results and last 5 log lines of the completed or failed background task(s) above can be used directly in your next decision. Only read the full log when this summary is insufficient to judge correctness, you need specific output content to continue the task, or you need to diagnose a failure.",
                );
            }
        }

        body.push_str("\n\n</system-event>");
        (body, meta)
    }
}

fn event_kind_rank(kind: SystemEventKind) -> u8 {
    // 优先级：用户手动中止 > 硬超时 > 外部强杀 > 服务重启 > 临界预警 > 失败 > 完成 > 巡检/更新
    match kind {
        SystemEventKind::UserTerminated => 8,
        SystemEventKind::HardTimeout => 7,
        SystemEventKind::ExternalKilled => 6,
        SystemEventKind::DaemonRestarted => 5,
        SystemEventKind::HardTimeoutWarning => 4,
        SystemEventKind::TaskFailed => 3,
        SystemEventKind::TaskCompleted => 2,
        SystemEventKind::ProgressPulse | SystemEventKind::TaskUpdate => 1,
    }
}

fn dominant_event_kind(events: &[InterruptEvent]) -> SystemEventKind {
    events
        .iter()
        .map(|e| e.event_kind)
        .max_by_key(|k| event_kind_rank(*k))
        .unwrap_or(SystemEventKind::TaskCompleted)
}

/// 将秒数格式化为紧凑时长字符串（例如 `48s`、`2m15s`、`1h02m`）。
pub fn format_duration_compact(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        let m = secs / 60;
        let s = secs % 60;
        if s == 0 {
            format!("{m}m")
        } else {
            format!("{m}m{s}s")
        }
    } else {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        if m == 0 {
            format!("{h}h")
        } else {
            format!("{h}h{m:02}m")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn sample_entry(id: &str, kind: TaskKind) -> TrackedTaskEntry {
        TrackedTaskEntry {
            task_id: id.into(),
            kind,
            state: LiveState::Running,
            command: format!("cmd-{id}"),
            pid: 1000,
            log_path: Some(format!("/tmp/{id}.log")),
            hard_limit_secs: 3600,
            started_at_ms: 1_700_000_000_000,
            started_at: Instant::now(),
            warning_sent: false,
            kill: CancellationToken::new(),
            pty: false,
        }
    }

    fn sample_entry_with_pty(id: &str, kind: TaskKind, pty: bool) -> TrackedTaskEntry {
        TrackedTaskEntry {
            pty,
            ..sample_entry(id, kind)
        }
    }

    #[tokio::test]
    async fn handoff_update_wakes_idle_runtime_but_periodic_pulse_does_not() {
        let coord = TaskCoordinator::new();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        coord.bind_wakeup_channel(tx);
        coord.register_task(sample_entry_with_pty(
            "job_hd_idle",
            TaskKind::UserHandoff,
            true,
        ));
        let mk = |event_kind| InterruptEvent {
            task_id: "job_hd_idle".into(),
            kind: TaskKind::UserHandoff,
            pty: true,
            input_owner: None,
            event_kind,
            command: "node installer.js".into(),
            exit_code: None,
            duration_secs: 1,
            log_path: None,
            summary_text: "- Task [job_hd_idle] | PTY | update".into(),
            error_snippet: None,
            progress_summary: Some("Task [job_hd_idle] PTY update".into()),
            is_terminal: false,
        };

        // Periodic/active-turn pulse must stay rejected while the session is idle.
        coord
            .push_interrupts_for_active_turn(vec![mk(SystemEventKind::ProgressPulse)])
            .await;
        assert!(!coord.has_pending_interrupts());
        assert!(rx.try_recv().is_err());

        // Event-driven task update is accepted while idle and wakes the runtime.
        coord
            .push_task_update(vec![mk(SystemEventKind::TaskUpdate)])
            .await;
        assert!(coord.has_pending_interrupts());
        assert!(rx.try_recv().is_ok());
        assert_eq!(coord.drain_pending_interrupts().len(), 1);
    }

    #[test]
    fn pty_takeover_pauses_resumes_remaining_and_activity_resets_backoff() {
        let coord = TaskCoordinator::new();
        coord.set_pty_pulse_interval_secs(30);
        coord.register_task(sample_entry_with_pty(
            "job_pty_takeover",
            TaskKind::DetachedService,
            true,
        ));
        assert!(coord.next_pulse_deadline().is_some());
        coord.set_pty_input_owner("job_pty_takeover", true);
        assert!(
            coord.next_pulse_deadline().is_none(),
            "user takeover pauses periodic PTY pulse"
        );
        assert_eq!(
            coord.pty_pulse_current_interval_for_test("job_pty_takeover"),
            Some(30)
        );
        // Actual input/output activity during takeover resets the interval to base.
        coord.note_pty_activity("job_pty_takeover");
        assert_eq!(
            coord.pty_pulse_current_interval_for_test("job_pty_takeover"),
            Some(30)
        );
        coord.set_pty_input_owner("job_pty_takeover", false);
        assert!(coord.next_pulse_deadline().is_some());
        // Silent pulse result grows backoff to 60s; owner toggle without activity must not reset it.
        coord.record_pty_pulse_result("job_pty_takeover", false);
        assert_eq!(
            coord.pty_pulse_current_interval_for_test("job_pty_takeover"),
            Some(60)
        );
        coord.set_pty_input_owner("job_pty_takeover", true);
        coord.set_pty_input_owner("job_pty_takeover", false);
        assert_eq!(
            coord.pty_pulse_current_interval_for_test("job_pty_takeover"),
            Some(60),
            "empty ownership toggles must not reset backoff"
        );
        coord.note_pty_activity("job_pty_takeover");
        assert_eq!(
            coord.pty_pulse_current_interval_for_test("job_pty_takeover"),
            Some(30),
            "real activity resets backoff to base"
        );
    }

    #[tokio::test]
    async fn pty_interval_does_not_accelerate_promoted_pulse_and_task_updates_merge() {
        let coord = TaskCoordinator::new();
        coord.set_pty_pulse_interval_secs(30);
        coord.register_task(sample_entry("job_reg", TaskKind::PromotedForeground));
        coord.register_task(sample_entry_with_pty(
            "job_pty",
            TaskKind::DetachedService,
            true,
        ));
        assert!(coord.try_enter_held_turn().is_ok());
        let epoch = coord.current_held_epoch().unwrap();

        coord.backdate_pty_pulse_activity_for_test(Duration::from_secs(31));
        let due = coord.due_pulse_tasks_for_sleep(epoch);
        assert_eq!(due.len(), 1, "only PTY should be due after 30s");
        assert_eq!(due[0].task_id, "job_pty");
        let claimed = coord.claim_due_pulse_tasks();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].task_id, "job_pty");
        coord.record_pty_pulse_result("job_pty", false);
        assert_eq!(
            coord.pty_pulse_current_interval_for_test("job_pty"),
            Some(60),
            "silent PTY pulse backs off by one base step"
        );

        coord.backdate_pulse_activity_for_test(Duration::from_secs(121));
        let due = coord.due_pulse_tasks_for_sleep(epoch);
        assert_eq!(
            due.len(),
            1,
            "promoted foreground still uses its 120s ladder"
        );
        assert_eq!(due[0].task_id, "job_reg");
        let _ = coord.clear_held_turn_and_drain();

        let mk_update = |suffix: &str| InterruptEvent {
            task_id: "job_pty".into(),
            kind: TaskKind::DetachedService,
            pty: true,
            input_owner: None,
            event_kind: SystemEventKind::TaskUpdate,
            command: "python app.py".into(),
            exit_code: None,
            duration_secs: 2,
            log_path: None,
            summary_text: format!("- Task [job_pty] | PTY | update {suffix}"),
            error_snippet: None,
            progress_summary: Some(format!("Task [job_pty] update {suffix}")),
            is_terminal: false,
        };
        coord.push_task_update(vec![mk_update("one")]).await;
        coord.push_task_update(vec![mk_update("two")]).await;
        let drained = coord.drain_pending_interrupts();
        assert_eq!(drained.len(), 1, "same-task TaskUpdates merge in mailbox");
        assert!(drained[0].summary_text.contains("update one"));
        assert!(drained[0].summary_text.contains("update two"));
    }

    #[tokio::test]
    async fn terminal_event_prunes_stale_task_update_and_pulse_for_same_task() {
        let coord = TaskCoordinator::new();
        coord.register_task(sample_entry_with_pty(
            "job_pty",
            TaskKind::DetachedService,
            true,
        ));
        coord.register_task(sample_entry_with_pty(
            "job_other",
            TaskKind::DetachedService,
            true,
        ));
        let mk_non_terminal = |id: &str, kind: SystemEventKind| InterruptEvent {
            task_id: id.into(),
            kind: TaskKind::DetachedService,
            pty: true,
            input_owner: Some("agent".into()),
            event_kind: kind,
            command: "ssh root@host".into(),
            exit_code: None,
            duration_secs: 5,
            log_path: None,
            summary_text: format!("- Task [{id}] | PTY | running"),
            error_snippet: None,
            progress_summary: None,
            is_terminal: false,
        };
        coord.set_turn_active(true);
        coord
            .push_task_update(vec![mk_non_terminal(
                "job_pty",
                SystemEventKind::TaskUpdate,
            )])
            .await;
        coord
            .push_interrupts_for_active_turn(vec![mk_non_terminal(
                "job_pty",
                SystemEventKind::ProgressPulse,
            )])
            .await;
        coord
            .push_interrupts_for_active_turn(vec![mk_non_terminal(
                "job_pty",
                SystemEventKind::HardTimeoutWarning,
            )])
            .await;
        coord
            .push_task_update(vec![mk_non_terminal(
                "job_other",
                SystemEventKind::TaskUpdate,
            )])
            .await;
        assert_eq!(coord.state_mutex.lock().unwrap().events.len(), 4);
        coord
            .push_interrupt_blocking_gate(sample_exit_event("job_pty", TaskKind::DetachedService))
            .await;
        let drained = coord.drain_pending_interrupts();
        assert_eq!(drained.len(), 2);
        assert!(drained
            .iter()
            .any(|ev| ev.task_id == "job_pty" && ev.is_terminal));
        assert!(drained
            .iter()
            .any(|ev| ev.task_id == "job_other" && ev.event_kind == SystemEventKind::TaskUpdate));
        assert!(!drained
            .iter()
            .any(|ev| ev.task_id == "job_pty" && !ev.is_terminal));
    }

    #[test]
    fn pty_service_is_waitable_and_pulse_monitored_but_handoff_is_not_pulse() {
        let coord = TaskCoordinator::new();
        coord.register_task(sample_entry_with_pty(
            "job_pty_service",
            TaskKind::DetachedService,
            true,
        ));
        assert!(coord.has_running_waitable());
        assert!(coord.try_enter_held_turn().is_ok());
        assert!(coord.next_pulse_deadline().is_some());
        coord.backdate_pty_pulse_activity_for_test(Duration::from_secs(300));
        let epoch = coord.current_held_epoch().unwrap();
        let due = coord.due_pulse_tasks_for_sleep(epoch);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].task_id, "job_pty_service");
        assert!(due[0].pty);
        let claimed = coord.claim_due_pulse_tasks();
        assert_eq!(claimed.len(), 1);
        coord.record_pty_pulse_result("job_pty_service", false);
        assert!(coord.claim_due_pulse_tasks().is_empty());
        let _ = coord.clear_held_turn_and_drain();

        let handoff = TaskCoordinator::new();
        handoff.register_task(sample_entry_with_pty(
            "job_pty_handoff",
            TaskKind::UserHandoff,
            true,
        ));
        assert!(handoff.has_running_waitable());
        assert!(handoff.next_pulse_deadline().is_none());
        assert!(handoff.try_enter_held_turn().is_ok());
        assert!(handoff.claim_due_pulse_tasks().is_empty());
    }

    fn sample_exit_event(id: &str, kind: TaskKind) -> InterruptEvent {
        InterruptEvent {
            task_id: id.into(),
            kind,
            pty: false,
            input_owner: None,
            event_kind: SystemEventKind::TaskCompleted,
            command: format!("cmd-{id}"),
            exit_code: Some(0),
            duration_secs: 12,
            log_path: Some(format!("/tmp/{id}.log")),
            summary_text: format!("- Task [{id}] completed cleanly."),
            error_snippet: None,
            progress_summary: None,
            is_terminal: true,
        }
    }

    #[tokio::test]
    async fn promotion_barrier_orders_concurrent_exit_after_held_turn_entry() {
        let coord = Arc::new(TaskCoordinator::new());
        let (tx, mut rx) = mpsc::unbounded_channel();
        coord.bind_wakeup_channel(tx);
        coord.register_task(sample_entry("job_1", TaskKind::PromotedForeground));

        let gate = coord.enter_promotion_gate();
        let coord_bg = Arc::clone(&coord);
        let push_handle = tokio::spawn(async move {
            coord_bg
                .push_interrupt_blocking_gate(sample_exit_event(
                    "job_1",
                    TaskKind::PromotedForeground,
                ))
                .await;
        });

        tokio::task::yield_now().await;
        assert!(
            !coord.has_pending_interrupts(),
            "interrupt must wait while promotion gate is held"
        );

        {
            let mut g = coord.state_mutex.lock().unwrap();
            g.waiting_in_held_turn = true;
        }
        drop(gate);

        push_handle.await.unwrap();
        assert!(
            rx.try_recv().is_ok(),
            "held_turn wakeup bell must ring once barrier releases and exit enters"
        );
        let drained = coord.drain_pending_interrupts();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].task_id, "job_1");
        assert!(!coord.has_running_promoted());
    }

    #[test]
    fn claim_task_exit_allows_only_first_winner() {
        let coord = TaskCoordinator::new();
        coord.register_task(sample_entry("job_dup", TaskKind::PromotedForeground));
        assert!(coord.claim_task_exit("job_dup"));
        assert!(!coord.claim_task_exit("job_dup"));
        assert!(!coord.has_running_promoted());
    }

    #[test]
    fn cancel_tasks_turn_foreground_exempts_promoted_and_detached_while_all_cancels_both() {
        let coord = TaskCoordinator::new();
        let fg = sample_entry("job_fg", TaskKind::PromotedForeground);
        let bg = sample_entry("job_bg", TaskKind::DetachedService);
        let fg_tok = fg.kill.clone();
        let bg_tok = bg.kill.clone();
        coord.register_task(fg);
        coord.register_task(bg);

        let cancelled_fg = coord.cancel_tasks(CancelScope::TurnForegroundOnly);
        assert!(cancelled_fg.is_empty());
        assert!(!fg_tok.is_cancelled());
        assert!(!bg_tok.is_cancelled());

        let cancelled_all = coord.cancel_tasks(CancelScope::AllSessionTasks);
        assert_eq!(cancelled_all.len(), 2);
        assert!(fg_tok.is_cancelled());
        assert!(bg_tok.is_cancelled());
    }

    #[tokio::test]
    async fn stale_held_epoch_drops_progress_pulse_when_not_sleeping() {
        let coord = TaskCoordinator::new();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        coord.bind_wakeup_channel(tx);
        coord.register_task(sample_entry("job_epoch", TaskKind::PromotedForeground));

        coord.try_enter_held_turn().unwrap();
        let old_epoch = coord.current_held_epoch().expect("must have held epoch");

        // 退出休眠（例如用户手动停止或新发言抢占），旧代际脉冲必须被丢弃
        let _ = coord.clear_held_turn_and_discard_pulses();
        coord
            .push_interrupt_batch_for_held_epoch(
                vec![InterruptEvent {
                    task_id: "job_epoch".into(),
                    kind: TaskKind::PromotedForeground,
                    pty: false,
                    input_owner: None,
                    event_kind: SystemEventKind::ProgressPulse,
                    command: "cargo test".into(),
                    exit_code: None,
                    duration_secs: 120,
                    log_path: None,
                    summary_text: "still running".into(),
                    error_snippet: None,
                    progress_summary: Some("pulse".into()),
                    is_terminal: false,
                }],
                Some(old_epoch),
            )
            .await;

        assert!(!coord.has_pending_interrupts());
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn gradient_pulse_escalates_120_to_240_cap_and_resets_when_empty() {
        let coord = TaskCoordinator::new();
        assert!(coord.next_pulse_deadline().is_none());

        coord.register_task(sample_entry("job_p", TaskKind::PromotedForeground));
        let first_step = {
            let g = coord.state_mutex.lock().unwrap();
            g.pulse_step_secs
        };
        assert_eq!(first_step, 120);
        assert!(coord.next_pulse_deadline().is_some());

        coord.advance_pulse_after_emit();
        assert_eq!(
            coord.state_mutex.lock().unwrap().pulse_step_secs,
            MAX_PULSE_STEP_SECS
        );

        coord
            .push_interrupt_blocking_gate(sample_exit_event("job_p", TaskKind::PromotedForeground))
            .await;
        assert_eq!(
            coord.state_mutex.lock().unwrap().pulse_step_secs,
            INITIAL_PULSE_STEP_SECS
        );
        assert!(coord.next_pulse_deadline().is_none());
    }

    #[tokio::test]
    async fn custom_wakeup_ladder_normalizes_and_drives_pulse_steps() {
        let coord = TaskCoordinator::new();
        coord.set_pulse_ladder_secs([15, 60, 200]);
        coord.register_task(sample_entry("job_cfg", TaskKind::PromotedForeground));
        let first_step = {
            let g = coord.state_mutex.lock().unwrap();
            (g.pulse_step_secs, g.pulse_ladder_secs)
        };
        assert_eq!(first_step, (60, [15, 60, 200]));
        coord.advance_pulse_after_emit();
        assert_eq!(
            coord.state_mutex.lock().unwrap().pulse_step_secs,
            200,
            "second step must use configured ladder[2]"
        );
        coord.set_pulse_ladder_secs([300, 10, 20]);
        let g = coord.state_mutex.lock().unwrap();
        assert_eq!(g.pulse_ladder_secs, [270, 270, 270]);
        assert_eq!(g.pulse_step_secs, 270);
    }

    #[tokio::test]
    async fn push_interrupt_batch_wakes_once_and_filters_stale_pulses() {
        let coord = TaskCoordinator::new();
        let (tx, mut rx) = mpsc::unbounded_channel();
        coord.bind_wakeup_channel(tx);
        coord.register_task(sample_entry("job_a", TaskKind::PromotedForeground));
        coord.register_task(sample_entry("job_b", TaskKind::PromotedForeground));
        assert!(coord.claim_task_exit("job_b"));
        assert!(coord.has_draining_exit_tasks());
        coord.try_enter_held_turn().unwrap();

        let pulse = |id: &str| InterruptEvent {
            task_id: id.into(),
            kind: TaskKind::PromotedForeground,
            pty: false,
            input_owner: None,
            event_kind: SystemEventKind::ProgressPulse,
            command: format!("cmd-{id}"),
            exit_code: None,
            duration_secs: 120,
            log_path: Some(format!("/tmp/{id}.log")),
            summary_text: format!("- Task [{id}] running 2m"),
            error_snippet: None,
            progress_summary: Some("2m".into()),
            is_terminal: false,
        };

        coord
            .push_interrupt_batch_blocking_gate(vec![pulse("job_a"), pulse("job_b")])
            .await;

        assert!(rx.try_recv().is_ok());
        assert!(
            rx.try_recv().is_err(),
            "batch push must ring held_turn bell only once"
        );
        let drained = coord.clear_held_turn_and_drain();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].task_id, "job_a");
    }

    #[test]
    fn format_interrupt_messages_groups_homogeneous_and_splits_heterogeneous_kinds() {
        let mk = |id: &str, event_kind: SystemEventKind, exit_code: Option<i32>| InterruptEvent {
            task_id: id.into(),
            kind: TaskKind::PromotedForeground,
            pty: false,
            input_owner: None,
            event_kind,
            command: format!("cmd-{id}"),
            exit_code,
            duration_secs: 30,
            log_path: Some(format!("/tmp/{id}.log")),
            summary_text: format!("- Task [{id}]"),
            error_snippet: None,
            progress_summary: None,
            is_terminal: !matches!(
                event_kind,
                SystemEventKind::ProgressPulse | SystemEventKind::HardTimeoutWarning
            ),
        };

        let grouped = TaskCoordinator::format_interrupt_messages(&[
            mk("job_1", SystemEventKind::ProgressPulse, None),
            mk("job_2", SystemEventKind::ProgressPulse, None),
        ]);
        assert_eq!(grouped.len(), 1);
        assert_eq!(grouped[0].1.kind, SystemEventKind::ProgressPulse);
        assert_eq!(grouped[0].1.tasks.len(), 2);

        let mixed = TaskCoordinator::format_interrupt_messages(&[
            mk("job_ok", SystemEventKind::TaskCompleted, Some(0)),
            mk("job_err", SystemEventKind::TaskFailed, Some(1)),
            mk("job_live", SystemEventKind::ProgressPulse, None),
        ]);
        assert_eq!(mixed.len(), 3);
        assert_eq!(mixed[0].1.kind, SystemEventKind::TaskFailed);
        assert_eq!(mixed[1].1.kind, SystemEventKind::TaskCompleted);
        assert_eq!(mixed[2].1.kind, SystemEventKind::ProgressPulse);
    }

    #[tokio::test]
    async fn due_pulse_claim_and_stale_sleep_commit_behave_atomically() {
        let coord = TaskCoordinator::new();
        let (tx, _rx) = mpsc::unbounded_channel();
        coord.bind_wakeup_channel(tx);
        coord.register_task(sample_entry("job_due", TaskKind::PromotedForeground));

        // 新注册任务尚余约 120s，不能提前认领，且新增第二个任务不能把已消耗时间重置。
        coord.backdate_pulse_activity_for_test(Duration::from_secs(60));
        coord.register_task(sample_entry("job_due_2", TaskKind::PromotedForeground));
        let (remaining_mid, step_mid) = coord.next_pulse_countdown().unwrap();
        assert_eq!(step_mid, INITIAL_PULSE_STEP_SECS);
        assert!(
            remaining_mid <= Duration::from_secs(61),
            "second task registration must not reset the existing hourglass: {remaining_mid:?}"
        );
        assert!(coord.claim_due_pulse_tasks().is_empty());

        // 若休眠巡检在采样期间 held_epoch 已过期，提交必须丢弃并保持 120s 步长不虚高。
        coord.try_enter_held_turn().unwrap();
        let old_epoch = coord.current_held_epoch().unwrap();
        coord.backdate_pulse_activity_for_test(Duration::from_secs(125));
        assert_eq!(coord.due_pulse_tasks_for_sleep(old_epoch).len(), 2);
        let _ = coord.clear_held_turn_and_drain();
        coord
            .push_sleep_pulse_batch_for_held_epoch(
                vec![InterruptEvent {
                    task_id: "job_due".into(),
                    kind: TaskKind::PromotedForeground,
                    pty: false,
                    input_owner: None,
                    event_kind: SystemEventKind::ProgressPulse,
                    command: "sleep 300".into(),
                    exit_code: None,
                    duration_secs: 125,
                    log_path: None,
                    summary_text: "pulse".into(),
                    error_snippet: None,
                    progress_summary: Some("pulse".into()),
                    is_terminal: false,
                }],
                old_epoch,
            )
            .await;
        assert_eq!(
            coord.state_mutex.lock().unwrap().pulse_step_secs,
            INITIAL_PULSE_STEP_SECS,
            "dropped stale sleep pulse must not advance pulse cadence"
        );

        // 显式认领到期脉冲应返回所有运行中的提升任务，并把梯度时钟推进到 240s。
        let claimed = coord.claim_due_pulse_tasks();
        assert_eq!(claimed.len(), 2);
        assert_eq!(
            coord.state_mutex.lock().unwrap().pulse_step_secs,
            MAX_PULSE_STEP_SECS
        );
        assert!(coord.claim_due_pulse_tasks().is_empty());
    }
}
