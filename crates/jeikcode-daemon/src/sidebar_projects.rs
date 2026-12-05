//! Sidebar project visibility shared by every web client and desktop instance.
//!
//! Hiding a project only takes it off the list. Session files stay on disk.
//! A directory the catalog does not know yet (no session written) is pinned so
//! the row still appears. A hidden project whose agent is still in a turn is
//! put back on the next read, so every observer sees it without a local-only
//! `localStorage` flag.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use axum::extract::Json;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};

use crate::{hash_path, json_error, normalize_dir_arg, normalize_working_dir_case};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PinnedProject {
    pub hash: String,
    pub name: String,
    pub working_dir: String,
    #[serde(default)]
    pub session_count: usize,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub last_updated: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct SidebarFile {
    #[serde(default)]
    hidden: BTreeSet<String>,
    #[serde(default)]
    pinned: Vec<PinnedProject>,
    /// 独立置顶的项目表：key 为 project_hash，value 为置顶时间戳（ms）。
    #[serde(default)]
    pinned_projects: BTreeMap<String, u64>,
    /// 独立置顶的会话表：key 为 session_id，value 为置顶时间戳（ms）。
    #[serde(default)]
    pinned_sessions: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SidebarView {
    pub hidden: Vec<String>,
    pub pinned: Vec<PinnedProject>,
    #[serde(default)]
    pub pinned_projects: BTreeMap<String, u64>,
    #[serde(default)]
    pub pinned_sessions: BTreeMap<String, u64>,
}

fn state_path() -> PathBuf {
    let root = jeikcode_capabilities::session::SessionManager::sessions_root();
    root.parent()
        .map(|dir| dir.join("sidebar-projects.json"))
        .unwrap_or_else(|| PathBuf::from("sidebar-projects.json"))
}

fn parse_pin_map(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> BTreeMap<String, u64> {
    obj.get(key)
        .and_then(serde_json::Value::as_object)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|(k, v)| {
                    let trimmed = k.trim();
                    if trimmed.is_empty() {
                        return None;
                    }
                    v.as_u64()
                        .filter(|&ts| ts > 0)
                        .map(|ts| (trimmed.to_string(), ts))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn load_from_path(path: &Path) -> SidebarFile {
    let Ok(text) = std::fs::read_to_string(path) else {
        return SidebarFile::default();
    };
    // Field/item-wise read: one invalid pin or a schema-drifted entry must not
    // discard the user's other hidden/pinned projects (the next save would then
    // overwrite the file with an empty state).
    let Ok(root) = serde_json::from_str::<serde_json::Value>(&text) else {
        return SidebarFile::default();
    };
    let Some(obj) = root.as_object() else {
        return SidebarFile::default();
    };
    let hidden = obj
        .get("hidden")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let pinned = obj
        .get("pinned")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let mut p = serde_json::from_value::<PinnedProject>(item.clone()).ok()?;
                    // 清理旧版本缓存于 sidebar-projects.json 中的 `\\?\` 扩展前缀。
                    p.working_dir = jeikcode_capabilities::pathnorm::strip_verbatim(&p.working_dir)
                        .into_owned();
                    Some(p)
                })
                .collect()
        })
        .unwrap_or_default();
    let pinned_projects = parse_pin_map(obj, "pinned_projects");
    let pinned_sessions = parse_pin_map(obj, "pinned_sessions");
    SidebarFile {
        hidden,
        pinned,
        pinned_projects,
        pinned_sessions,
    }
}

fn load() -> SidebarFile {
    load_from_path(&state_path())
}

fn save_to_path(path: &Path, state: &SidebarFile) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(body) = serde_json::to_vec_pretty(state) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn save(state: &SidebarFile) {
    save_to_path(&state_path(), state);
}

fn lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|err| err.into_inner())
}

fn with_state<T>(mutate: impl FnOnce(&mut SidebarFile) -> T) -> T {
    let _guard = lock();
    let mut state = load();
    let out = mutate(&mut state);
    save(&state);
    out
}

fn view_of(state: &SidebarFile) -> SidebarView {
    SidebarView {
        hidden: state.hidden.iter().cloned().collect(),
        pinned: state.pinned.clone(),
        pinned_projects: state.pinned_projects.clone(),
        pinned_sessions: state.pinned_sessions.clone(),
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn next_pin_timestamp(existing: &BTreeMap<String, u64>) -> u64 {
    let max_existing = existing.values().copied().max().unwrap_or(0);
    now_millis().max(max_existing.saturating_add(1)).max(1)
}

fn apply_pin_entry(map: &mut BTreeMap<String, u64>, key: &str, pinned: bool) -> bool {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return false;
    }
    if pinned {
        if map.contains_key(trimmed) {
            return false;
        }
        let ts = next_pin_timestamp(map);
        map.insert(trimmed.to_string(), ts);
        true
    } else {
        map.remove(trimmed).is_some()
    }
}

fn publish_view(view: &SidebarView) {
    crate::publish_global(crate::GlobalWireEvent::SidebarProjects {
        hidden: view.hidden.clone(),
        pinned: view.pinned.clone(),
        pinned_projects: view.pinned_projects.clone(),
        pinned_sessions: view.pinned_sessions.clone(),
    });
}

/// Canonical directory identity used for both the pin and the session bucket.
pub fn prepare_project_dir(raw: &str) -> Result<PathBuf, String> {
    let expanded = normalize_dir_arg(raw.trim());
    let canon = jeikcode_capabilities::pathnorm::canonicalize(&expanded)
        .unwrap_or_else(|_| jeikcode_capabilities::pathnorm::strip_verbatim_path(&expanded));
    let canon = normalize_working_dir_case(canon);
    if !canon.is_dir() {
        return Err(format!("not a directory: {}", canon.display()));
    }
    Ok(canon)
}

fn pin_dir(state: &mut SidebarFile, dir: &std::path::Path) -> PinnedProject {
    let clean_dir = jeikcode_capabilities::pathnorm::strip_verbatim_path(dir);
    let hash = hash_path(&clean_dir);
    let name = clean_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| clean_dir.to_string_lossy().into_owned());
    let now = now_secs();
    state.hidden.remove(&hash);
    crate::git_adapter::restore_binding_for_project(&hash);
    if let Some(existing) = state.pinned.iter_mut().find(|p| p.hash == hash) {
        existing.working_dir = clean_dir.to_string_lossy().into_owned();
        existing.name = name;
        existing.last_updated = now;
        return existing.clone();
    }
    let pinned = PinnedProject {
        hash,
        name,
        working_dir: clean_dir.to_string_lossy().into_owned(),
        session_count: 0,
        created_at: now,
        last_updated: now,
    };
    state.pinned.push(pinned.clone());
    pinned
}

/// Drop hidden flags for projects whose agent is still in a turn.
fn reveal_live_locked(state: &mut SidebarFile) -> bool {
    if state.hidden.is_empty() {
        return false;
    }
    let mut live_hashes = BTreeSet::new();
    for entry in
        jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global().list_all()
    {
        if entry.activity.is_live_turn() {
            live_hashes.insert(hash_path(&entry.working_dir));
        }
    }
    if crate::native_live::live_running_session_id().is_some() {
        if let Ok(binding) = crate::native_live::binding() {
            live_hashes.insert(hash_path(&binding.working_dir));
        }
    }
    let before = state.hidden.len();
    state.hidden.retain(|hash| !live_hashes.contains(hash));
    state.hidden.len() != before
}

pub fn snapshot() -> SidebarView {
    let _guard = lock();
    let mut state = load();
    let changed = reveal_live_locked(&mut state);
    if changed {
        save(&state);
    }
    let view = view_of(&state);
    drop(_guard);
    if changed {
        publish_view(&view);
    }
    view
}

pub fn hide_hash(hash: &str) -> SidebarView {
    let hash = hash.trim().to_string();
    if !hash.is_empty() {
        crate::git_adapter::disable_binding_for_project(&hash);
    }
    with_state(|state| {
        if !hash.is_empty() {
            state.hidden.insert(hash);
        }
        view_of(state)
    })
}

pub fn reveal_hash(hash: &str) -> SidebarView {
    let hash = hash.trim().to_string();
    if !hash.is_empty() {
        crate::git_adapter::restore_binding_for_project(&hash);
    }
    with_state(|state| {
        if !hash.is_empty() {
            state.hidden.remove(&hash);
        }
        view_of(state)
    })
}

pub fn pin_project_hash(hash: &str, pinned: bool) -> SidebarView {
    with_state(|state| {
        apply_pin_entry(&mut state.pinned_projects, hash, pinned);
        view_of(state)
    })
}

pub fn pin_session_id(session_id: &str, pinned: bool) -> SidebarView {
    with_state(|state| {
        apply_pin_entry(&mut state.pinned_sessions, session_id, pinned);
        view_of(state)
    })
}

/// 删除会话时同步清理其独立的置顶标记，避免 sidebar-projects.json 残留孤儿记录。
pub fn remove_pinned_session(session_id: &str) {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        return;
    }
    let view = with_state(|state| {
        if state.pinned_sessions.remove(trimmed).is_some() {
            Some(view_of(state))
        } else {
            None
        }
    });
    if let Some(view) = view {
        publish_view(&view);
    }
}

/// 判断指定会话当前是否处于置顶状态（用于“移动至”等操作迁移置顶状态）。
pub fn is_session_pinned(session_id: &str) -> bool {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        return false;
    }
    let _guard = lock();
    load().pinned_sessions.contains_key(trimmed)
}

/// 更新会话置顶状态并向全部已连接客户端广播最新侧栏视图。
pub fn set_session_pinned_and_publish(session_id: &str, pinned: bool) {
    let view = pin_session_id(session_id, pinned);
    publish_view(&view);
}

pub fn show_path(raw: &str) -> Result<PinnedProject, String> {
    let dir = prepare_project_dir(raw)?;
    Ok(with_state(|state| pin_dir(state, &dir)))
}

fn show_path_with_view(raw: &str) -> Result<(PinnedProject, SidebarView), String> {
    let dir = prepare_project_dir(raw)?;
    Ok(with_state(|state| {
        let pinned = pin_dir(state, &dir);
        let view = view_of(state);
        (pinned, view)
    }))
}

pub async fn get_sidebar_projects() -> impl IntoResponse {
    let view = tokio::task::spawn_blocking(snapshot)
        .await
        .unwrap_or_default();
    Json(view)
}

#[derive(Deserialize)]
pub struct HideBody {
    pub hash: String,
}

pub async fn hide_sidebar_project(Json(body): Json<HideBody>) -> impl IntoResponse {
    let view = tokio::task::spawn_blocking(move || hide_hash(&body.hash))
        .await
        .unwrap_or_default();
    publish_view(&view);
    Json(view)
}

#[derive(Deserialize)]
pub struct ShowBody {
    pub path: String,
}

pub async fn show_sidebar_project(Json(body): Json<ShowBody>) -> impl IntoResponse {
    match tokio::task::spawn_blocking(move || show_path_with_view(&body.path)).await {
        Ok(Ok((pinned, view))) => {
            publish_view(&view);
            Json(pinned).into_response()
        }
        Ok(Err(message)) => json_error(StatusCode::BAD_REQUEST, message).into_response(),
        Err(_) => {
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "sidebar show failed").into_response()
        }
    }
}

#[derive(Deserialize)]
pub struct RevealBody {
    pub hash: String,
}

pub async fn reveal_sidebar_project(Json(body): Json<RevealBody>) -> impl IntoResponse {
    let view = tokio::task::spawn_blocking(move || reveal_hash(&body.hash))
        .await
        .unwrap_or_default();
    publish_view(&view);
    Json(view)
}

#[derive(Deserialize)]
pub struct PinProjectBody {
    pub hash: String,
    pub pinned: bool,
}

pub async fn pin_sidebar_project(Json(body): Json<PinProjectBody>) -> impl IntoResponse {
    if body.hash.trim().is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "project hash is required").into_response();
    }
    let view = tokio::task::spawn_blocking(move || pin_project_hash(&body.hash, body.pinned))
        .await
        .unwrap_or_default();
    publish_view(&view);
    Json(view).into_response()
}

#[derive(Deserialize)]
pub struct PinSessionBody {
    pub session_id: String,
    pub pinned: bool,
}

pub async fn pin_sidebar_session(Json(body): Json<PinSessionBody>) -> impl IntoResponse {
    if body.session_id.trim().is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "session_id is required").into_response();
    }
    let view = tokio::task::spawn_blocking(move || pin_session_id(&body.session_id, body.pinned))
        .await
        .unwrap_or_default();
    publish_view(&view);
    Json(view).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hide_and_reveal_round_trip() {
        let hash = format!("sidebar-test-{}", std::process::id());
        let hidden = hide_hash(&hash);
        assert!(hidden.hidden.iter().any(|h| h == &hash));
        let shown = reveal_hash(&hash);
        assert!(shown.hidden.iter().all(|h| h != &hash));
    }

    #[test]
    fn show_path_unhides_and_strips_verbatim_prefix() {
        let dir = std::env::temp_dir();
        let pinned = show_path(dir.to_string_lossy().as_ref()).expect("temp dir");
        assert!(!pinned.hash.is_empty());
        assert!(!pinned.working_dir.contains(r"\\?\"));
        assert!(!pinned.working_dir.contains("//?/"));
        assert!(!pinned.working_dir.contains("/?/"));
        hide_hash(&pinned.hash);
        #[cfg(windows)]
        {
            let raw = format!(r"\\?\{}", dir.display());
            let again = show_path(&raw).expect("verbatim temp dir");
            assert_eq!(again.hash, pinned.hash);
        }
        #[cfg(not(windows))]
        {
            let again = show_path(dir.to_string_lossy().as_ref()).expect("temp dir");
            assert_eq!(again.hash, pinned.hash);
        }
        let view = snapshot();
        assert!(view.hidden.iter().all(|h| h != &pinned.hash));
    }

    #[test]
    fn independent_project_and_session_pins_persist_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sidebar-projects.json");

        let mut state = SidebarFile::default();
        assert!(apply_pin_entry(&mut state.pinned_projects, "proj-a", true));
        assert!(apply_pin_entry(&mut state.pinned_projects, "proj-b", true));
        // 幂等重复置顶不应破坏原时间戳。
        let ts_a = state.pinned_projects["proj-a"];
        assert!(!apply_pin_entry(&mut state.pinned_projects, "proj-a", true));
        assert_eq!(state.pinned_projects["proj-a"], ts_a);
        assert!(state.pinned_projects["proj-b"] > state.pinned_projects["proj-a"]);

        // 会话置顶完全独立于项目置顶。
        assert!(apply_pin_entry(&mut state.pinned_sessions, "sess-1", true));
        assert!(apply_pin_entry(&mut state.pinned_sessions, "sess-2", true));
        assert!(state.pinned_sessions["sess-2"] > state.pinned_sessions["sess-1"]);

        save_to_path(&file, &state);
        let reloaded = load_from_path(&file);
        assert_eq!(reloaded.pinned_projects, state.pinned_projects);
        assert_eq!(reloaded.pinned_sessions, state.pinned_sessions);

        // 取消项目置顶不影响会话置顶；取消会话置顶不影响项目置顶。
        let mut next = reloaded;
        assert!(apply_pin_entry(&mut next.pinned_projects, "proj-a", false));
        assert!(!next.pinned_projects.contains_key("proj-a"));
        assert!(next.pinned_projects.contains_key("proj-b"));
        assert!(next.pinned_sessions.contains_key("sess-1"));
        assert!(apply_pin_entry(&mut next.pinned_sessions, "sess-1", false));
        assert!(!next.pinned_sessions.contains_key("sess-1"));
        assert!(next.pinned_projects.contains_key("proj-b"));
    }

    #[test]
    fn load_from_path_tolerates_legacy_files_and_bad_pin_entries() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sidebar-projects.json");
        std::fs::write(
            &file,
            r#"{
              "hidden": ["h1"],
              "pinned": [],
              "pinned_projects": { "proj-ok": 12345, "proj-zero": 0, "": 999, "proj-str": "bad" },
              "pinned_sessions": { "sess-ok": 67890 }
            }"#,
        )
        .unwrap();
        let loaded = load_from_path(&file);
        assert_eq!(loaded.hidden.into_iter().collect::<Vec<_>>(), vec!["h1"]);
        assert_eq!(loaded.pinned_projects.len(), 1);
        assert_eq!(loaded.pinned_projects.get("proj-ok"), Some(&12345));
        assert_eq!(loaded.pinned_sessions.get("sess-ok"), Some(&67890));
    }
}
