//! Per-session runtime registry (OpenCode-style session model).
//!
//! One live [`SessionRuntimeEntry`] per [`SessionKey`]. Driver/UI layers hold a
//! **ViewBinding** (`selected: Option<SessionKey>`) and route submit/cancel by
//! key — they never reconfigure another session's handle to "switch views".
//! See `docs/plans/2026-08-27-multi-session-runtime-and-agent-efficiency-design.md`.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{OnceLock, RwLock};
use tokio::sync::broadcast;

use crate::runtime::{CodingRuntimeHandle, DriverCommand, RuntimeUnavailable, UserInput};
use jeikcode_kernel::event::RequestId;
use jeikcode_kernel::message::SessionSnapshot;

/// Stable session identifier (UUID string).
pub type SessionKey = String;

/// Soft cap on concurrent live runners in one process (LRU-evicts idle sessions when reached).
pub const MAX_LIVE_SESSIONS: usize = 128;

const REGISTRY_SHARDS: usize = 64;

/// Neutral runtime activity — Driver layers project UI labels from this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeActivity {
    Starting,
    Ready,
    Running,
    /// Held-turn wait suspension (`wait` / `wait(pty_to_user=true)`).
    Sleeping,
    /// Automatic or manual context compaction in progress.
    Compacting,
    WaitingApproval,
    WaitingUserInput,
    Reconfiguring,
    Stopping,
    Stopped,
    Failed,
}

impl RuntimeActivity {
    pub fn is_busy(self) -> bool {
        matches!(
            self,
            Self::Running
                | Self::Sleeping
                | Self::Compacting
                | Self::WaitingApproval
                | Self::WaitingUserInput
                | Self::Starting
                | Self::Reconfiguring
        )
    }

    pub fn is_idle_releasable(self) -> bool {
        matches!(self, Self::Stopped | Self::Failed | Self::Ready)
    }

    /// A bound runner is mid-turn. `Starting` is only "row exists" (view
    /// subscribe / deferred spawn) and must not spin WebUI `/chat/active`.
    pub fn is_live_turn(self) -> bool {
        matches!(
            self,
            Self::Running
                | Self::Sleeping
                | Self::Compacting
                | Self::WaitingApproval
                | Self::WaitingUserInput
        )
    }
}

/// Result of [`SessionRuntimeRegistry::subscribe_since`].
pub struct SubscribeSinceOutcome {
    pub replay: Vec<SequencedSessionEvent>,
    pub rx: broadcast::Receiver<SequencedSessionEvent>,
    pub resync_required: bool,
    pub oldest_seq: u64,
    pub latest_seq: u64,
}

/// Outcome of [`SessionRuntimeRegistry::open_or_attach`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenOutcome {
    /// Registry already held a live entry for this session; caller should attach.
    Attached,
    /// A new entry was registered for this session.
    Registered,
}

/// Sequenced observation for one session (driver projects to UI).
/// OpenCode fan-out: every client view subscribes here for realtime TextDelta etc.
#[derive(Debug, Clone)]
pub struct SequencedSessionEvent {
    pub session_id: SessionKey,
    /// Concrete runtime owner that emitted this observation. Unlike the runtime
    /// generation, this changes when a session is rebound to a replacement
    /// runtime, even if that replacement restarts its generation counter.
    pub runtime_instance_id: Option<String>,
    pub generation: u64,
    pub sequence: u64,
    pub activity: RuntimeActivity,
    /// Full runtime observation when this is a stream event; `None` for pure
    /// activity / lifecycle markers (e.g. bind_handle → Ready).
    pub runtime: Option<crate::runtime::CodingRuntimeEvent>,
    /// View-layer coordination (user echo, steered ack, request resolved, slash output).
    pub view: Option<SessionViewEvent>,
}

/// Driver/UI fan-out events that are not `CodingRuntimeEvent`s but must reach
/// every subscribed view of a session (parity with LiveHub `LiveViewEvent`).
#[derive(Debug, Clone)]
pub enum SessionViewEvent {
    InputAccepted {
        input: UserInput,
        client_input_id: Option<String>,
    },
    Steered {
        count: usize,
        inputs: Vec<jeikcode_kernel::event::SteeredInput>,
        client_input_ids: Vec<Option<String>>,
        anchor_message_id: Option<String>,
        /// True when this steer woke a held-turn sleep (no kernel `AgentEvent::Steered`).
        woke_held_turn: bool,
    },
    /// A steer intent accepted by another view (e.g. a WebUI steer card)
    /// waiting to fold into the running turn.
    SteerPending {
        text: String,
        display_text: Option<String>,
        images: Vec<jeikcode_kernel::message::ImageContent>,
        client_input_id: Option<String>,
    },
    /// A previously admitted steer was withdrawn/requeued before folding.
    SteerCancelled {
        text: Option<String>,
        display_text: Option<String>,
        client_input_id: Option<String>,
    },
    CommandOutput(String),
    RequestResolved {
        request_id: RequestId,
        kind: String,
    },
}

/// Ring buffer for multi-view replay (TextDelta-heavy turns need headroom).
const JOURNAL_CAP: usize = 2048;
const BROADCAST_CAP: usize = 512;

/// In-memory record for one session's live runner.
#[derive(Debug, Clone)]
pub struct SessionRuntimeEntry {
    pub session_id: SessionKey,
    pub working_dir: PathBuf,
    pub activity: RuntimeActivity,
    pub generation: u64,
    /// Concrete runtime owner currently bound to this session.
    pub runtime_instance_id: Option<String>,
    /// Last known conversation snapshot (optional; filled by drivers).
    pub snapshot: Option<SessionSnapshot>,
    /// Transport id used by TUI event fan-in (optional).
    pub runtime_id: Option<u64>,
    /// Monotonic count of terminal outcomes (`completed` / `stopped` / `failed`).
    /// Observers notify once per increase so a late joiner does not replay history.
    pub terminal_seq: u64,
    /// Latest terminal label. `None` until the first turn ends.
    pub last_terminal: Option<String>,
    /// Server-clock epoch (ms) when interactive wait pause began, or `None` if active/idle.
    pub paused_since_ms: Option<u64>,
    /// Accumulated interactive wait pause duration (ms) in the active turn.
    pub accumulated_paused_ms: u64,
    /// Wall-clock epoch (ms) when the active turn started. Shared by TUI and
    /// WebUI so both stopwatches and `/chat/runtime` use the same anchor.
    pub turn_started_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingRuntimeRequest {
    runtime_instance_id: Option<String>,
    generation: u64,
    request_id: RequestId,
    kind: String,
}

struct LiveInner {
    meta: SessionRuntimeEntry,
    handle: Option<CodingRuntimeHandle>,
    journal: VecDeque<SequencedSessionEvent>,
    next_sequence: u64,
    event_tx: broadcast::Sender<SequencedSessionEvent>,
    pending_request: Option<PendingRuntimeRequest>,
    /// Bounded recent `InputAccepted` ids to make view publication strictly idempotent.
    recent_input_ids: VecDeque<String>,
    recent_input_set: HashSet<String>,
    /// Active pending steer ids not yet folded (`Steered`) or cancelled (`SteerCancelled`).
    pending_steer_ids: HashSet<String>,
    /// Monotonic LRU access stamp updated on attach/event/command for idle eviction.
    last_touched_seq: u64,
}

impl std::fmt::Debug for LiveInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveInner")
            .field("meta", &self.meta)
            .field("has_handle", &self.handle.is_some())
            .field("journal_len", &self.journal.len())
            .field("next_sequence", &self.next_sequence)
            .field("pending_request", &self.pending_request)
            .finish()
    }
}

impl LiveInner {
    fn new(session_id: SessionKey, working_dir: PathBuf, touch_seq: u64) -> Self {
        let (event_tx, _) = broadcast::channel(BROADCAST_CAP);
        Self {
            meta: SessionRuntimeEntry {
                session_id,
                working_dir,
                activity: RuntimeActivity::Starting,
                generation: 1,
                runtime_instance_id: None,
                snapshot: None,
                runtime_id: None,
                terminal_seq: 0,
                last_terminal: None,
                paused_since_ms: None,
                accumulated_paused_ms: 0,
                turn_started_at_ms: None,
            },
            handle: None,
            journal: VecDeque::new(),
            next_sequence: 0,
            event_tx,
            pending_request: None,
            recent_input_ids: VecDeque::new(),
            recent_input_set: HashSet::new(),
            pending_steer_ids: HashSet::new(),
            last_touched_seq: touch_seq,
        }
    }

    /// Returns `true` when `view` is a duplicate of an already-recorded view event
    /// identified by `client_input_id`.
    fn deduplicate_view(&mut self, view: &SessionViewEvent) -> bool {
        const RECENT_INPUT_CAP: usize = 256;
        match view {
            SessionViewEvent::InputAccepted {
                client_input_id: Some(id),
                ..
            } if !id.is_empty() => {
                if self.recent_input_set.contains(id) {
                    return true;
                }
                if self.recent_input_ids.len() >= RECENT_INPUT_CAP {
                    if let Some(evicted) = self.recent_input_ids.pop_front() {
                        self.recent_input_set.remove(&evicted);
                    }
                }
                self.recent_input_ids.push_back(id.clone());
                self.recent_input_set.insert(id.clone());
                false
            }
            SessionViewEvent::SteerPending {
                client_input_id: Some(id),
                ..
            } if !id.is_empty() => !self.pending_steer_ids.insert(id.clone()),
            SessionViewEvent::Steered {
                client_input_ids, ..
            } => {
                for id in client_input_ids.iter().flatten() {
                    if !id.is_empty() {
                        self.pending_steer_ids.remove(id);
                    }
                }
                false
            }
            SessionViewEvent::SteerCancelled {
                client_input_id: Some(id),
                ..
            } if !id.is_empty() => {
                self.pending_steer_ids.remove(id);
                false
            }
            _ => false,
        }
    }

    fn push_activity(&mut self, activity: RuntimeActivity) -> SequencedSessionEvent {
        self.push(
            activity,
            self.meta.runtime_instance_id.clone(),
            self.meta.generation,
            None,
            None,
        )
    }

    fn push_runtime(
        &mut self,
        generation: u64,
        event: crate::runtime::CodingRuntimeEvent,
    ) -> SequencedSessionEvent {
        if generation > 0 {
            self.meta.generation = generation;
        }
        let activity = activity_from_runtime_event(&event, self.meta.activity);
        self.push(activity, None, self.meta.generation, Some(event), None)
    }

    fn push_runtime_for_instance(
        &mut self,
        runtime_instance_id: &str,
        generation: u64,
        event: crate::runtime::CodingRuntimeEvent,
    ) -> SequencedSessionEvent {
        self.meta.generation = generation;
        let activity = activity_from_runtime_event(&event, self.meta.activity);
        self.push(
            activity,
            Some(runtime_instance_id.to_string()),
            generation,
            Some(event),
            None,
        )
    }

    fn push_view(&mut self, view: SessionViewEvent) -> SequencedSessionEvent {
        let activity = match &view {
            SessionViewEvent::InputAccepted { .. }
            | SessionViewEvent::Steered { .. }
            | SessionViewEvent::SteerPending { .. } => RuntimeActivity::Running,
            SessionViewEvent::RequestResolved { .. } => RuntimeActivity::Running,
            SessionViewEvent::SteerCancelled { .. } | SessionViewEvent::CommandOutput(_) => {
                self.meta.activity
            }
        };
        self.push(
            activity,
            self.meta.runtime_instance_id.clone(),
            self.meta.generation,
            None,
            Some(view),
        )
    }

    fn push_view_for_instance(
        &mut self,
        runtime_instance_id: &str,
        generation: u64,
        view: SessionViewEvent,
    ) -> SequencedSessionEvent {
        let activity = match &view {
            SessionViewEvent::InputAccepted { .. }
            | SessionViewEvent::Steered { .. }
            | SessionViewEvent::SteerPending { .. } => RuntimeActivity::Running,
            SessionViewEvent::RequestResolved { .. } => RuntimeActivity::Running,
            SessionViewEvent::SteerCancelled { .. } | SessionViewEvent::CommandOutput(_) => {
                self.meta.activity
            }
        };
        self.push(
            activity,
            Some(runtime_instance_id.to_string()),
            generation,
            None,
            Some(view),
        )
    }

    fn update_pause_clock(&mut self, next_activity: RuntimeActivity, now_ms: u64) {
        let was_live = self.meta.activity.is_live_turn();
        if next_activity.is_live_turn() && !was_live {
            self.meta.turn_started_at_ms = Some(now_ms);
        }
        let is_waiting = matches!(
            next_activity,
            RuntimeActivity::WaitingApproval | RuntimeActivity::WaitingUserInput
        );
        let is_terminal_or_idle = matches!(
            next_activity,
            RuntimeActivity::Ready | RuntimeActivity::Stopped | RuntimeActivity::Failed
        );
        if is_terminal_or_idle {
            self.meta.paused_since_ms = None;
            self.meta.accumulated_paused_ms = 0;
        } else if is_waiting {
            if self.meta.paused_since_ms.is_none() {
                self.meta.paused_since_ms = Some(now_ms);
            }
        } else if let Some(since) = self.meta.paused_since_ms.take() {
            self.meta.accumulated_paused_ms = self
                .meta
                .accumulated_paused_ms
                .saturating_add(now_ms.saturating_sub(since));
        }
    }

    fn push(
        &mut self,
        activity: RuntimeActivity,
        runtime_instance_id: Option<String>,
        generation: u64,
        runtime: Option<crate::runtime::CodingRuntimeEvent>,
        view: Option<SessionViewEvent>,
    ) -> SequencedSessionEvent {
        if let Some(event) = runtime.as_ref() {
            if let Some(label) = terminal_label(event) {
                self.meta.terminal_seq = self.meta.terminal_seq.wrapping_add(1);
                self.meta.last_terminal = Some(label.to_string());
            }
        }
        self.meta.activity = activity;
        let now_ms_u64 = u64::try_from(jeikcode_capabilities::session::now_ms()).unwrap_or(0);
        self.update_pause_clock(activity, now_ms_u64);
        let seq = self.next_sequence;
        self.next_sequence = self.next_sequence.wrapping_add(1);
        let event = SequencedSessionEvent {
            session_id: self.meta.session_id.clone(),
            runtime_instance_id,
            generation,
            sequence: seq,
            activity,
            runtime,
            view,
        };
        if self.journal.len() >= JOURNAL_CAP {
            self.journal.pop_front();
        }
        self.journal.push_back(event.clone());
        let _ = self.event_tx.send(event.clone());
        event
    }
}

/// Map a runtime stop into the WebUI/daemon notification label.
pub fn stop_reason_terminal_label(reason: jeikcode_kernel::event::StopReason) -> &'static str {
    use jeikcode_kernel::event::StopReason;
    match reason {
        // Kernel `Stopped` is the normal "model finished" terminal.
        StopReason::Stopped => "completed",
        StopReason::Cancelled => "stopped",
        StopReason::ProviderError
        | StopReason::Timeout
        | StopReason::PromptRejected
        | StopReason::PolicyDenied => "failed",
        StopReason::MaxRounds
        | StopReason::MaxContinuations
        | StopReason::RepeatLoop
        | StopReason::ToolLoopDetected
        | StopReason::RateLimited => "stopped",
        _ => "stopped",
    }
}

fn terminal_label(event: &crate::runtime::CodingRuntimeEvent) -> Option<&'static str> {
    use crate::runtime::{CodingRuntimeEvent, TurnCompletion};
    match event {
        CodingRuntimeEvent::TurnFinished(TurnCompletion::Completed { reason, .. })
        | CodingRuntimeEvent::TurnFinished(TurnCompletion::SnapshotUnavailable {
            reason, ..
        }) => Some(stop_reason_terminal_label(*reason)),
        CodingRuntimeEvent::RuntimeStopped(_) => Some("stopped"),
        CodingRuntimeEvent::ProviderUnavailable { .. } => Some("failed"),
        _ => None,
    }
}

fn activity_from_runtime_event(
    event: &crate::runtime::CodingRuntimeEvent,
    previous: RuntimeActivity,
) -> RuntimeActivity {
    use crate::runtime::{CodingRuntimeEvent, TurnCompletion};
    use jeikcode_kernel::event::AgentEvent;
    match event {
        CodingRuntimeEvent::Agent(AgentEvent::TurnStarted)
        | CodingRuntimeEvent::Agent(AgentEvent::TextDelta(_))
        | CodingRuntimeEvent::Agent(AgentEvent::ToolCallStreaming { .. })
        | CodingRuntimeEvent::Agent(AgentEvent::ToolBatchStarted { .. })
        | CodingRuntimeEvent::Agent(AgentEvent::ToolStarted { .. })
        | CodingRuntimeEvent::Agent(AgentEvent::ToolResult { .. })
        | CodingRuntimeEvent::Agent(AgentEvent::Reasoning(_)) => RuntimeActivity::Running,
        CodingRuntimeEvent::TurnSleepChanged { sleeping: true } => RuntimeActivity::Sleeping,
        CodingRuntimeEvent::TurnSleepChanged { sleeping: false } => {
            if previous == RuntimeActivity::Sleeping {
                RuntimeActivity::Running
            } else {
                previous
            }
        }
        CodingRuntimeEvent::CompactionStarted { .. } => RuntimeActivity::Compacting,
        CodingRuntimeEvent::CompactionFinished { .. } => {
            if previous == RuntimeActivity::Compacting {
                RuntimeActivity::Running
            } else {
                previous
            }
        }
        CodingRuntimeEvent::Request(request) => {
            if request.kind
                == jeikcode_capabilities::tools::request_user_input::REQUEST_USER_INPUT_KIND
            {
                RuntimeActivity::WaitingUserInput
            } else {
                RuntimeActivity::WaitingApproval
            }
        }
        CodingRuntimeEvent::TurnFinished(TurnCompletion::Completed { .. })
        | CodingRuntimeEvent::TurnFinished(TurnCompletion::SnapshotUnavailable { .. }) => {
            RuntimeActivity::Ready
        }
        CodingRuntimeEvent::RuntimeStopped(_) => RuntimeActivity::Stopped,
        CodingRuntimeEvent::Reconfiguring { .. } => RuntimeActivity::Reconfiguring,
        CodingRuntimeEvent::Reconfigured { .. } => RuntimeActivity::Ready,
        CodingRuntimeEvent::ProviderUnavailable { .. } => RuntimeActivity::Failed,
        _ => previous,
    }
}

fn session_shard_idx(key: &str) -> usize {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    (hasher.finish() as usize) % REGISTRY_SHARDS
}

/// L2 registry: one live runner per session within a process, sharded across 64
/// independent buckets with LRU idle eviction beyond [`MAX_LIVE_SESSIONS`].
#[derive(Debug)]
pub struct SessionRuntimeRegistry {
    entry_shards: Box<[RwLock<HashMap<SessionKey, LiveInner>>]>,
    fingerprint_shards: Box<[RwLock<HashMap<SessionKey, String>>]>,
    live_entry_count: AtomicUsize,
    touch_clock: AtomicU64,
}

impl Default for SessionRuntimeRegistry {
    fn default() -> Self {
        Self {
            entry_shards: (0..REGISTRY_SHARDS)
                .map(|_| RwLock::new(HashMap::new()))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            fingerprint_shards: (0..REGISTRY_SHARDS)
                .map(|_| RwLock::new(HashMap::new()))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            live_entry_count: AtomicUsize::new(0),
            touch_clock: AtomicU64::new(1),
        }
    }
}

/// Process-wide registry. Drivers attach views here instead of competing for
/// exclusive "foreground" ownership of a single CodingRuntime.
static GLOBAL_REGISTRY: OnceLock<SessionRuntimeRegistry> = OnceLock::new();

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionRuntimeRegistryStats {
    pub live_entries: usize,
    pub with_handle_count: usize,
    pub snapshot_count: usize,
    pub snapshot_messages_total: usize,
    pub snapshot_approx_bytes: u64,
    pub journal_events_total: usize,
}

impl SessionRuntimeRegistry {
    pub fn global() -> &'static SessionRuntimeRegistry {
        GLOBAL_REGISTRY.get_or_init(SessionRuntimeRegistry::new)
    }

    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    fn entry_shard(&self, key: &str) -> &RwLock<HashMap<SessionKey, LiveInner>> {
        &self.entry_shards[session_shard_idx(key)]
    }

    #[inline]
    fn fp_shard(&self, key: &str) -> &RwLock<HashMap<SessionKey, String>> {
        &self.fingerprint_shards[session_shard_idx(key)]
    }

    #[inline]
    fn next_touch(&self) -> u64 {
        self.touch_clock.fetch_add(1, Ordering::Relaxed)
    }

    pub fn lookup(&self, key: &SessionKey) -> Option<SessionRuntimeEntry> {
        self.entry_shard(key)
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .map(|inner| inner.meta.clone())
    }

    pub fn activity(&self, key: &SessionKey) -> Option<RuntimeActivity> {
        self.lookup(key).map(|e| e.activity)
    }

    /// List sessions with live runners under `working_dir` (exact path match).
    pub fn list_activity(&self, working_dir: &Path) -> Vec<(SessionKey, RuntimeActivity)> {
        let mut out = Vec::new();
        for shard in self.entry_shards.iter() {
            let guard = shard.read().unwrap_or_else(|e| e.into_inner());
            for inner in guard.values() {
                if inner.meta.working_dir == working_dir {
                    out.push((inner.meta.session_id.clone(), inner.meta.activity));
                }
            }
        }
        out
    }

    /// All live runners (any working directory).
    pub fn list_all(&self) -> Vec<SessionRuntimeEntry> {
        let mut out = Vec::with_capacity(self.live_count());
        for shard in self.entry_shards.iter() {
            let guard = shard.read().unwrap_or_else(|e| e.into_inner());
            for inner in guard.values() {
                out.push(inner.meta.clone());
            }
        }
        out
    }

    /// Session ids whose **bound** runner is actually in a turn.
    pub fn live_turn_session_ids(&self) -> Vec<SessionKey> {
        let mut out = Vec::new();
        for shard in self.entry_shards.iter() {
            let guard = shard.read().unwrap_or_else(|e| e.into_inner());
            for inner in guard.values() {
                let active = if let Some(handle) = inner.handle.as_ref() {
                    !handle.is_stopped()
                        && matches!(
                            handle.status().phase,
                            crate::runtime::RuntimePhase::InTurn
                                | crate::runtime::RuntimePhase::WaitingApproval
                        )
                        && inner.meta.activity.is_live_turn()
                } else {
                    false
                };
                if active {
                    out.push(inner.meta.session_id.clone());
                }
            }
        }
        out
    }

    pub fn live_count(&self) -> usize {
        self.live_entry_count.load(Ordering::Relaxed)
    }

    /// 非阻塞统计当前注册表内驻留的会话 runtime、`snapshot` 近似字节数与事件环长度。
    pub fn memory_stats(&self) -> SessionRuntimeRegistryStats {
        let mut stats = SessionRuntimeRegistryStats::default();
        for shard in self.entry_shards.iter() {
            let Ok(guard) = shard.try_read() else {
                continue;
            };
            for entry in guard.values() {
                stats.live_entries += 1;
                if entry.handle.is_some() {
                    stats.with_handle_count += 1;
                }
                stats.journal_events_total += entry.journal.len();
                if let Some(snapshot) = entry.meta.snapshot.as_ref() {
                    stats.snapshot_count += 1;
                    stats.snapshot_messages_total += snapshot.messages.len();
                    for msg in &snapshot.messages {
                        stats.snapshot_approx_bytes = stats
                            .snapshot_approx_bytes
                            .saturating_add(msg.text.len() as u64);
                        for call in &msg.tool_calls {
                            stats.snapshot_approx_bytes = stats
                                .snapshot_approx_bytes
                                .saturating_add(call.name.len() as u64)
                                .saturating_add(call.arguments.len() as u64);
                        }
                    }
                }
            }
        }
        stats
    }

    fn entry_is_evictable(inner: &LiveInner) -> bool {
        let state_evictable = inner.meta.activity.is_idle_releasable()
            || (inner.handle.is_none() && inner.meta.activity == RuntimeActivity::Starting);
        if !state_evictable {
            return false;
        }
        !inner.handle.as_ref().is_some_and(|handle| {
            !handle.is_stopped()
                && matches!(
                    handle.status().phase,
                    crate::runtime::RuntimePhase::InTurn
                        | crate::runtime::RuntimePhase::WaitingApproval
                )
        })
    }

    fn evict_lru_idle_entry(&self) -> bool {
        let mut victim: Option<(usize, SessionKey, u64)> = None;
        for (idx, shard) in self.entry_shards.iter().enumerate() {
            let guard = shard.read().unwrap_or_else(|e| e.into_inner());
            for (k, inner) in guard.iter() {
                if !Self::entry_is_evictable(inner) {
                    continue;
                }
                match &victim {
                    Some((_, _, best_seq)) if inner.last_touched_seq >= *best_seq => {}
                    _ => {
                        victim = Some((idx, k.clone(), inner.last_touched_seq));
                    }
                }
            }
        }
        let Some((shard_idx, key, _)) = victim else {
            return false;
        };
        let removed = {
            let mut guard = self.entry_shards[shard_idx]
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if guard.get(&key).is_some_and(Self::entry_is_evictable) {
                guard.remove(&key)
            } else {
                None
            }
        };
        if let Some(entry) = removed {
            self.live_entry_count.fetch_sub(1, Ordering::Relaxed);
            if let Some(handle) = entry.handle.as_ref() {
                let _ = handle.dispatch(DriverCommand::Shutdown);
            }
            true
        } else {
            false
        }
    }

    /// Register or attach to a session runner. At most one entry per `session_id`.
    /// When the live pool reaches [`MAX_LIVE_SESSIONS`], evicts the least-recently-used
    /// idle session automatically before registering a fresh slot.
    pub fn open_or_attach(
        &self,
        session_id: SessionKey,
        working_dir: PathBuf,
    ) -> Result<(OpenOutcome, SessionRuntimeEntry), RegistryError> {
        let touch = self.next_touch();
        {
            let mut guard = self
                .entry_shard(&session_id)
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = guard.get_mut(&session_id) {
                existing.last_touched_seq = touch;
                return Ok((OpenOutcome::Attached, existing.meta.clone()));
            }
        }

        while self.live_count() >= MAX_LIVE_SESSIONS {
            if !self.evict_lru_idle_entry() {
                return Err(RegistryError::LiveLimit {
                    max: MAX_LIVE_SESSIONS,
                });
            }
        }

        let mut guard = self
            .entry_shard(&session_id)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.get_mut(&session_id) {
            existing.last_touched_seq = touch;
            return Ok((OpenOutcome::Attached, existing.meta.clone()));
        }
        let inner = LiveInner::new(session_id.clone(), working_dir, touch);
        let meta = inner.meta.clone();
        guard.insert(session_id, inner);
        self.live_entry_count.fetch_add(1, Ordering::Relaxed);
        Ok((OpenOutcome::Registered, meta))
    }

    /// Wire the authoritative CodingRuntime handle after deferred start succeeds.
    pub fn bind_handle(
        &self,
        key: &SessionKey,
        handle: CodingRuntimeHandle,
        runtime_id: Option<u64>,
    ) -> bool {
        let touch = self.next_touch();
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let Some(inner) = guard.get_mut(key) else {
            return false;
        };
        inner.last_touched_seq = touch;
        let incoming_instance_id = handle.instance_id().to_string();
        if let Some(existing) = inner.handle.as_ref() {
            if existing.instance_id() != incoming_instance_id && !existing.is_stopped() {
                return false;
            }
            if existing.instance_id() != incoming_instance_id {
                inner.pending_request = None;
                inner.journal.clear();
            }
        }
        inner.meta.runtime_instance_id = Some(incoming_instance_id);
        inner.meta.generation = handle.status().generation;
        inner.handle = Some(handle);
        inner.meta.runtime_id = runtime_id;
        if matches!(
            inner.meta.activity,
            RuntimeActivity::Starting | RuntimeActivity::Stopped
        ) {
            inner.push_activity(RuntimeActivity::Ready);
        }
        true
    }

    pub fn set_provider_fingerprint(&self, key: &SessionKey, fingerprint: Option<String>) {
        let mut guard = self
            .fp_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        match fingerprint {
            Some(fp) => {
                guard.insert(key.clone(), fp);
            }
            None => {
                guard.remove(key);
            }
        }
    }

    pub fn provider_fingerprint(&self, key: &SessionKey) -> Option<String> {
        let guard = self.fp_shard(key).read().unwrap_or_else(|e| e.into_inner());
        guard.get(key).cloned()
    }

    pub fn set_activity(&self, key: &SessionKey, activity: RuntimeActivity) -> bool {
        let touch = self.next_touch();
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let Some(inner) = guard.get_mut(key) else {
            return false;
        };
        inner.last_touched_seq = touch;
        inner.push_activity(activity);
        true
    }

    pub fn note_terminal(&self, key: &SessionKey, terminal: &str) -> bool {
        let touch = self.next_touch();
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let Some(inner) = guard.get_mut(key) else {
            return false;
        };
        inner.last_touched_seq = touch;
        inner.meta.terminal_seq = inner.meta.terminal_seq.wrapping_add(1);
        inner.meta.last_terminal = Some(terminal.to_string());
        inner.meta.paused_since_ms = None;
        inner.meta.accumulated_paused_ms = 0;
        inner.meta.turn_started_at_ms = None;
        inner.push_activity(RuntimeActivity::Ready);
        true
    }

    pub fn set_snapshot(&self, key: &SessionKey, snapshot: SessionSnapshot) -> bool {
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let Some(inner) = guard.get_mut(key) else {
            return false;
        };
        inner.meta.snapshot = Some(snapshot);
        true
    }

    pub fn snapshot(&self, key: &SessionKey) -> Option<SessionSnapshot> {
        self.entry_shard(key)
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .and_then(|e| e.meta.snapshot.clone())
    }

    pub fn pending_request_id(&self, key: &SessionKey) -> Option<RequestId> {
        self.entry_shard(key)
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .and_then(|e| e.pending_request.as_ref().map(|pending| pending.request_id))
    }

    pub fn set_pending_request(&self, key: &SessionKey, id: Option<RequestId>) -> bool {
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let Some(inner) = guard.get_mut(key) else {
            return false;
        };
        inner.pending_request = id.map(|request_id| PendingRuntimeRequest {
            runtime_instance_id: inner.meta.runtime_instance_id.clone(),
            generation: inner.meta.generation,
            request_id,
            kind: "approval".to_string(),
        });
        if inner.pending_request.is_some() {
            inner.push_activity(RuntimeActivity::WaitingApproval);
        }
        true
    }

    /// Submit a turn to the session's bound handle.
    pub fn submit(&self, key: &SessionKey, input: UserInput) -> Result<(), RegistryError> {
        let guard = self
            .entry_shard(key)
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let inner = guard.get(key).ok_or(RegistryError::UnknownSession {
            session_id: key.clone(),
        })?;
        let handle = inner.handle.as_ref().ok_or(RegistryError::HandleNotReady {
            session_id: key.clone(),
        })?;
        handle
            .dispatch(DriverCommand::Submit(input))
            .map_err(|_| RegistryError::Unavailable {
                session_id: key.clone(),
            })?;
        drop(guard);
        self.set_activity(key, RuntimeActivity::Running);
        Ok(())
    }

    pub fn cancel(&self, key: &SessionKey) -> Result<(), RegistryError> {
        let res = self.dispatch(key, DriverCommand::Cancel);
        jeikcode_capabilities::tools::task::cancel_subagents_for_session(key);
        jeikcode_capabilities::tools::bash_runtime::cancel_tasks_for_session(
            key,
            jeikcode_kernel::task_coordinator::CancelScope::TurnForegroundOnly,
        );
        res
    }

    pub fn resolve_request(
        &self,
        key: &SessionKey,
        id: RequestId,
        value: serde_json::Value,
    ) -> Result<(), RegistryError> {
        self.dispatch(key, DriverCommand::Respond { id, value })?;
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(inner) = guard.get_mut(key) {
            if inner
                .pending_request
                .as_ref()
                .is_some_and(|pending| pending.request_id == id)
            {
                inner.pending_request = None;
            }
        }
        Ok(())
    }

    pub fn dispatch(&self, key: &SessionKey, command: DriverCommand) -> Result<(), RegistryError> {
        let guard = self
            .entry_shard(key)
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let inner = guard.get(key).ok_or(RegistryError::UnknownSession {
            session_id: key.clone(),
        })?;
        let handle = inner.handle.as_ref().ok_or(RegistryError::HandleNotReady {
            session_id: key.clone(),
        })?;
        handle
            .dispatch(command)
            .map_err(|_: RuntimeUnavailable| RegistryError::Unavailable {
                session_id: key.clone(),
            })
    }

    /// Append a CodingRuntime observation for multi-view fan-out.
    pub fn push_runtime_event(
        &self,
        key: &SessionKey,
        generation: u64,
        event: crate::runtime::CodingRuntimeEvent,
    ) -> bool {
        let touch = self.next_touch();
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let Some(inner) = guard.get_mut(key) else {
            return false;
        };
        inner.last_touched_seq = touch;
        if let crate::runtime::CodingRuntimeEvent::TurnFinished(
            crate::runtime::TurnCompletion::Completed { snapshot, .. },
        ) = &event
        {
            inner.meta.snapshot = Some((**snapshot).clone());
        }
        if let crate::runtime::CodingRuntimeEvent::Request(request) = &event {
            inner.pending_request = Some(PendingRuntimeRequest {
                runtime_instance_id: None,
                generation: if generation > 0 {
                    generation
                } else {
                    inner.meta.generation
                },
                request_id: request.id,
                kind: request.kind.clone(),
            });
        }
        if let crate::runtime::CodingRuntimeEvent::TurnFinished(_) = &event {
            inner.pending_request = None;
        }
        if matches!(
            &event,
            crate::runtime::CodingRuntimeEvent::TurnFinished(_)
                | crate::runtime::CodingRuntimeEvent::RuntimeStopped(_)
        ) {
            inner.journal.clear();
        }
        inner.push_runtime(generation, event);
        true
    }

    pub fn push_runtime_event_for_runtime(
        &self,
        key: &SessionKey,
        expected_runtime_instance_id: &str,
        generation: u64,
        event: crate::runtime::CodingRuntimeEvent,
    ) -> bool {
        let touch = self.next_touch();
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let Some(inner) = guard.get_mut(key) else {
            return false;
        };
        inner.last_touched_seq = touch;
        if inner.meta.runtime_instance_id.as_deref() != Some(expected_runtime_instance_id) {
            return false;
        }
        let Some(handle) = inner.handle.as_ref() else {
            return false;
        };
        if handle.instance_id() != expected_runtime_instance_id
            || handle.status().generation != generation
        {
            return false;
        }
        if let crate::runtime::CodingRuntimeEvent::TurnFinished(
            crate::runtime::TurnCompletion::Completed { snapshot, .. },
        ) = &event
        {
            inner.meta.snapshot = Some((**snapshot).clone());
        }
        if let crate::runtime::CodingRuntimeEvent::Request(request) = &event {
            inner.pending_request = Some(PendingRuntimeRequest {
                runtime_instance_id: Some(expected_runtime_instance_id.to_string()),
                generation,
                request_id: request.id,
                kind: request.kind.clone(),
            });
        }
        if let crate::runtime::CodingRuntimeEvent::TurnFinished(_) = &event {
            inner.pending_request = None;
        }
        if matches!(
            &event,
            crate::runtime::CodingRuntimeEvent::TurnFinished(_)
                | crate::runtime::CodingRuntimeEvent::RuntimeStopped(_)
        ) {
            inner.journal.clear();
        }
        inner.push_runtime_for_instance(expected_runtime_instance_id, generation, event);
        true
    }

    /// Fan out a view-layer event (InputAccepted / Steered / RequestResolved / CommandOutput).
    pub fn push_view_event(&self, key: &SessionKey, view: SessionViewEvent) -> bool {
        let touch = self.next_touch();
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let Some(inner) = guard.get_mut(key) else {
            return false;
        };
        inner.last_touched_seq = touch;
        if let SessionViewEvent::RequestResolved { request_id, .. } = &view {
            if inner
                .pending_request
                .as_ref()
                .is_some_and(|pending| pending.request_id == *request_id)
            {
                inner.pending_request = None;
            }
        }
        if inner.deduplicate_view(&view) {
            return false;
        }
        inner.push_view(view);
        true
    }

    pub fn push_view_event_for_runtime(
        &self,
        key: &SessionKey,
        expected_runtime_instance_id: &str,
        expected_generation: u64,
        view: SessionViewEvent,
    ) -> bool {
        let touch = self.next_touch();
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let Some(inner) = guard.get_mut(key) else {
            return false;
        };
        inner.last_touched_seq = touch;
        if inner.meta.runtime_instance_id.as_deref() != Some(expected_runtime_instance_id) {
            return false;
        }
        let Some(handle) = inner.handle.as_ref() else {
            return false;
        };
        if handle.instance_id() != expected_runtime_instance_id
            || handle.status().generation != expected_generation
        {
            return false;
        }
        if inner.meta.generation != expected_generation {
            return false;
        }
        if let SessionViewEvent::RequestResolved { request_id, kind } = &view {
            let matches = inner.pending_request.as_ref().is_some_and(|pending| {
                pending.runtime_instance_id.as_deref() == Some(expected_runtime_instance_id)
                    && pending.generation == expected_generation
                    && pending.request_id == *request_id
                    && pending.kind == *kind
            });
            if !matches {
                return false;
            }
            inner.pending_request = None;
        }
        if inner.deduplicate_view(&view) {
            return false;
        }
        inner.push_view_for_instance(expected_runtime_instance_id, expected_generation, view);
        true
    }

    pub fn pending_request_matches(
        &self,
        key: &SessionKey,
        expected_runtime_instance_id: &str,
        expected_generation: u64,
        request_id: RequestId,
        kind: &str,
    ) -> bool {
        let guard = self
            .entry_shard(key)
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let Some(inner) = guard.get(key) else {
            return false;
        };
        if inner.meta.runtime_instance_id.as_deref() != Some(expected_runtime_instance_id)
            || inner.meta.generation != expected_generation
        {
            return false;
        }
        let Some(handle) = inner.handle.as_ref() else {
            return false;
        };
        if handle.instance_id() != expected_runtime_instance_id
            || handle.status().generation != expected_generation
        {
            return false;
        }
        inner.pending_request.as_ref().is_some_and(|pending| {
            pending.runtime_instance_id.as_deref() == Some(expected_runtime_instance_id)
                && pending.generation == expected_generation
                && pending.request_id == request_id
                && pending.kind == kind
        })
    }

    pub fn ensure_and_push_view(
        &self,
        key: SessionKey,
        working_dir: PathBuf,
        view: SessionViewEvent,
    ) -> bool {
        let _ = self.open_or_attach(key.clone(), working_dir);
        self.push_view_event(&key, view)
    }

    pub fn push_runtime_event_by_runtime_id(
        &self,
        runtime_id: u64,
        generation: u64,
        event: crate::runtime::CodingRuntimeEvent,
    ) -> bool {
        let key = self.session_id_for_runtime_id(runtime_id);
        let Some(key) = key else {
            return false;
        };
        if let Some(handle) = self.handle(&key) {
            let runtime_instance_id = handle.instance_id().to_string();
            return self.push_runtime_event_for_runtime(
                &key,
                &runtime_instance_id,
                generation,
                event,
            );
        }
        self.push_runtime_event(&key, generation, event)
    }

    pub fn handle(&self, key: &SessionKey) -> Option<CodingRuntimeHandle> {
        let guard = self
            .entry_shard(key)
            .read()
            .unwrap_or_else(|e| e.into_inner());
        guard.get(key).and_then(|e| e.handle.clone())
    }

    pub fn handle_for_runtime_instance(
        &self,
        key: &SessionKey,
        expected_runtime_instance_id: &str,
    ) -> Option<CodingRuntimeHandle> {
        let guard = self
            .entry_shard(key)
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let inner = guard.get(key)?;
        if inner.meta.runtime_instance_id.as_deref() != Some(expected_runtime_instance_id) {
            return None;
        }
        let handle = inner.handle.clone()?;
        (handle.instance_id() == expected_runtime_instance_id).then_some(handle)
    }

    pub fn session_id_for_runtime_id(&self, runtime_id: u64) -> Option<SessionKey> {
        for shard in self.entry_shards.iter() {
            let guard = shard.read().unwrap_or_else(|e| e.into_inner());
            if let Some(found) = guard
                .values()
                .find(|e| e.meta.runtime_id == Some(runtime_id))
                .map(|e| e.meta.session_id.clone())
            {
                return Some(found);
            }
        }
        None
    }

    /// Clone the bounded in-turn replay journal for `key`.
    ///
    /// Used when a second view attaches to an already-running turn (e.g. TUI
    /// `/webui` invoked mid-stream): the live hub is seeded with these
    /// observations so late-joining WebUI clients can reconstruct the turn.
    pub fn replay_events(&self, key: &SessionKey) -> Vec<SequencedSessionEvent> {
        let guard = self
            .entry_shard(key)
            .read()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .get(key)
            .map(|inner| inner.journal.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn subscribe(
        &self,
        key: &SessionKey,
        after_sequence: Option<u64>,
    ) -> Result<
        (
            Vec<SequencedSessionEvent>,
            broadcast::Receiver<SequencedSessionEvent>,
        ),
        RegistryError,
    > {
        let guard = self
            .entry_shard(key)
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let inner = guard.get(key).ok_or(RegistryError::UnknownSession {
            session_id: key.clone(),
        })?;
        let replay: Vec<_> = inner
            .journal
            .iter()
            .filter(|e| after_sequence.is_none_or(|after| e.sequence > after))
            .cloned()
            .collect();
        let rx = inner.event_tx.subscribe();
        Ok((replay, rx))
    }

    pub fn subscribe_or_empty(
        &self,
        key: &SessionKey,
        working_dir: PathBuf,
        after_sequence: Option<u64>,
    ) -> Result<
        (
            Vec<SequencedSessionEvent>,
            broadcast::Receiver<SequencedSessionEvent>,
        ),
        RegistryError,
    > {
        match self.subscribe(key, after_sequence) {
            Ok(pair) => Ok(pair),
            Err(RegistryError::UnknownSession { .. }) => {
                self.open_or_attach(key.clone(), working_dir)?;
                self.subscribe(key, after_sequence)
            }
            Err(other) => Err(other),
        }
    }

    /// Subscribe using a single monotonic `registry_seq` cursor and report
    /// explicit `resync_required` if the journal ring buffer evicted events
    /// after `after_sequence`.
    pub fn subscribe_since(
        &self,
        key: &SessionKey,
        working_dir: PathBuf,
        after_sequence: Option<u64>,
    ) -> Result<SubscribeSinceOutcome, RegistryError> {
        match self.subscribe_since_existing(key, after_sequence) {
            Ok(outcome) => Ok(outcome),
            Err(RegistryError::UnknownSession { .. }) => {
                self.open_or_attach(key.clone(), working_dir)?;
                self.subscribe_since_existing(key, after_sequence)
            }
            Err(other) => Err(other),
        }
    }

    /// Authoritative sequence bounds `(oldest_seq, latest_seq)` and active
    /// pending steer ids for `open_session` snapshot handshakes.
    pub fn open_snapshot_meta(&self, key: &SessionKey) -> Option<(u64, u64, Vec<String>)> {
        let guard = self
            .entry_shard(key)
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let inner = guard.get(key)?;
        let oldest_seq = inner
            .journal
            .front()
            .map(|e| e.sequence)
            .unwrap_or(inner.next_sequence);
        let latest_seq = inner.next_sequence.saturating_sub(1);
        let mut pending: Vec<String> = inner.pending_steer_ids.iter().cloned().collect();
        pending.sort();
        Some((oldest_seq, latest_seq, pending))
    }

    /// Reserve the next monotonic session sequence number so daemon `/chat`
    /// operations and registry-backed watches share one sequence space.
    pub fn allocate_shared_seq(&self, key: &SessionKey, working_dir: PathBuf) -> u64 {
        let _ = self.open_or_attach(key.clone(), working_dir);
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let Some(inner) = guard.get_mut(key) else {
            return 0;
        };
        let seq = inner.next_sequence;
        inner.next_sequence = inner.next_sequence.wrapping_add(1);
        seq
    }

    /// 推进共享序列号下界，保证 `/chat` 回合写入的帧序号不会被后续观察者回退或碰撞。
    pub fn advance_shared_seq(&self, key: &SessionKey, min_seq: u64) {
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let Some(inner) = guard.get_mut(key) else {
            return;
        };
        let next = min_seq.saturating_add(1);
        if inner.next_sequence < next {
            inner.next_sequence = next;
        }
    }

    fn subscribe_since_existing(
        &self,
        key: &SessionKey,
        after_sequence: Option<u64>,
    ) -> Result<SubscribeSinceOutcome, RegistryError> {
        let guard = self
            .entry_shard(key)
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let inner = guard.get(key).ok_or(RegistryError::UnknownSession {
            session_id: key.clone(),
        })?;
        let oldest_seq = inner
            .journal
            .front()
            .map(|e| e.sequence)
            .unwrap_or(inner.next_sequence);
        let latest_seq = inner.next_sequence.saturating_sub(1);
        let resync_required = after_sequence
            .is_some_and(|after| !inner.journal.is_empty() && after.saturating_add(1) < oldest_seq);
        let replay: Vec<_> = if resync_required {
            Vec::new()
        } else {
            inner
                .journal
                .iter()
                .filter(|e| after_sequence.is_none_or(|after| e.sequence > after))
                .cloned()
                .collect()
        };
        let rx = inner.event_tx.subscribe();
        Ok(SubscribeSinceOutcome {
            replay,
            rx,
            resync_required,
            oldest_seq,
            latest_seq,
        })
    }

    /// 仅异步下发 `DriverCommand::Shutdown` 并立即移除条目；若调用方随后需要立即重建同会话 runtime，
    /// 必须先 `await handle.shutdown()` 等待租约释放，再调用 `detach_if_runtime_instance`。
    pub fn release_if_idle(&self, key: &SessionKey) -> bool {
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        match guard.get(key) {
            Some(entry) if entry.meta.activity.is_idle_releasable() => {
                if let Some(handle) = entry.handle.as_ref() {
                    let _ = handle.dispatch(DriverCommand::Shutdown);
                }
                guard.remove(key);
                self.live_entry_count.fetch_sub(1, Ordering::Relaxed);
                true
            }
            _ => false,
        }
    }

    /// 仅异步下发 `DriverCommand::Shutdown` 并立即移除条目；调用方必须先确保 `handle.shutdown().await`
    /// 已完成（或接受异步退出），避免立刻重开同会话时撞上旧租约。
    pub fn force_remove(&self, key: &SessionKey) -> bool {
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.remove(key) {
            self.live_entry_count.fetch_sub(1, Ordering::Relaxed);
            if let Some(handle) = entry.handle.as_ref() {
                let _ = handle.dispatch(DriverCommand::Shutdown);
            }
            true
        } else {
            false
        }
    }

    pub fn detach(&self, key: &SessionKey) -> bool {
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if guard.remove(key).is_some() {
            self.live_entry_count.fetch_sub(1, Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    /// Remove `key` only if it is still bound to `runtime_instance_id`.
    /// Used by an owner pump's idle-TTL / exit cleanup so it can never detach a
    /// replacement runtime that was bound after this one stopped.
    pub fn detach_if_runtime_instance(&self, key: &SessionKey, runtime_instance_id: &str) -> bool {
        let mut guard = self
            .entry_shard(key)
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let matches = guard.get(key).is_some_and(|entry| {
            entry.meta.runtime_instance_id.as_deref() == Some(runtime_instance_id)
        });
        if matches {
            guard.remove(key);
            self.live_entry_count.fetch_sub(1, Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    /// 向所有条目异步下发 `DriverCommand::Shutdown` 并清空注册表（不等待租约释放）。
    pub fn shutdown_all(&self) {
        for shard in self.entry_shards.iter() {
            let mut guard = shard.write().unwrap_or_else(|e| e.into_inner());
            for (_, entry) in guard.drain() {
                self.live_entry_count.fetch_sub(1, Ordering::Relaxed);
                if let Some(handle) = entry.handle.as_ref() {
                    let _ = handle.dispatch(DriverCommand::Shutdown);
                }
            }
        }
    }

    /// 对不在 `keep` 内且空闲可释放的条目异步下发 `DriverCommand::Shutdown` 并移除（不等待租约释放）。
    pub fn retain_sessions(&self, keep: &HashSet<SessionKey>) {
        for shard in self.entry_shards.iter() {
            let mut guard = shard.write().unwrap_or_else(|e| e.into_inner());
            let stale: Vec<SessionKey> = guard
                .keys()
                .filter(|id| !keep.contains(*id))
                .cloned()
                .collect();
            for id in stale {
                if guard
                    .get(&id)
                    .is_some_and(|e| e.meta.activity.is_idle_releasable())
                {
                    if let Some(entry) = guard.remove(&id) {
                        self.live_entry_count.fetch_sub(1, Ordering::Relaxed);
                        if let Some(handle) = entry.handle.as_ref() {
                            let _ = handle.dispatch(DriverCommand::Shutdown);
                        }
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    UnknownSession { session_id: SessionKey },
    HandleNotReady { session_id: SessionKey },
    Unavailable { session_id: SessionKey },
    LiveLimit { max: usize },
}

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownSession { session_id } => {
                write!(f, "session {session_id} is not in the runtime registry")
            }
            Self::HandleNotReady { session_id } => {
                write!(f, "session {session_id} runtime handle is not ready")
            }
            Self::Unavailable { session_id } => {
                write!(f, "session {session_id} coding runtime is unavailable")
            }
            Self::LiveLimit { max } => {
                write!(f, "too many live sessions (max {max})")
            }
        }
    }
}

impl std::error::Error for RegistryError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn open_or_attach_is_idempotent_per_session() {
        let reg = SessionRuntimeRegistry::new();
        let (o1, e1) = reg
            .open_or_attach("s1".into(), PathBuf::from("/proj"))
            .unwrap();
        assert_eq!(o1, OpenOutcome::Registered);
        let (o2, e2) = reg
            .open_or_attach("s1".into(), PathBuf::from("/proj"))
            .unwrap();
        assert_eq!(o2, OpenOutcome::Attached);
        assert_eq!(e1.session_id, e2.session_id);
    }

    #[test]
    fn bound_runtime_generation_zero_is_authoritative_for_correlated_requests() {
        let reg = SessionRuntimeRegistry::new();
        let key = "s1".to_string();
        reg.open_or_attach(key.clone(), PathBuf::from("/proj"))
            .unwrap();
        let (handle, _control) = crate::runtime::coding_runtime_control_channel();
        let runtime_instance_id = handle.instance_id().to_string();
        assert_eq!(handle.status().generation, 0);
        assert!(reg.bind_handle(&key, handle, None));

        let bound = reg.lookup(&key).expect("bound registry entry");
        assert_eq!(bound.generation, 0);
        assert_eq!(
            bound.runtime_instance_id.as_deref(),
            Some(runtime_instance_id.as_str())
        );
        assert!(reg.push_runtime_event_for_runtime(
            &key,
            &runtime_instance_id,
            0,
            crate::runtime::CodingRuntimeEvent::Request(crate::runtime::RuntimeRequest {
                id: 1,
                kind: "approval".into(),
                payload: serde_json::json!({}),
                snapshot: None,
            }),
        ));
        assert!(reg.pending_request_matches(&key, &runtime_instance_id, 0, 1, "approval"));
        let (replay, _rx) = reg.subscribe(&key, None).unwrap();
        assert!(replay.iter().any(|event| {
            event.runtime_instance_id.as_deref() == Some(runtime_instance_id.as_str())
                && event.generation == 0
                && matches!(
                    &event.runtime,
                    Some(crate::runtime::CodingRuntimeEvent::Request(request)) if request.id == 1
                )
        }));
    }

    #[test]
    fn replacement_runtime_rejects_old_owner_with_reused_generation_and_request_id() {
        let reg = SessionRuntimeRegistry::new();
        let key = "s1".to_string();
        reg.open_or_attach(key.clone(), PathBuf::from("/proj"))
            .unwrap();

        let (old_handle, old_control) = crate::runtime::coding_runtime_control_channel();
        let old_instance_id = old_handle.instance_id().to_string();
        assert!(reg.bind_handle(&key, old_handle.clone(), None));
        drop(old_control);
        assert!(old_handle.is_stopped());

        let (new_handle, _new_control) = crate::runtime::coding_runtime_control_channel();
        let new_instance_id = new_handle.instance_id().to_string();
        assert_ne!(old_instance_id, new_instance_id);
        assert_eq!(new_handle.status().generation, 0);
        assert!(reg.bind_handle(&key, new_handle, None));
        assert!(reg.push_runtime_event_for_runtime(
            &key,
            &new_instance_id,
            0,
            crate::runtime::CodingRuntimeEvent::Request(crate::runtime::RuntimeRequest {
                id: 1,
                kind: "approval".into(),
                payload: serde_json::json!({}),
                snapshot: None,
            }),
        ));

        assert!(!reg.push_runtime_event_for_runtime(
            &key,
            &old_instance_id,
            0,
            crate::runtime::CodingRuntimeEvent::Request(crate::runtime::RuntimeRequest {
                id: 1,
                kind: "approval".into(),
                payload: serde_json::json!({}),
                snapshot: None,
            }),
        ));
        assert!(!reg.pending_request_matches(&key, &old_instance_id, 0, 1, "approval"));
        assert!(reg.pending_request_matches(&key, &new_instance_id, 0, 1, "approval"));
        assert_eq!(
            reg.lookup(&key).unwrap().runtime_instance_id.as_deref(),
            Some(new_instance_id.as_str())
        );
    }

    #[test]
    fn active_runtime_cannot_be_rebound_to_a_different_owner() {
        let reg = SessionRuntimeRegistry::new();
        let key = "s1".to_string();
        reg.open_or_attach(key.clone(), PathBuf::from("/proj"))
            .unwrap();
        let (first, _first_control) = crate::runtime::coding_runtime_control_channel();
        let first_instance_id = first.instance_id().to_string();
        let (second, _second_control) = crate::runtime::coding_runtime_control_channel();

        assert!(reg.bind_handle(&key, first, None));
        assert!(!reg.bind_handle(&key, second, None));
        assert_eq!(
            reg.lookup(&key).unwrap().runtime_instance_id.as_deref(),
            Some(first_instance_id.as_str())
        );
    }

    #[test]
    fn detach_if_runtime_instance_only_removes_matching_owner() {
        let reg = SessionRuntimeRegistry::new();
        let key = "s1".to_string();
        reg.open_or_attach(key.clone(), PathBuf::from("/proj"))
            .unwrap();
        let (handle, _control) = crate::runtime::coding_runtime_control_channel();
        let instance_id = handle.instance_id().to_string();
        assert!(reg.bind_handle(&key, handle, None));

        assert!(!reg.detach_if_runtime_instance(&key, "someone-else"));
        assert!(reg.lookup(&key).is_some());
        assert!(reg.detach_if_runtime_instance(&key, &instance_id));
        assert!(reg.lookup(&key).is_none());
    }

    #[test]
    fn runtime_scoped_resolution_requires_exact_generation_request_and_kind() {
        let reg = SessionRuntimeRegistry::new();
        let key = "s1".to_string();
        reg.open_or_attach(key.clone(), PathBuf::from("/proj"))
            .unwrap();
        let (handle, _control) = crate::runtime::coding_runtime_control_channel();
        let runtime_instance_id = handle.instance_id().to_string();
        assert!(reg.bind_handle(&key, handle, None));
        assert!(reg.push_runtime_event_for_runtime(
            &key,
            &runtime_instance_id,
            0,
            crate::runtime::CodingRuntimeEvent::Request(crate::runtime::RuntimeRequest {
                id: 9,
                kind: "approval".into(),
                payload: serde_json::json!({}),
                snapshot: None,
            }),
        ));

        assert!(!reg.push_view_event_for_runtime(
            &key,
            &runtime_instance_id,
            1,
            SessionViewEvent::RequestResolved {
                request_id: 9,
                kind: "approval".into(),
            },
        ));
        assert!(!reg.push_view_event_for_runtime(
            &key,
            &runtime_instance_id,
            0,
            SessionViewEvent::RequestResolved {
                request_id: 9,
                kind: "user_input".into(),
            },
        ));
        assert!(reg.pending_request_matches(&key, &runtime_instance_id, 0, 9, "approval"));
        assert!(reg.push_view_event_for_runtime(
            &key,
            &runtime_instance_id,
            0,
            SessionViewEvent::RequestResolved {
                request_id: 9,
                kind: "approval".into(),
            },
        ));
        assert!(!reg.pending_request_matches(&key, &runtime_instance_id, 0, 9, "approval"));
    }

    #[tokio::test]
    async fn list_activity_scopes_by_working_dir() {
        let reg = SessionRuntimeRegistry::new();
        reg.open_or_attach("a".into(), PathBuf::from("/p1"))
            .unwrap();
        reg.open_or_attach("b".into(), PathBuf::from("/p2"))
            .unwrap();
        let p1 = reg.list_activity(Path::new("/p1"));
        assert_eq!(p1.len(), 1);
        assert_eq!(p1[0].0, "a");
    }

    #[tokio::test]
    async fn select_semantics_do_not_require_reconfigure() {
        // Registry holds A and B independently; "view switch" is a client concern.
        let reg = SessionRuntimeRegistry::new();
        reg.open_or_attach("a".into(), PathBuf::from("/p")).unwrap();
        reg.open_or_attach("b".into(), PathBuf::from("/p")).unwrap();
        reg.set_activity(&"a".into(), RuntimeActivity::Running);
        assert_eq!(reg.activity(&"a".into()), Some(RuntimeActivity::Running));
        assert_eq!(reg.activity(&"b".into()), Some(RuntimeActivity::Starting));
        // Switching the view to B must not clear A's busy state.
        assert!(reg.activity(&"a".into()).unwrap().is_busy());
    }

    #[tokio::test]
    async fn retain_sessions_drops_idle_stale_only() {
        let reg = SessionRuntimeRegistry::new();
        reg.open_or_attach("keep".into(), PathBuf::from("/p"))
            .unwrap();
        reg.open_or_attach("drop".into(), PathBuf::from("/p"))
            .unwrap();
        reg.set_activity(&"drop".into(), RuntimeActivity::Ready);
        reg.set_activity(&"keep".into(), RuntimeActivity::Running);
        let mut keep = HashSet::new();
        keep.insert("keep".into());
        reg.retain_sessions(&keep);
        assert!(reg.lookup(&"keep".into()).is_some());
        assert!(reg.lookup(&"drop".into()).is_none());
    }

    #[tokio::test]
    async fn subscribe_replays_journal_after_sequence() {
        let reg = SessionRuntimeRegistry::new();
        reg.open_or_attach("s".into(), PathBuf::from("/p")).unwrap();
        reg.set_activity(&"s".into(), RuntimeActivity::Ready);
        reg.set_activity(&"s".into(), RuntimeActivity::Running);
        let (replay, _rx) = reg.subscribe(&"s".into(), Some(0)).unwrap();
        assert!(replay
            .iter()
            .any(|e| e.activity == RuntimeActivity::Running));
    }

    #[tokio::test]
    async fn turn_finished_clears_delta_journal_so_reconnect_does_not_duplicate() {
        use jeikcode_kernel::event::AgentEvent;
        let reg = SessionRuntimeRegistry::new();
        reg.open_or_attach("s".into(), PathBuf::from("/p")).unwrap();
        assert!(reg.push_runtime_event(
            &"s".into(),
            1,
            crate::runtime::CodingRuntimeEvent::Agent(AgentEvent::TextDelta("hi".into())),
        ));
        assert!(reg.push_runtime_event(
            &"s".into(),
            1,
            crate::runtime::CodingRuntimeEvent::TurnFinished(
                crate::runtime::TurnCompletion::SnapshotUnavailable {
                    turn_id: 1,
                    reason: jeikcode_kernel::event::StopReason::Stopped,
                    error: crate::runtime::RuntimeSnapshotError {
                        message: "done".into(),
                    },
                    stats: crate::runtime::RuntimeTurnStats {
                        last_usage: None,
                        duration: std::time::Duration::from_millis(1),
                        turn_count: 1,
                        tool_call_count: 0,
                    },
                },
            ),
        ));
        let (replay, _rx) = reg.subscribe(&"s".into(), None).unwrap();
        assert!(
            replay.iter().all(|event| !matches!(
                event.runtime,
                Some(crate::runtime::CodingRuntimeEvent::Agent(
                    AgentEvent::TextDelta(_)
                ))
            )),
            "completed-turn deltas must not be replayed on the next live join"
        );
        assert!(replay.iter().any(|event| matches!(
            event.runtime,
            Some(crate::runtime::CodingRuntimeEvent::TurnFinished(_))
        )));
    }

    #[tokio::test]
    async fn push_runtime_event_fans_out_text_delta_to_subscribers() {
        use jeikcode_kernel::event::AgentEvent;
        let reg = SessionRuntimeRegistry::new();
        reg.open_or_attach("s".into(), PathBuf::from("/p")).unwrap();
        let (replay_before, mut rx) = reg.subscribe(&"s".into(), None).unwrap();
        assert!(replay_before
            .iter()
            .all(|e| e.runtime.is_none() && e.view.is_none()));
        assert!(reg.push_runtime_event(
            &"s".into(),
            1,
            crate::runtime::CodingRuntimeEvent::Agent(AgentEvent::TextDelta("hi".into())),
        ));
        let got = rx.recv().await.expect("fan-out");
        match got.runtime {
            Some(crate::runtime::CodingRuntimeEvent::Agent(AgentEvent::TextDelta(text))) => {
                assert_eq!(text, "hi");
            }
            other => panic!("expected TextDelta, got {other:?}"),
        }
        assert_eq!(got.activity, RuntimeActivity::Running);
    }

    #[tokio::test]
    async fn push_runtime_event_preserves_repeated_streaming_deltas() {
        use jeikcode_kernel::event::AgentEvent;
        let reg = SessionRuntimeRegistry::new();
        reg.open_or_attach("s".into(), PathBuf::from("/p")).unwrap();
        let (_replay, mut rx) = reg.subscribe(&"s".into(), None).unwrap();
        let tokens = [
            "（", "原", "13", "条", "，", "（", "2", "条", "）", "\n\n", "**", "1.", "标题", "**",
            "\n\n", "（",
        ];
        for tok in tokens {
            assert!(reg.push_runtime_event(
                &"s".into(),
                1,
                crate::runtime::CodingRuntimeEvent::Agent(AgentEvent::TextDelta(tok.into())),
            ));
        }
        let mut rebuilt = String::new();
        for _ in 0..tokens.len() {
            let got = rx.recv().await.expect("fan-out");
            match got.runtime {
                Some(crate::runtime::CodingRuntimeEvent::Agent(AgentEvent::TextDelta(text))) => {
                    rebuilt.push_str(&text);
                }
                other => panic!("expected TextDelta, got {other:?}"),
            }
        }
        assert_eq!(rebuilt, tokens.concat());

        // Reasoning 与 ToolProgress 同样不得按内容去重丢失重复片段。
        for _ in 0..2 {
            assert!(reg.push_runtime_event(
                &"s".into(),
                1,
                crate::runtime::CodingRuntimeEvent::Agent(AgentEvent::Reasoning("。".into())),
            ));
            assert!(reg.push_runtime_event(
                &"s".into(),
                1,
                crate::runtime::CodingRuntimeEvent::Agent(AgentEvent::ToolProgress {
                    call_id: "c1".into(),
                    message: ".".into(),
                }),
            ));
        }
        let mut reasoning_count = 0usize;
        let mut progress_count = 0usize;
        for _ in 0..4 {
            let got = rx.recv().await.expect("fan-out");
            match got.runtime {
                Some(crate::runtime::CodingRuntimeEvent::Agent(AgentEvent::Reasoning(text))) => {
                    assert_eq!(text, "。");
                    reasoning_count += 1;
                }
                Some(crate::runtime::CodingRuntimeEvent::Agent(AgentEvent::ToolProgress {
                    message,
                    ..
                })) => {
                    assert_eq!(message, ".");
                    progress_count += 1;
                }
                other => panic!("unexpected event: {other:?}"),
            }
        }
        assert_eq!(reasoning_count, 2);
        assert_eq!(progress_count, 2);
    }

    #[tokio::test]
    async fn push_runtime_event_for_runtime_preserves_repeated_text_deltas() {
        use jeikcode_kernel::event::AgentEvent;
        let reg = SessionRuntimeRegistry::new();
        reg.open_or_attach("s".into(), PathBuf::from("/p")).unwrap();
        let (handle, _control) = crate::runtime::coding_runtime_control_channel();
        let instance_id = handle.instance_id().to_string();
        let gen = handle.status().generation;
        assert!(reg.bind_handle(&"s".into(), handle, Some(1)));
        let (_replay, mut rx) = reg.subscribe(&"s".into(), None).unwrap();
        for tok in ["(", "a", "(", "b", "(", "c"] {
            assert!(reg.push_runtime_event_for_runtime(
                &"s".into(),
                &instance_id,
                gen,
                crate::runtime::CodingRuntimeEvent::Agent(AgentEvent::TextDelta(tok.into())),
            ));
        }
        let mut got_text = String::new();
        // bind_handle 可能先推送了 Ready 的 activity 事件，按实际收到的 TextDelta 拼回。
        while got_text.len() < 6 {
            let ev = rx.recv().await.expect("fan-out");
            if let Some(crate::runtime::CodingRuntimeEvent::Agent(AgentEvent::TextDelta(text))) =
                ev.runtime
            {
                got_text.push_str(&text);
            }
        }
        assert_eq!(got_text, "(a(b(c");
    }

    #[tokio::test]
    async fn push_view_event_fans_out_input_accepted() {
        let reg = SessionRuntimeRegistry::new();
        reg.open_or_attach("s".into(), PathBuf::from("/p")).unwrap();
        let (_replay, mut rx) = reg.subscribe(&"s".into(), None).unwrap();
        assert!(reg.push_view_event(
            &"s".into(),
            SessionViewEvent::InputAccepted {
                input: UserInput::from("hello"),
                client_input_id: Some("c1".into()),
            },
        ));
        let got = rx.recv().await.expect("view fan-out");
        match got.view {
            Some(SessionViewEvent::InputAccepted {
                input,
                client_input_id,
            }) => {
                assert_eq!(input.text, "hello");
                assert_eq!(client_input_id.as_deref(), Some("c1"));
            }
            other => panic!("expected InputAccepted, got {other:?}"),
        }
    }

    #[test]
    fn note_terminal_bumps_seq_without_replaying_on_first_sight() {
        let reg = SessionRuntimeRegistry::new();
        reg.open_or_attach("s".into(), PathBuf::from("/p")).unwrap();
        let fresh = reg.lookup(&"s".into()).unwrap();
        assert_eq!(fresh.terminal_seq, 0);
        assert!(fresh.last_terminal.is_none());

        assert!(reg.note_terminal(&"s".into(), "completed"));
        let done = reg.lookup(&"s".into()).unwrap();
        assert_eq!(done.terminal_seq, 1);
        assert_eq!(done.last_terminal.as_deref(), Some("completed"));
        assert_eq!(done.activity, RuntimeActivity::Ready);

        assert!(reg.note_terminal(&"s".into(), "stopped"));
        let stopped = reg.lookup(&"s".into()).unwrap();
        assert_eq!(stopped.terminal_seq, 2);
        assert_eq!(stopped.last_terminal.as_deref(), Some("stopped"));
    }

    #[test]
    fn stop_reason_labels_match_notification_policy() {
        use jeikcode_kernel::event::StopReason;
        assert_eq!(stop_reason_terminal_label(StopReason::Stopped), "completed");
        assert_eq!(stop_reason_terminal_label(StopReason::Cancelled), "stopped");
        assert_eq!(
            stop_reason_terminal_label(StopReason::ProviderError),
            "failed"
        );
        assert_eq!(stop_reason_terminal_label(StopReason::MaxRounds), "stopped");
    }

    #[test]
    fn view_only_rows_are_not_live_turns() {
        assert!(!RuntimeActivity::Starting.is_live_turn());
        assert!(!RuntimeActivity::Ready.is_live_turn());
        assert!(!RuntimeActivity::Reconfiguring.is_live_turn());
        assert!(RuntimeActivity::Running.is_live_turn());
        assert!(RuntimeActivity::WaitingApproval.is_live_turn());
        assert!(RuntimeActivity::WaitingUserInput.is_live_turn());

        let reg = SessionRuntimeRegistry::new();
        reg.open_or_attach("a".into(), PathBuf::from("/p")).unwrap();
        assert!(
            reg.live_turn_session_ids().is_empty(),
            "subscribe/open_or_attach Starting must not occupy /chat/active"
        );
        reg.set_activity(&"a".into(), RuntimeActivity::Running);
        assert!(
            reg.live_turn_session_ids().is_empty(),
            "InputAccepted without a bound handle must not occupy /chat/active"
        );
    }

    #[test]
    fn request_user_input_activity_is_not_approval() {
        use crate::runtime::RuntimeRequest;
        let user_input = crate::runtime::CodingRuntimeEvent::Request(RuntimeRequest {
            id: 1,
            kind: jeikcode_capabilities::tools::request_user_input::REQUEST_USER_INPUT_KIND.into(),
            payload: serde_json::json!({}),
            snapshot: None,
        });
        assert_eq!(
            activity_from_runtime_event(&user_input, RuntimeActivity::Running),
            RuntimeActivity::WaitingUserInput
        );
        let approval = crate::runtime::CodingRuntimeEvent::Request(RuntimeRequest {
            id: 2,
            kind: "approval".into(),
            payload: serde_json::json!({}),
            snapshot: None,
        });
        assert_eq!(
            activity_from_runtime_event(&approval, RuntimeActivity::Running),
            RuntimeActivity::WaitingApproval
        );
    }

    #[test]
    fn provider_fingerprint_round_trips_and_clears() {
        // Cache for an unknown session is `None`.
        let reg = SessionRuntimeRegistry::new();
        assert!(reg.provider_fingerprint(&"missing".into()).is_none());

        // open_or_attach does not synthesize a fingerprint — a freshly opened
        // session still has no cached fingerprint, so the caller knows to
        // treat the next comparison as "unknown → reload required".
        reg.open_or_attach("s".into(), PathBuf::from("/p")).unwrap();
        assert!(reg.provider_fingerprint(&"s".into()).is_none());

        // Explicit set is observable.
        reg.set_provider_fingerprint(&"s".into(), Some("fp-a".into()));
        assert_eq!(
            reg.provider_fingerprint(&"s".into()).as_deref(),
            Some("fp-a"),
        );

        // Overwriting a fingerprint reflects the new value (used after a
        // successful reload).
        reg.set_provider_fingerprint(&"s".into(), Some("fp-b".into()));
        assert_eq!(
            reg.provider_fingerprint(&"s".into()).as_deref(),
            Some("fp-b"),
        );

        // Clearing returns to None so the next comparison can re-detect a
        // bind-vs-request mismatch (e.g. when the runner is torn down).
        reg.set_provider_fingerprint(&"s".into(), None);
        assert!(reg.provider_fingerprint(&"s".into()).is_none());
    }

    #[test]
    fn registry_supports_128_sessions_and_lru_evicts_oldest_idle_entry() {
        let reg = SessionRuntimeRegistry::new();
        assert_eq!(MAX_LIVE_SESSIONS, 128);
        for i in 0..MAX_LIVE_SESSIONS {
            let sid = format!("sess-{i}");
            reg.open_or_attach(sid.clone(), PathBuf::from("/p"))
                .unwrap();
            if i == 0 {
                // Keep sess-0 untouched longer while touching sess-1 later.
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        // Touch sess-1 so sess-0 remains the oldest LRU idle entry.
        let _ = reg.lookup(&"sess-1".to_string());
        // Adding session #129 must auto-evict the oldest idle session instead of failing.
        reg.open_or_attach("sess-128".into(), PathBuf::from("/p"))
            .expect("129th session should evict oldest idle entry");
        assert!(
            reg.lookup(&"sess-0".to_string()).is_none(),
            "oldest idle session should be evicted under LRU"
        );
        assert!(reg.lookup(&"sess-128".to_string()).is_some());
    }

    #[test]
    fn pause_clock_tracks_waiting_transitions_and_resets_on_terminal() {
        let reg = SessionRuntimeRegistry::new();
        reg.open_or_attach("s-pause".into(), PathBuf::from("/p"))
            .unwrap();
        reg.set_activity(&"s-pause".into(), RuntimeActivity::Running);
        {
            let mut guard = reg.entry_shard("s-pause").write().unwrap();
            let inner = guard.get_mut("s-pause").unwrap();
            inner.update_pause_clock(RuntimeActivity::WaitingUserInput, 10_000);
            assert_eq!(inner.meta.paused_since_ms, Some(10_000));
            assert_eq!(inner.meta.accumulated_paused_ms, 0);

            inner.update_pause_clock(RuntimeActivity::WaitingApproval, 12_000);
            assert_eq!(inner.meta.paused_since_ms, Some(10_000));
            assert_eq!(inner.meta.accumulated_paused_ms, 0);

            inner.update_pause_clock(RuntimeActivity::Running, 15_000);
            assert_eq!(inner.meta.paused_since_ms, None);
            assert_eq!(inner.meta.accumulated_paused_ms, 5_000);

            inner.update_pause_clock(RuntimeActivity::WaitingApproval, 20_000);
            inner.update_pause_clock(RuntimeActivity::Running, 23_000);
            assert_eq!(inner.meta.paused_since_ms, None);
            assert_eq!(inner.meta.accumulated_paused_ms, 8_000);

            inner.update_pause_clock(RuntimeActivity::Ready, 25_000);
            assert_eq!(inner.meta.paused_since_ms, None);
            assert_eq!(inner.meta.accumulated_paused_ms, 0);
        }
    }

    #[test]
    fn turn_sleep_and_compaction_update_activity_and_live_turn() {
        use crate::runtime::{CodingRuntimeEvent, CompactTrigger, CompactionCompletion};

        assert!(RuntimeActivity::Sleeping.is_busy());
        assert!(RuntimeActivity::Sleeping.is_live_turn());
        assert!(RuntimeActivity::Compacting.is_busy());
        assert!(RuntimeActivity::Compacting.is_live_turn());

        let act = activity_from_runtime_event(
            &CodingRuntimeEvent::TurnSleepChanged { sleeping: true },
            RuntimeActivity::Running,
        );
        assert_eq!(act, RuntimeActivity::Sleeping);
        let woke = activity_from_runtime_event(
            &CodingRuntimeEvent::TurnSleepChanged { sleeping: false },
            act,
        );
        assert_eq!(woke, RuntimeActivity::Running);

        let compacting = activity_from_runtime_event(
            &CodingRuntimeEvent::CompactionStarted {
                trigger: CompactTrigger::Manual { focus: None },
            },
            RuntimeActivity::Running,
        );
        assert_eq!(compacting, RuntimeActivity::Compacting);
        let finished = activity_from_runtime_event(
            &CodingRuntimeEvent::CompactionFinished {
                completion: CompactionCompletion::Interrupted {
                    trigger: CompactTrigger::Manual { focus: None },
                    reason: crate::runtime::CompactionInterruption::RuntimeReconfigured,
                },
            },
            compacting,
        );
        assert_eq!(finished, RuntimeActivity::Running);
    }

    #[test]
    fn push_view_deduplicates_input_accepted_and_pending_steers_by_id() {
        let reg = SessionRuntimeRegistry::new();
        let sid: SessionKey = "s-dedup".into();
        reg.open_or_attach(sid.clone(), PathBuf::from("/p"))
            .unwrap();

        let mut input = UserInput::from("hello");
        input.id = Some("u-1".into());
        assert!(reg.push_view_event(
            &sid,
            SessionViewEvent::InputAccepted {
                input: input.clone(),
                client_input_id: Some("u-1".into()),
            }
        ));
        assert!(!reg.push_view_event(
            &sid,
            SessionViewEvent::InputAccepted {
                input,
                client_input_id: Some("u-1".into()),
            }
        ));

        assert!(reg.push_view_event(
            &sid,
            SessionViewEvent::SteerPending {
                text: "steer".into(),
                display_text: Some("steer".into()),
                images: Vec::new(),
                client_input_id: Some("st-1".into()),
            }
        ));
        assert!(!reg.push_view_event(
            &sid,
            SessionViewEvent::SteerPending {
                text: "steer".into(),
                display_text: Some("steer".into()),
                images: Vec::new(),
                client_input_id: Some("st-1".into()),
            }
        ));
        // Closing via Steered clears pending id so replays are clean.
        assert!(reg.push_view_event(
            &sid,
            SessionViewEvent::Steered {
                count: 1,
                inputs: Vec::new(),
                client_input_ids: vec![Some("st-1".into())],
                anchor_message_id: None,
                woke_held_turn: true,
            }
        ));
    }

    #[test]
    fn subscribe_since_reports_resync_required_on_eviction() {
        let reg = SessionRuntimeRegistry::new();
        let sid: SessionKey = "s-resync".into();
        reg.open_or_attach(sid.clone(), PathBuf::from("/p"))
            .unwrap();
        for i in 0..(JOURNAL_CAP + 5) {
            reg.push_view_event(&sid, SessionViewEvent::CommandOutput(format!("m-{i}")));
        }
        let outcome = reg
            .subscribe_since(&sid, PathBuf::from("/p"), Some(0))
            .unwrap();
        assert!(outcome.resync_required);
        assert!(outcome.replay.is_empty());

        let cont = reg
            .subscribe_since(&sid, PathBuf::from("/p"), Some(outcome.latest_seq))
            .unwrap();
        assert!(!cont.resync_required);
        assert!(cont.replay.is_empty());
    }
}
