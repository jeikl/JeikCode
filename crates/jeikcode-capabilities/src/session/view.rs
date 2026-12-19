//! Authoritative per-session view state shared by TUI and WebUI.
//!
//! Both UIs render the same small, versioned document instead of independently
//! re-deriving todo / process / steer / activity state from raw events. The
//! document lives in the process that owns the session runtime (daemon or the
//! in-process `/webui` server); observers subscribe to snapshot + delta frames.
//!
//! Ordering contract:
//! - `boot_id` changes on every process start. A new `boot_id` invalidates all
//!   revisions held by a client (daemon restart / cold start).
//! - Each mutation bumps both the document `rev` and the touched section
//!   revision. Section values are complete snapshots, so applying a newer
//!   section delta is always idempotent.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;

pub const SECTION_ACTIVITY: &str = "activity";
pub const SECTION_TODOS: &str = "todos";
pub const SECTION_TASKS: &str = "tasks";
pub const SECTION_STEERS: &str = "steers";
pub const SECTION_CONFIG: &str = "config";
pub const SECTION_INTERACTIVE: &str = "interactive";
pub const SECTION_USAGE: &str = "usage";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SectionView<T> {
    pub revision: u64,
    pub value: T,
}

impl<T: Default> Default for SectionView<T> {
    fn default() -> Self {
        Self {
            revision: 0,
            value: T::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ActivityView {
    pub running: bool,
    /// Canonical activity label: `idle` / `running` / `sleeping` /
    /// `compacting` / `terminal` / ...
    pub status: String,
    pub started_at: Option<u64>,
    pub updated_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct TodoViewItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub content: String,
    /// `pending` | `in_progress` | `completed` (matches TodoStatus serde).
    pub status: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct TodosView {
    pub items: Vec<TodoViewItem>,
    /// Revision of the durable TodoBoard itself (0 for an unknown/empty slot).
    pub revision: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct TaskViewRow {
    pub task_id: String,
    /// `promoted_foreground` | `detached_service`.
    pub kind: String,
    pub pid: u32,
    pub command: String,
    /// Kept for wire compatibility; clients derive elapsed from `started_at_ms`.
    pub uptime_secs: u64,
    pub log_path: String,
    pub hard_limit_secs: u64,
    pub started_at_ms: u64,
    /// Whether this task is backed by a persistent PTY session.
    #[serde(default)]
    pub pty: bool,
    /// Effective PTY input owner (`user` / `agent`) while the PTY is live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_owner: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct TasksView {
    pub items: Vec<TaskViewRow>,
    pub configured_max_timeout_secs: u64,
    pub next_pulse_at_ms: Option<u64>,
    pub pulse_interval_secs: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct PendingSteerItem {
    pub client_input_id: Option<String>,
    pub message_id: Option<String>,
    pub text: String,
    pub display_text: Option<String>,
    /// `admitted` | `submitted`.
    pub status: String,
    pub created_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SteersView {
    /// Authoritative `/chat/queue` cards (serialized `QueuedMessageItem`).
    pub queue: Vec<serde_json::Value>,
    pub queue_revision: u64,
    /// Live steers admitted into the running turn but not yet folded.
    pub pending: Vec<PendingSteerItem>,
}

/// Session-scoped model / effort / approval-mode selection shared by TUI and
/// WebUI so every observer renders the same header state without re-deriving
/// it from independent event streams.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SessionConfigView {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    /// 会话级思考强度覆盖；缺省（None）表示继承模型默认值，与 SessionDetail 的
    /// 「缺字段 = 继承 provider 默认」保持一致。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget: Option<u32>,
    #[serde(default)]
    pub approval_mode: String,
    #[serde(default)]
    pub global_mode: bool,
}

/// One pending interactive card (permission approval / structured question).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct InteractiveItemView {
    /// `permission_request` | `user_input_request`.
    pub kind: String,
    pub request_id: String,
    #[serde(default)]
    pub payload: serde_json::Value,
}

impl InteractiveItemView {
    pub fn permission(approval_id: impl Into<String>, payload: serde_json::Value) -> Self {
        Self {
            kind: "permission_request".to_string(),
            request_id: approval_id.into(),
            payload,
        }
    }

    pub fn user_input(request_id: u64, payload: serde_json::Value) -> Self {
        Self {
            kind: "user_input_request".to_string(),
            request_id: request_id.to_string(),
            payload,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct InteractiveView {
    #[serde(default)]
    pub pending: Vec<InteractiveItemView>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionViewSnapshot {
    pub session_id: String,
    pub boot_id: String,
    pub rev: u64,
    pub activity: SectionView<ActivityView>,
    pub todos: SectionView<TodosView>,
    pub tasks: SectionView<TasksView>,
    pub steers: SectionView<SteersView>,
    pub config: SectionView<SessionConfigView>,
    pub interactive: SectionView<InteractiveView>,
    pub usage: SectionView<serde_json::Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SessionViewDelta {
    pub session_id: String,
    pub boot_id: String,
    pub rev: u64,
    pub section: String,
    pub section_revision: u64,
    pub value: serde_json::Value,
}

/// Envelope for the `/sessions/:id/view` SSE stream.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type")]
pub enum SessionViewFrame {
    #[serde(rename = "view_snapshot")]
    Snapshot {
        #[serde(flatten)]
        snapshot: SessionViewSnapshot,
    },
    #[serde(rename = "view_delta")]
    Delta {
        #[serde(flatten)]
        delta: SessionViewDelta,
    },
    #[serde(rename = "ping")]
    Ping,
}

#[derive(Clone, Debug)]
struct DocState {
    rev: u64,
    activity: SectionView<ActivityView>,
    todos: SectionView<TodosView>,
    tasks: SectionView<TasksView>,
    steers: SectionView<SteersView>,
    config: SectionView<SessionConfigView>,
    interactive: SectionView<InteractiveView>,
    usage: SectionView<serde_json::Value>,
}

impl Default for DocState {
    fn default() -> Self {
        Self {
            rev: 0,
            activity: SectionView::default(),
            todos: SectionView::default(),
            tasks: SectionView::default(),
            steers: SectionView::default(),
            config: SectionView::default(),
            interactive: SectionView::default(),
            usage: SectionView::default(),
        }
    }
}

pub struct SessionViewAuthority {
    boot_id: String,
    docs: Mutex<HashMap<String, DocState>>,
    tx: broadcast::Sender<SessionViewDelta>,
}

impl SessionViewAuthority {
    fn new() -> Self {
        let (tx, _) = broadcast::channel(512);
        Self {
            boot_id: new_boot_id(),
            docs: Mutex::new(HashMap::new()),
            tx,
        }
    }

    pub fn boot_id(&self) -> &str {
        &self.boot_id
    }

    fn lock_docs(&self) -> std::sync::MutexGuard<'_, HashMap<String, DocState>> {
        self.docs.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn snapshot(&self, session_id: &str) -> SessionViewSnapshot {
        let docs = self.lock_docs();
        let doc = docs.get(session_id).cloned().unwrap_or_default();
        SessionViewSnapshot {
            session_id: session_id.to_string(),
            boot_id: self.boot_id.clone(),
            rev: doc.rev,
            activity: doc.activity,
            todos: doc.todos,
            tasks: doc.tasks,
            steers: doc.steers,
            config: doc.config,
            interactive: doc.interactive,
            usage: doc.usage,
        }
    }

    /// Snapshot of an existing document without creating one.
    pub fn peek(&self, session_id: &str) -> Option<SessionViewSnapshot> {
        let docs = self.lock_docs();
        docs.get(session_id).map(|doc| SessionViewSnapshot {
            session_id: session_id.to_string(),
            boot_id: self.boot_id.clone(),
            rev: doc.rev,
            activity: doc.activity.clone(),
            todos: doc.todos.clone(),
            tasks: doc.tasks.clone(),
            steers: doc.steers.clone(),
            config: doc.config.clone(),
            interactive: doc.interactive.clone(),
            usage: doc.usage.clone(),
        })
    }

    /// Session ids currently tracked by the authority (bounded to live/cached
    /// docs; used to fan out global approval-mode changes).
    pub fn session_ids(&self) -> Vec<String> {
        let docs = self.lock_docs();
        docs.keys().cloned().collect()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SessionViewDelta> {
        self.tx.subscribe()
    }

    /// Subscribe first, then take the atomic snapshot (no missed delta window).
    pub fn subscribe_with_snapshot(
        &self,
        session_id: &str,
    ) -> (SessionViewSnapshot, broadcast::Receiver<SessionViewDelta>) {
        let rx = self.tx.subscribe();
        let snap = self.snapshot(session_id);
        (snap, rx)
    }

    fn emit(&self, delta: SessionViewDelta) {
        let _ = self.tx.send(delta);
    }

    pub fn clear_session(&self, session_id: &str) {
        let mut docs = self.lock_docs();
        docs.remove(session_id);
    }

    pub fn set_activity(&self, session_id: &str, mut value: ActivityView) -> bool {
        if session_id.trim().is_empty() {
            return false;
        }
        let mut docs = self.lock_docs();
        let doc = docs.entry(session_id.to_string()).or_default();
        if value.running {
            if value.started_at.is_none() {
                value.started_at = doc.activity.value.started_at;
            }
        } else {
            value.started_at = None;
        }
        let same = doc.activity.revision > 0
            && doc.activity.value.running == value.running
            && doc.activity.value.status == value.status
            && doc.activity.value.started_at == value.started_at;
        if same {
            return false;
        }
        value.updated_at = now_ms();
        doc.rev = doc.rev.saturating_add(1);
        doc.activity.revision = doc.activity.revision.saturating_add(1);
        doc.activity.value = value.clone();
        let delta = self.make_delta(
            session_id,
            doc,
            SECTION_ACTIVITY,
            doc.activity.revision,
            &value,
        );
        drop(docs);
        self.emit(delta);
        true
    }

    pub fn set_todos(&self, session_id: &str, value: TodosView) -> bool {
        if session_id.trim().is_empty() {
            return false;
        }
        let mut docs = self.lock_docs();
        let doc = docs.entry(session_id.to_string()).or_default();
        if doc.todos.revision > 0 && doc.todos.value == value {
            return false;
        }
        doc.rev = doc.rev.saturating_add(1);
        doc.todos.revision = doc.todos.revision.saturating_add(1);
        doc.todos.value = value.clone();
        let delta = self.make_delta(session_id, doc, SECTION_TODOS, doc.todos.revision, &value);
        drop(docs);
        self.emit(delta);
        true
    }

    pub fn set_tasks(&self, session_id: &str, value: TasksView) -> bool {
        if session_id.trim().is_empty() {
            return false;
        }
        let mut docs = self.lock_docs();
        let doc = docs.entry(session_id.to_string()).or_default();
        if doc.tasks.revision > 0 && doc.tasks.value == value {
            return false;
        }
        doc.rev = doc.rev.saturating_add(1);
        doc.tasks.revision = doc.tasks.revision.saturating_add(1);
        doc.tasks.value = value.clone();
        let delta = self.make_delta(session_id, doc, SECTION_TASKS, doc.tasks.revision, &value);
        drop(docs);
        self.emit(delta);
        true
    }

    pub fn set_steers(&self, session_id: &str, value: SteersView) -> bool {
        if session_id.trim().is_empty() {
            return false;
        }
        let mut docs = self.lock_docs();
        let doc = docs.entry(session_id.to_string()).or_default();
        if doc.steers.revision > 0 && doc.steers.value == value {
            return false;
        }
        doc.rev = doc.rev.saturating_add(1);
        doc.steers.revision = doc.steers.revision.saturating_add(1);
        doc.steers.value = value.clone();
        let delta = self.make_delta(session_id, doc, SECTION_STEERS, doc.steers.revision, &value);
        drop(docs);
        self.emit(delta);
        true
    }

    pub fn set_config(&self, session_id: &str, value: SessionConfigView) -> bool {
        self.update_config(session_id, move |config| *config = value)
    }

    /// Atomically mutate the session config section; identical results do not
    /// bump revisions. `f` always runs, so callers can patch one field without
    /// racing other sections.
    pub fn update_config<F>(&self, session_id: &str, f: F) -> bool
    where
        F: FnOnce(&mut SessionConfigView),
    {
        if session_id.trim().is_empty() {
            return false;
        }
        let mut docs = self.lock_docs();
        let doc = docs.entry(session_id.to_string()).or_default();
        let previous = doc.config.value.clone();
        f(&mut doc.config.value);
        if doc.config.revision > 0 && doc.config.value == previous {
            return false;
        }
        doc.rev = doc.rev.saturating_add(1);
        doc.config.revision = doc.config.revision.saturating_add(1);
        let value = doc.config.value.clone();
        let sec_rev = doc.config.revision;
        let delta = self.make_delta(session_id, doc, SECTION_CONFIG, sec_rev, &value);
        drop(docs);
        self.emit(delta);
        true
    }

    pub fn set_interactive(&self, session_id: &str, value: InteractiveView) -> bool {
        if session_id.trim().is_empty() {
            return false;
        }
        let mut docs = self.lock_docs();
        let doc = docs.entry(session_id.to_string()).or_default();
        if doc.interactive.revision > 0 && doc.interactive.value == value {
            return false;
        }
        doc.rev = doc.rev.saturating_add(1);
        doc.interactive.revision = doc.interactive.revision.saturating_add(1);
        doc.interactive.value = value.clone();
        let sec_rev = doc.interactive.revision;
        let delta = self.make_delta(session_id, doc, SECTION_INTERACTIVE, sec_rev, &value);
        drop(docs);
        self.emit(delta);
        true
    }

    /// Insert or replace a pending interactive card (by kind + request_id).
    pub fn upsert_interactive(&self, session_id: &str, item: InteractiveItemView) -> bool {
        if session_id.trim().is_empty() {
            return false;
        }
        let mut docs = self.lock_docs();
        let doc = docs.entry(session_id.to_string()).or_default();
        let mut pending = doc.interactive.value.pending.clone();
        if let Some(existing) = pending
            .iter_mut()
            .find(|entry| entry.kind == item.kind && entry.request_id == item.request_id)
        {
            if *existing == item {
                return false;
            }
            let mut merged = item;
            // Preserve the numeric runtime request id when a later event carries
            // a lighter payload for the same card (fanout vs runtime boundary).
            if merged
                .payload
                .get("runtime_request_id")
                .and_then(serde_json::Value::as_u64)
                .is_none()
            {
                if let Some(runtime_request_id) = existing
                    .payload
                    .get("runtime_request_id")
                    .and_then(serde_json::Value::as_u64)
                {
                    if let Some(object) = merged.payload.as_object_mut() {
                        object.insert(
                            "runtime_request_id".to_string(),
                            serde_json::Value::from(runtime_request_id),
                        );
                    }
                }
            }
            *existing = merged;
        } else {
            pending.push(item);
        }
        doc.rev = doc.rev.saturating_add(1);
        doc.interactive.revision = doc.interactive.revision.saturating_add(1);
        doc.interactive.value = InteractiveView { pending };
        let value = doc.interactive.value.clone();
        let sec_rev = doc.interactive.revision;
        let delta = self.make_delta(session_id, doc, SECTION_INTERACTIVE, sec_rev, &value);
        drop(docs);
        self.emit(delta);
        true
    }

    /// Remove a resolved pending card by approval id and/or request id.
    pub fn remove_interactive(
        &self,
        session_id: &str,
        approval_id: Option<&str>,
        request_id: Option<u64>,
    ) -> bool {
        let approval_id = approval_id.map(str::trim).filter(|id| !id.is_empty());
        if session_id.trim().is_empty() || (approval_id.is_none() && request_id.is_none()) {
            return false;
        }
        let mut docs = self.lock_docs();
        let Some(doc) = docs.get_mut(session_id) else {
            return false;
        };
        let before = doc.interactive.value.pending.len();
        let request_text = request_id.map(|id| id.to_string());
        doc.interactive.value.pending.retain(|item| {
            let matches_permission = item.kind == "permission_request"
                && (approval_id.is_some_and(|id| item.request_id == id)
                    || request_text
                        .as_deref()
                        .is_some_and(|id| item.request_id == id)
                    || request_id.is_some_and(|id| {
                        item.payload
                            .get("runtime_request_id")
                            .and_then(serde_json::Value::as_u64)
                            == Some(id)
                    }));
            let matches_input = item.kind == "user_input_request"
                && request_text
                    .as_deref()
                    .is_some_and(|id| item.request_id == id);
            !(matches_permission || matches_input)
        });
        if doc.interactive.value.pending.len() == before {
            return false;
        }
        doc.rev = doc.rev.saturating_add(1);
        doc.interactive.revision = doc.interactive.revision.saturating_add(1);
        let value = doc.interactive.value.clone();
        let sec_rev = doc.interactive.revision;
        let delta = self.make_delta(session_id, doc, SECTION_INTERACTIVE, sec_rev, &value);
        drop(docs);
        self.emit(delta);
        true
    }

    pub fn clear_interactive(&self, session_id: &str) -> bool {
        self.set_interactive(session_id, InteractiveView::default())
    }

    pub fn set_usage(&self, session_id: &str, value: serde_json::Value) -> bool {
        if session_id.trim().is_empty() {
            return false;
        }
        let mut docs = self.lock_docs();
        let doc = docs.entry(session_id.to_string()).or_default();
        if doc.usage.revision > 0 && doc.usage.value == value {
            return false;
        }
        doc.rev = doc.rev.saturating_add(1);
        doc.usage.revision = doc.usage.revision.saturating_add(1);
        doc.usage.value = value.clone();
        let sec_rev = doc.usage.revision;
        let delta = self.make_delta(session_id, doc, SECTION_USAGE, sec_rev, &value);
        drop(docs);
        self.emit(delta);
        true
    }

    /// Merge fields into the usage section (keeping unrelated fields intact).
    pub fn merge_usage(&self, session_id: &str, patch: serde_json::Value) -> bool {
        if session_id.trim().is_empty() {
            return false;
        }
        let Some(patch_object) = patch.as_object() else {
            return self.set_usage(session_id, patch);
        };
        if patch_object.is_empty() {
            return false;
        }
        let mut docs = self.lock_docs();
        let doc = docs.entry(session_id.to_string()).or_default();
        if !doc.usage.value.is_object() {
            doc.usage.value = serde_json::json!({});
        }
        let object = doc
            .usage
            .value
            .as_object_mut()
            .expect("usage value was coerced to object");
        let mut changed = false;
        for (key, value) in patch_object {
            if object.get(key) != Some(value) {
                object.insert(key.clone(), value.clone());
                changed = true;
            }
        }
        if !changed {
            return false;
        }
        doc.rev = doc.rev.saturating_add(1);
        doc.usage.revision = doc.usage.revision.saturating_add(1);
        let value = doc.usage.value.clone();
        let sec_rev = doc.usage.revision;
        let delta = self.make_delta(session_id, doc, SECTION_USAGE, sec_rev, &value);
        drop(docs);
        self.emit(delta);
        true
    }

    fn make_delta<T: Serialize>(
        &self,
        session_id: &str,
        doc: &DocState,
        section: &str,
        section_revision: u64,
        value: &T,
    ) -> SessionViewDelta {
        SessionViewDelta {
            session_id: session_id.to_string(),
            boot_id: self.boot_id.clone(),
            rev: doc.rev,
            section: section.to_string(),
            section_revision,
            value: serde_json::to_value(value).unwrap_or(serde_json::Value::Null),
        }
    }
}

pub fn global() -> &'static SessionViewAuthority {
    static GLOBAL: OnceLock<SessionViewAuthority> = OnceLock::new();
    GLOBAL.get_or_init(SessionViewAuthority::new)
}

pub fn boot_id() -> &'static str {
    global().boot_id()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn new_boot_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{}", std::process::id(), nanos)
}

/// Re-publish the durable TodoBoard for `session_id` into the shared view doc.
#[cfg(feature = "tools")]
pub fn publish_todo_snapshot(session_id: &str) {
    if session_id.trim().is_empty() {
        return;
    }
    let (items, revision) = crate::tools::todo::read_todo_snapshot(session_id);
    let view_items = items
        .into_iter()
        .map(|item| TodoViewItem {
            id: item.id,
            content: item.content,
            status: match item.status {
                crate::tools::todo::TodoStatus::Pending => "pending",
                crate::tools::todo::TodoStatus::InProgress => "in_progress",
                crate::tools::todo::TodoStatus::Completed => "completed",
            }
            .to_string(),
        })
        .collect();
    global().set_todos(
        session_id,
        TodosView {
            items: view_items,
            revision,
        },
    );
}

/// Re-publish the process-wide background task snapshot for `session_id`.
///
/// Both the TUI and the daemon share the same capability weak index, so this
/// produces identical task rows for every in-process observer.
#[cfg(feature = "tools")]
pub fn publish_tasks_snapshot(session_id: &str) {
    if session_id.trim().is_empty() {
        return;
    }
    let tasks = crate::tools::bash_runtime::active_background_tasks_for_session(session_id);
    let items = tasks
        .into_iter()
        .map(|t| TaskViewRow {
            task_id: t.task_id,
            kind: t.kind.as_str().to_string(),
            pid: t.pid,
            command: t.command,
            // Elapsed time is derived from started_at_ms on the client so a
            // passive read never bumps the section revision.
            uptime_secs: 0,
            log_path: t.log_path,
            hard_limit_secs: t.hard_limit_secs,
            started_at_ms: t.started_at_ms,
            pty: t.pty,
            input_owner: t.input_owner,
        })
        .collect();
    let pulse = crate::tools::bash_runtime::session_runtime_state(session_id).and_then(|state| {
        let coord = state.coordinator()?;
        let (remaining, step_secs) = coord.next_pulse_countdown()?;
        let remaining_ms = u64::try_from(remaining.as_millis()).unwrap_or(u64::MAX);
        Some((now_ms().saturating_add(remaining_ms), step_secs))
    });
    let configured_max_timeout_secs = crate::tools::bash::command_max_timeout_secs();
    global().set_tasks(
        session_id,
        TasksView {
            items,
            configured_max_timeout_secs,
            next_pulse_at_ms: pulse.map(|(at, _)| at),
            pulse_interval_secs: pulse.map(|(_, step)| step),
        },
    );
}

#[cfg(not(feature = "tools"))]
pub fn publish_todo_snapshot(_session_id: &str) {}

#[cfg(not(feature = "tools"))]
pub fn publish_tasks_snapshot(_session_id: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions_bump_only_on_real_changes_and_emit_deltas() {
        let auth = SessionViewAuthority::new();
        let sid = format!("view-test-{}", std::process::id());
        let mut rx = auth.subscribe();
        let todos = TodosView {
            items: vec![TodoViewItem {
                id: Some("t1".into()),
                content: "work".into(),
                status: "in_progress".into(),
            }],
            revision: 1,
        };
        assert!(auth.set_todos(&sid, todos.clone()));
        let delta = rx.try_recv().expect("delta emitted");
        assert_eq!(delta.section, SECTION_TODOS);
        assert_eq!(delta.rev, 1);
        assert_eq!(delta.section_revision, 1);
        assert!(
            !auth.set_todos(&sid, todos.clone()),
            "identical value is a no-op"
        );
        let snap = auth.snapshot(&sid);
        assert_eq!(snap.rev, 1);
        assert_eq!(snap.todos.revision, 1);
        assert_eq!(snap.todos.value, todos);

        assert!(auth.set_tasks(
            &sid,
            TasksView {
                items: vec![TaskViewRow {
                    task_id: "job-1".into(),
                    kind: "promoted_foreground".into(),
                    pid: 42,
                    command: "sleep 1".into(),
                    uptime_secs: 0,
                    log_path: String::new(),
                    hard_limit_secs: 60,
                    started_at_ms: 1234,
                    pty: false,
                    input_owner: None,
                }],
                configured_max_timeout_secs: 60,
                next_pulse_at_ms: Some(9999),
                pulse_interval_secs: Some(10),
            },
        ));
        let delta = rx.try_recv().expect("tasks delta emitted");
        assert_eq!(delta.section, SECTION_TASKS);
        assert_eq!(delta.rev, 2);
        let snap = auth.snapshot(&sid);
        assert_eq!(snap.tasks.revision, 1);
        assert_eq!(snap.tasks.value.items.len(), 1);

        // Activity timestamps alone must not bump the revision.
        let activity = ActivityView {
            running: true,
            status: "running".into(),
            started_at: Some(100),
            updated_at: 0,
        };
        assert!(auth.set_activity(&sid, activity.clone()));
        assert!(!auth.set_activity(&sid, activity));
        assert_eq!(auth.snapshot(&sid).rev, 3);
    }

    #[test]
    fn subscribe_with_snapshot_carries_boot_id_and_later_deltas() {
        let auth = SessionViewAuthority::new();
        let sid = format!("view-sub-{}", std::process::id());
        let (snap, mut rx) = auth.subscribe_with_snapshot(&sid);
        assert_eq!(snap.boot_id, auth.boot_id());
        assert_eq!(snap.config.revision, 0);
        assert!(auth.update_config(&sid, |config| {
            config.provider = "p1".into();
            config.model = "m1".into();
            config.reasoning_effort = Some("high".into());
            config.approval_mode = "build".into();
        }));
        let config_delta = rx.try_recv().expect("config delta");
        assert_eq!(config_delta.section, SECTION_CONFIG);
        assert_eq!(
            auth.snapshot(&sid).config.value.reasoning_effort.as_deref(),
            Some("high")
        );
        assert!(
            !auth.update_config(&sid, |_| {}),
            "no-op config update is silent"
        );
        assert!(auth.upsert_interactive(
            &sid,
            InteractiveItemView::permission("ap1", serde_json::json!({"tool_name":"run_command"})),
        ));
        let interactive_delta = rx.try_recv().expect("interactive delta");
        assert_eq!(interactive_delta.section, SECTION_INTERACTIVE);
        assert_eq!(auth.snapshot(&sid).interactive.value.pending.len(), 1);
        assert!(auth.remove_interactive(&sid, Some("ap1"), None));
        assert!(auth.snapshot(&sid).interactive.value.pending.is_empty());
        let removal_delta = rx.try_recv().expect("interactive removal delta");
        assert_eq!(removal_delta.section, SECTION_INTERACTIVE);
        assert!(auth.set_steers(
            &sid,
            SteersView {
                queue: vec![serde_json::json!({"id":"c1"})],
                queue_revision: 3,
                pending: vec![PendingSteerItem {
                    client_input_id: Some("c1".into()),
                    message_id: None,
                    text: "hi".into(),
                    display_text: None,
                    status: "submitted".into(),
                    created_at: 1,
                }],
            },
        ));
        let delta = rx.try_recv().expect("delta");
        assert_eq!(delta.session_id, sid);
        assert_eq!(delta.section, SECTION_STEERS);
        assert_eq!(delta.boot_id, auth.boot_id());
    }
}
