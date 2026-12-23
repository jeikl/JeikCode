//! 提供商账号与模型的近期活跃 / 添加时间追踪与排序辅助。
//!
//! 将活跃时间与添加时间独立存储在 `$JEIKCODE_HOME/provider-activity.json`
//! （权限 `0o600`），避免对话或切换模型频繁改写人类可编辑的 `config.toml`。

use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

const ACTIVITY_FILE_NAME: &str = "provider-activity.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ActivityRecord {
    #[serde(default)]
    pub last_used_at: i64,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct ProviderActivityState {
    #[serde(default)]
    pub accounts: HashMap<String, ActivityRecord>,
    #[serde(default)]
    pub models: HashMap<String, ActivityRecord>,
}

#[derive(Default)]
struct CachedStore {
    state: ProviderActivityState,
}

static ACTIVITY_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedStore>>> = OnceLock::new();

fn cache_map() -> &'static Mutex<HashMap<PathBuf, CachedStore>> {
    ACTIVITY_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn activity_path() -> PathBuf {
    jeikcode_config::config::Config::config_dir().join(ACTIVITY_FILE_NAME)
}

fn telemetry_db_path() -> PathBuf {
    jeikcode_config::config::Config::config_dir()
        .join("data")
        .join("telemetry.db")
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
        .max(1)
}

fn next_monotonic_ts(state: &ProviderActivityState) -> i64 {
    let mut max_seen = 0i64;
    for entry in state.accounts.values().chain(state.models.values()) {
        max_seen = max_seen.max(entry.last_used_at).max(entry.created_at);
    }
    wall_now_ms().max(max_seen.saturating_add(1))
}

fn load_from_disk(path: &Path) -> ProviderActivityState {
    if let Ok(db) = jeikcode_capabilities::session::TelemetryDb::open_shared(telemetry_db_path()) {
        let initialized = db.get_meta_value("provider_activity_initialized").is_some();
        let rows = db.read_all_provider_activity();
        if initialized || !rows.is_empty() {
            let mut state = ProviderActivityState::default();
            for row in rows {
                let rec = ActivityRecord {
                    last_used_at: row.last_used_at,
                    created_at: row.created_at,
                };
                if row.entity_kind == "account" {
                    state.accounts.insert(row.entity_id, rec);
                } else if row.entity_kind == "model" {
                    state.models.insert(row.entity_id, rec);
                }
            }
            return state;
        }
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return ProviderActivityState::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn with_store<R>(f: impl FnOnce(&mut CachedStore) -> R) -> R {
    let path = activity_path();
    let mut map = cache_map().lock().unwrap_or_else(|e| e.into_inner());
    let store = map.entry(path.clone()).or_insert_with(|| CachedStore {
        state: load_from_disk(&path),
    });
    f(store)
}

fn db_handle() -> Option<std::sync::Arc<jeikcode_capabilities::session::TelemetryDb>> {
    let db = jeikcode_capabilities::session::TelemetryDb::open_shared(telemetry_db_path()).ok()?;
    db.set_meta_value("provider_activity_initialized", "1");
    Some(db)
}

/// 读取当前 `$JEIKCODE_HOME/data/telemetry.db`（兼容回退旧 `provider-activity.json`）的活跃与创建快照。
pub(crate) fn snapshot() -> ProviderActivityState {
    with_store(|store| store.state.clone())
}

/// 记录新增提供商账号的创建时间。
pub(crate) fn record_account_created(account_id: &str) {
    let clean = account_id.trim();
    if clean.is_empty() {
        return;
    }
    let updated = with_store(|store| {
        let ts = next_monotonic_ts(&store.state);
        let entry = store.state.accounts.entry(clean.to_string()).or_default();
        if entry.created_at <= 0 {
            entry.created_at = ts;
        }
        *entry
    });
    if let Some(db) = db_handle() {
        db.upsert_provider_activity("account", clean, updated.last_used_at, updated.created_at);
    }
}

/// 记录新增模型的创建时间，并在所属账号尚未记录创建时间时补齐账号创建时间。
pub(crate) fn record_model_created(account_id: Option<&str>, model_id: &str) {
    let clean_model = model_id.trim();
    if clean_model.is_empty() {
        return;
    }
    let clean_acc = account_id.map(str::trim).filter(|s| !s.is_empty());
    let (m_rec, a_rec) = with_store(|store| {
        let ts = next_monotonic_ts(&store.state);
        let m_entry = store
            .state
            .models
            .entry(clean_model.to_string())
            .or_default();
        m_entry.created_at = ts;
        let m_copy = *m_entry;
        let a_copy = clean_acc.map(|acc| {
            let a_entry = store.state.accounts.entry(acc.to_string()).or_default();
            if a_entry.created_at < ts {
                a_entry.created_at = ts;
            }
            *a_entry
        });
        (m_copy, a_copy)
    });
    if let Some(db) = db_handle() {
        db.upsert_provider_activity("model", clean_model, m_rec.last_used_at, m_rec.created_at);
        if let (Some(acc), Some(a_rec)) = (clean_acc, a_rec) {
            db.upsert_provider_activity("account", acc, a_rec.last_used_at, a_rec.created_at);
        }
    }
}

/// 记录模型与其所属提供商的最近活跃时间。
pub(crate) fn record_model_used(account_id: Option<&str>, model_id: &str) {
    let clean_model = model_id.trim();
    if clean_model.is_empty() {
        return;
    }
    let clean_acc = account_id.map(str::trim).filter(|s| !s.is_empty());
    let (m_rec, a_rec) = with_store(|store| {
        let ts = next_monotonic_ts(&store.state);
        let m_entry = store
            .state
            .models
            .entry(clean_model.to_string())
            .or_default();
        m_entry.last_used_at = ts;
        let m_copy = *m_entry;
        let a_copy = clean_acc.map(|acc| {
            let a_entry = store.state.accounts.entry(acc.to_string()).or_default();
            a_entry.last_used_at = ts;
            *a_entry
        });
        (m_copy, a_copy)
    });
    if let Some(db) = db_handle() {
        db.upsert_provider_activity("model", clean_model, m_rec.last_used_at, m_rec.created_at);
        if let (Some(acc), Some(a_rec)) = (clean_acc, a_rec) {
            db.upsert_provider_activity("account", acc, a_rec.last_used_at, a_rec.created_at);
        }
    }
}

/// 模型重命名或迁移到新账号时迁移活跃时间记录。
pub(crate) fn rename_model(old_id: &str, new_id: &str, account_id: Option<&str>) {
    let clean_acc = account_id.map(str::trim).filter(|s| !s.is_empty());
    let a_created = with_store(|store| {
        if let Some(entry) = store.state.models.remove(old_id) {
            store.state.models.insert(new_id.to_string(), entry);
        } else {
            let ts = next_monotonic_ts(&store.state);
            store
                .state
                .models
                .entry(new_id.to_string())
                .or_insert(ActivityRecord {
                    last_used_at: 0,
                    created_at: ts,
                });
        }
        clean_acc.and_then(|acc| {
            let needs_created = store
                .state
                .accounts
                .get(acc)
                .map(|e| e.created_at <= 0)
                .unwrap_or(true);
            if needs_created {
                let ts = next_monotonic_ts(&store.state);
                let a_entry = store.state.accounts.entry(acc.to_string()).or_default();
                a_entry.created_at = ts;
                Some(*a_entry)
            } else {
                None
            }
        })
    });
    if let Some(db) = db_handle() {
        db.rename_provider_activity("model", old_id, new_id);
        if let (Some(acc), Some(a_rec)) = (clean_acc, a_created) {
            db.upsert_provider_activity("account", acc, a_rec.last_used_at, a_rec.created_at);
        }
    }
}

/// 提供商重命名时迁移活跃与创建时间记录。
pub(crate) fn rename_account(old_id: &str, new_id: &str) {
    with_store(|store| {
        if let Some(entry) = store.state.accounts.remove(old_id) {
            store.state.accounts.insert(new_id.to_string(), entry);
        }
    });
    if let Some(db) = db_handle() {
        db.rename_provider_activity("account", old_id, new_id);
    }
}

/// 模型删除后清理残留记录。
pub(crate) fn remove_model(model_id: &str) {
    with_store(|store| {
        store.state.models.remove(model_id);
    });
    if let Some(db) = db_handle() {
        db.remove_provider_activity("model", model_id);
    }
}

/// 提供商删除后清理残留记录。
pub(crate) fn remove_account(account_id: &str) {
    with_store(|store| {
        store.state.accounts.remove(account_id);
    });
    if let Some(db) = db_handle() {
        db.remove_provider_activity("account", account_id);
    }
}

/// 提取单个模型的 `(last_used_at, created_at)`。
pub(crate) fn model_times(
    state: &ProviderActivityState,
    model_id: &str,
) -> (Option<i64>, Option<i64>) {
    let rec = state.models.get(model_id).copied().unwrap_or_default();
    (
        (rec.last_used_at > 0).then_some(rec.last_used_at),
        (rec.created_at > 0).then_some(rec.created_at),
    )
}

/// 聚合账号及其名下所有模型的 `(last_used_at, created_at)`。
pub(crate) fn effective_account_times(
    state: &ProviderActivityState,
    account_id: &str,
    model_ids: &[&str],
) -> (Option<i64>, Option<i64>) {
    let acc_rec = state.accounts.get(account_id).copied().unwrap_or_default();
    let mut max_used = acc_rec.last_used_at;
    let mut max_created = acc_rec.created_at;
    for model_id in model_ids {
        if let Some(m) = state.models.get(*model_id) {
            max_used = max_used.max(m.last_used_at);
            max_created = max_created.max(m.created_at);
        }
    }
    (
        (max_used > 0).then_some(max_used),
        (max_created > 0).then_some(max_created),
    )
}

/// 统一比较键：选中项优先 → 最近活跃降序 → 最近添加降序 → 名称字典序。
pub(crate) fn compare_activity_order(
    a_selected: bool,
    a_used: Option<i64>,
    a_created: Option<i64>,
    a_label: &str,
    b_selected: bool,
    b_used: Option<i64>,
    b_created: Option<i64>,
    b_label: &str,
) -> std::cmp::Ordering {
    b_selected
        .cmp(&a_selected)
        .then_with(|| b_used.unwrap_or(0).cmp(&a_used.unwrap_or(0)))
        .then_with(|| b_created.unwrap_or(0).cmp(&a_created.unwrap_or(0)))
        .then_with(|| a_label.cmp(b_label))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    #[test]
    #[serial]
    fn activity_sorting_prefers_selected_then_recent_used_then_recent_created() {
        let _home = crate::tests::ScopedChatHome::new();
        record_account_created("acc_old_created");
        record_account_created("acc_new_created");
        record_account_created("acc_active");
        record_account_created("acc_selected");

        // 让 acc_active 成为最近活跃（但不设 selected），应排在 acc_selected 之后、仅创建过的之前
        record_model_created(Some("acc_new_created"), "acc_new_created/m1");
        record_model_used(Some("acc_active"), "acc_active/m1");

        let state = snapshot();
        let (active_used, active_created) =
            effective_account_times(&state, "acc_active", &["acc_active/m1"]);
        let (new_used, new_created) =
            effective_account_times(&state, "acc_new_created", &["acc_new_created/m1"]);
        let (old_used, old_created) = effective_account_times(&state, "acc_old_created", &[]);
        let (sel_used, sel_created) = effective_account_times(&state, "acc_selected", &[]);

        let mut rows = vec![
            ("acc_old_created", false, old_used, old_created),
            ("acc_new_created", false, new_used, new_created),
            ("acc_active", false, active_used, active_created),
            ("acc_selected", true, sel_used, sel_created),
        ];
        rows.sort_by(|a, b| compare_activity_order(a.1, a.2, a.3, a.0, b.1, b.2, b.3, b.0));
        let ordered: Vec<&str> = rows.into_iter().map(|r| r.0).collect();
        assert_eq!(
            ordered,
            vec![
                "acc_selected",
                "acc_active",
                "acc_new_created",
                "acc_old_created"
            ]
        );
    }
}
