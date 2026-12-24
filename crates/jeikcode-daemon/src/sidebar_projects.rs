//! Sidebar project visibility shared by every web client and desktop instance.
//!
//! Hiding a project only takes it off the list. Session files stay on disk.
//! A directory the catalog does not know yet (no session written) is pinned so
//! the row still appears. A hidden project whose agent is still in a turn is
//! put back on the next read, so every observer sees it without a local-only
//! `localStorage` flag.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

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
    /// 未置顶项目的固定槽位索引：key 为 project_hash，value 为未置顶区索引（蓝色固定态）。
    #[serde(default)]
    locked_projects: BTreeMap<String, usize>,
    /// 未置顶会话的固定槽位索引：key 为 session_id，value 为所属未置顶区索引（蓝色固定态）。
    #[serde(default)]
    locked_sessions: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SidebarView {
    pub hidden: Vec<String>,
    pub pinned: Vec<PinnedProject>,
    #[serde(default)]
    pub pinned_projects: BTreeMap<String, u64>,
    #[serde(default)]
    pub pinned_sessions: BTreeMap<String, u64>,
    #[serde(default)]
    pub locked_projects: BTreeMap<String, usize>,
    #[serde(default)]
    pub locked_sessions: BTreeMap<String, usize>,
}

fn state_path() -> PathBuf {
    jeikcode_config::Config::config_dir().join("sidebar-projects.json")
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

fn parse_lock_map(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> BTreeMap<String, usize> {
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
                        .and_then(|n| usize::try_from(n).ok())
                        .map(|slot| (trimmed.to_string(), slot))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn load_from_path_checked(path: &Path) -> std::io::Result<SidebarFile> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SidebarFile::default());
        }
        Err(err) => return Err(err),
    };
    // Field/item-wise read: one invalid pin or a schema-drifted entry must not
    // discard the user's other hidden/pinned projects (the next save would then
    // overwrite the file with an empty state).
    let root = serde_json::from_str::<serde_json::Value>(&text)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let obj = root.as_object().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "sidebar state root is not a JSON object",
        )
    })?;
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
    let locked_projects = parse_lock_map(obj, "locked_projects");
    let locked_sessions = parse_lock_map(obj, "locked_sessions");
    Ok(SidebarFile {
        hidden,
        pinned,
        pinned_projects,
        pinned_sessions,
        locked_projects,
        locked_sessions,
    })
}

#[cfg(test)]
fn load_from_path(path: &Path) -> SidebarFile {
    match load_from_path_checked(path) {
        Ok(state) => state,
        Err(err) => {
            tracing::warn!(path = %path.display(), %err, "failed to load sidebar state");
            SidebarFile::default()
        }
    }
}

fn load_checked_for_path(path: &Path) -> Result<SidebarFile, String> {
    if path == state_path() {
        if let Some(home) = path.parent() {
            match jeikcode_capabilities::session::sqlite_kv_get_for_home(
                home, "sidebar", "projects",
            ) {
                Some(Ok(Some(raw))) => {
                    return serde_json::from_str::<SidebarFile>(&raw)
                        .map_err(|err| format!("parse sidebar kv_state: {err}"));
                }
                Some(Err(err)) => {
                    return Err(format!("read sidebar kv_state: {err}"));
                }
                Some(Ok(None)) | None => {}
            }
        }
    }
    load_from_path_checked(path).map_err(|err| err.to_string())
}

fn load() -> SidebarFile {
    let path = state_path();
    match load_checked_for_path(&path) {
        Ok(state) => state,
        Err(err) => {
            tracing::warn!(path = %path.display(), %err, "failed to load sidebar state");
            SidebarFile::default()
        }
    }
}

fn save_to_path(path: &Path, state: &SidebarFile) {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    if let Some(dir) = path.parent() {
        if let Err(err) = std::fs::create_dir_all(dir) {
            tracing::warn!(path = %dir.display(), %err, "failed to create sidebar state dir");
            return;
        }
    }
    let body = match serde_json::to_vec_pretty(state) {
        Ok(body) => body,
        Err(err) => {
            tracing::warn!(path = %path.display(), %err, "failed to serialize sidebar state");
            return;
        }
    };
    if path == state_path() {
        if let (Some(home), Ok(text)) = (path.parent(), std::str::from_utf8(&body)) {
            if let Some(res) = jeikcode_capabilities::session::sqlite_kv_set_for_home(
                home, "sidebar", "projects", text,
            ) {
                if let Err(err) = res {
                    tracing::warn!(%err, "failed to persist sidebar state to kv_state");
                }
                return;
            }
        }
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(
        ".sidebar-projects.{}.{seq}.tmp",
        std::process::id()
    ));
    let write_res = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&body)?;
        file.sync_all()
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        tracing::warn!(path = %path.display(), %err, "failed to write sidebar state temp file");
        return;
    }
    #[cfg(windows)]
    let rename_res = match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            let _ = std::fs::remove_file(path);
            std::fs::rename(&tmp, path)
        }
    };
    #[cfg(not(windows))]
    let rename_res = std::fs::rename(&tmp, path);
    if let Err(err) = rename_res {
        let _ = std::fs::remove_file(&tmp);
        tracing::warn!(path = %path.display(), %err, "failed to commit sidebar state file");
    }
}

fn lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|err| err.into_inner())
}

pub(crate) fn sidebar_file_path() -> PathBuf {
    state_path()
}

fn with_state_in_path<T>(path: &Path, mutate: impl FnOnce(&mut SidebarFile) -> T) -> T {
    let _guard = lock();
    // 瞬态读/解析失败时严禁将空默认值写回覆盖原有置顶与隐藏配置。
    let mut state = match load_checked_for_path(path) {
        Ok(state) => state,
        Err(err) => {
            tracing::warn!(
                path = %path.display(),
                %err,
                "refusing to overwrite sidebar state after read/parse failure"
            );
            let mut fallback = SidebarFile::default();
            return mutate(&mut fallback);
        }
    };
    let out = mutate(&mut state);
    save_to_path(path, &state);
    out
}

fn with_state<T>(mutate: impl FnOnce(&mut SidebarFile) -> T) -> T {
    with_state_in_path(&state_path(), mutate)
}

fn view_of(state: &SidebarFile) -> SidebarView {
    SidebarView {
        hidden: state.hidden.iter().cloned().collect(),
        pinned: state.pinned.clone(),
        pinned_projects: state.pinned_projects.clone(),
        pinned_sessions: state.pinned_sessions.clone(),
        locked_projects: state.locked_projects.clone(),
        locked_sessions: state.locked_sessions.clone(),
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

pub(crate) fn publish_view(view: &SidebarView) {
    crate::publish_global(crate::GlobalWireEvent::SidebarProjects {
        hidden: view.hidden.clone(),
        pinned: view.pinned.clone(),
        pinned_projects: view.pinned_projects.clone(),
        pinned_sessions: view.pinned_sessions.clone(),
        locked_projects: view.locked_projects.clone(),
        locked_sessions: view.locked_sessions.clone(),
    });
}

fn in_flight_purges() -> &'static Mutex<BTreeSet<String>> {
    static SET: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(BTreeSet::new()))
}

pub(crate) struct PurgeFlightGuard {
    hash: String,
}

impl Drop for PurgeFlightGuard {
    fn drop(&mut self) {
        let mut guard = in_flight_purges().lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(&self.hash);
    }
}

pub(crate) fn mark_project_purging(hash: &str) -> PurgeFlightGuard {
    let trimmed = hash.trim().to_string();
    if !trimmed.is_empty() {
        let mut guard = in_flight_purges().lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(trimmed.clone());
    }
    PurgeFlightGuard { hash: trimmed }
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
    let purging = in_flight_purges()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let before = state.hidden.len();
    state
        .hidden
        .retain(|hash| purging.contains(hash) || !live_hashes.contains(hash));
    state.hidden.len() != before
}

fn snapshot_in(path: &Path) -> SidebarView {
    let _guard = lock();
    let (mut state, writable) = match load_checked_for_path(path) {
        Ok(state) => (state, true),
        Err(err) => {
            tracing::warn!(
                path = %path.display(),
                %err,
                "skipping sidebar reveal write-back after read/parse failure"
            );
            (SidebarFile::default(), false)
        }
    };
    let changed = reveal_live_locked(&mut state);
    if changed && writable {
        save_to_path(path, &state);
    }
    let view = view_of(&state);
    drop(_guard);
    if changed && writable {
        publish_view(&view);
    }
    view
}

pub fn snapshot() -> SidebarView {
    snapshot_in(&state_path())
}

fn hide_hash_in(path: &Path, hash: &str) -> SidebarView {
    let hash = hash.trim().to_string();
    if !hash.is_empty() {
        crate::git_adapter::disable_binding_for_project(&hash);
    }
    with_state_in_path(path, |state| {
        if !hash.is_empty() {
            state.hidden.insert(hash);
        }
        view_of(state)
    })
}

pub fn hide_hash(hash: &str) -> SidebarView {
    hide_hash_in(&state_path(), hash)
}

fn reveal_hash_in(path: &Path, hash: &str) -> SidebarView {
    let hash = hash.trim().to_string();
    if !hash.is_empty() {
        crate::git_adapter::restore_binding_for_project(&hash);
    }
    with_state_in_path(path, |state| {
        if !hash.is_empty() {
            state.hidden.remove(&hash);
        }
        view_of(state)
    })
}

pub fn reveal_hash(hash: &str) -> SidebarView {
    reveal_hash_in(&state_path(), hash)
}

fn pin_project_hash_in(path: &Path, hash: &str, pinned: bool) -> SidebarView {
    with_state_in_path(path, |state| {
        apply_pin_entry(&mut state.pinned_projects, hash, pinned);
        if pinned {
            state.locked_projects.remove(hash.trim());
        }
        view_of(state)
    })
}

fn pin_session_id_in(path: &Path, session_id: &str, pinned: bool) -> SidebarView {
    with_state_in_path(path, |state| {
        apply_pin_entry(&mut state.pinned_sessions, session_id, pinned);
        if pinned {
            state.locked_sessions.remove(session_id.trim());
        }
        view_of(state)
    })
}

pub fn pin_session_id(session_id: &str, pinned: bool) -> SidebarView {
    pin_session_id_in(&state_path(), session_id, pinned)
}

fn reorder_pins_in_state(
    state: &mut SidebarFile,
    pinned_projects: Option<&BTreeMap<String, u64>>,
    pinned_sessions: Option<&BTreeMap<String, u64>>,
) {
    if let Some(proj_map) = pinned_projects {
        for (raw_key, &ts) in proj_map {
            let key = raw_key.trim();
            if !key.is_empty() && ts > 0 && state.pinned_projects.contains_key(key) {
                state.pinned_projects.insert(key.to_string(), ts);
            }
        }
    }
    if let Some(sess_map) = pinned_sessions {
        for (raw_key, &ts) in sess_map {
            let key = raw_key.trim();
            if !key.is_empty() && ts > 0 && state.pinned_sessions.contains_key(key) {
                state.pinned_sessions.insert(key.to_string(), ts);
            }
        }
    }
}

fn reorder_pins_in(
    path: &Path,
    pinned_projects: Option<BTreeMap<String, u64>>,
    pinned_sessions: Option<BTreeMap<String, u64>>,
) -> SidebarView {
    with_state_in_path(path, |state| {
        reorder_pins_in_state(state, pinned_projects.as_ref(), pinned_sessions.as_ref());
        view_of(state)
    })
}

fn update_lock_slots_in_state(
    state: &mut SidebarFile,
    locked_projects: Option<&BTreeMap<String, usize>>,
    locked_sessions: Option<&BTreeMap<String, usize>>,
) {
    if let Some(proj_map) = locked_projects {
        state.locked_projects = proj_map
            .iter()
            .filter_map(|(raw_key, &slot)| {
                let key = raw_key.trim();
                (!key.is_empty() && !state.pinned_projects.contains_key(key))
                    .then(|| (key.to_string(), slot))
            })
            .collect();
    }
    if let Some(sess_map) = locked_sessions {
        state.locked_sessions = sess_map
            .iter()
            .filter_map(|(raw_key, &slot)| {
                let key = raw_key.trim();
                (!key.is_empty() && !state.pinned_sessions.contains_key(key))
                    .then(|| (key.to_string(), slot))
            })
            .collect();
    }
}

fn update_lock_slots_in(
    path: &Path,
    locked_projects: Option<BTreeMap<String, usize>>,
    locked_sessions: Option<BTreeMap<String, usize>>,
) -> SidebarView {
    with_state_in_path(path, |state| {
        update_lock_slots_in_state(state, locked_projects.as_ref(), locked_sessions.as_ref());
        view_of(state)
    })
}

fn purge_project_state_in_file(
    state: &mut SidebarFile,
    hash: &str,
    session_ids: &[String],
) -> bool {
    let trimmed = hash.trim();
    if trimmed.is_empty() {
        return false;
    }
    state.hidden.insert(trimmed.to_string());
    state.pinned.retain(|p| p.hash != trimmed);
    state.pinned_projects.remove(trimmed);
    state.locked_projects.remove(trimmed);
    for sid in session_ids {
        let s = sid.trim();
        if !s.is_empty() {
            state.pinned_sessions.remove(s);
            state.locked_sessions.remove(s);
        }
    }
    true
}

pub(crate) fn purge_project_state_in(
    path: &Path,
    hash: &str,
    session_ids: &[String],
) -> SidebarView {
    let trimmed = hash.trim().to_string();
    if !trimmed.is_empty() {
        crate::git_adapter::disable_binding_for_project(&trimmed);
    }
    let sessions = session_ids.to_vec();
    with_state_in_path(path, |state| {
        purge_project_state_in_file(state, &trimmed, &sessions);
        view_of(state)
    })
}

/// 删除会话时同步清理其独立的置顶与固定槽位标记，避免 sidebar-projects.json 残留孤儿记录。
pub fn remove_pinned_session(session_id: &str) {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        return;
    }
    let view = with_state(|state| {
        let removed_pin = state.pinned_sessions.remove(trimmed).is_some();
        let removed_lock = state.locked_sessions.remove(trimmed).is_some();
        if removed_pin || removed_lock {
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

fn show_path_with_view_in(path: &Path, raw: &str) -> Result<(PinnedProject, SidebarView), String> {
    let dir = prepare_project_dir(raw)?;
    Ok(with_state_in_path(path, |state| {
        let pinned = pin_dir(state, &dir);
        let view = view_of(state);
        (pinned, view)
    }))
}

pub async fn get_sidebar_projects() -> impl IntoResponse {
    let path = state_path();
    let view = tokio::task::spawn_blocking(move || snapshot_in(&path))
        .await
        .unwrap_or_default();
    Json(view)
}

#[derive(Deserialize)]
pub struct HideBody {
    pub hash: String,
}

pub async fn hide_sidebar_project(Json(body): Json<HideBody>) -> impl IntoResponse {
    let path = state_path();
    let view = tokio::task::spawn_blocking(move || hide_hash_in(&path, &body.hash))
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
    let path = state_path();
    match tokio::task::spawn_blocking(move || show_path_with_view_in(&path, &body.path)).await {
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
    let path = state_path();
    let view = tokio::task::spawn_blocking(move || reveal_hash_in(&path, &body.hash))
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
    let path = state_path();
    let view =
        tokio::task::spawn_blocking(move || pin_project_hash_in(&path, &body.hash, body.pinned))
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
    let path = state_path();
    let view = tokio::task::spawn_blocking(move || {
        pin_session_id_in(&path, &body.session_id, body.pinned)
    })
    .await
    .unwrap_or_default();
    publish_view(&view);
    Json(view).into_response()
}

#[derive(Deserialize, Default)]
pub struct ReorderPinsBody {
    #[serde(default)]
    pub pinned_projects: Option<BTreeMap<String, u64>>,
    #[serde(default)]
    pub pinned_sessions: Option<BTreeMap<String, u64>>,
}

pub async fn reorder_sidebar_pins(Json(body): Json<ReorderPinsBody>) -> impl IntoResponse {
    let path = state_path();
    let view = tokio::task::spawn_blocking(move || {
        reorder_pins_in(&path, body.pinned_projects, body.pinned_sessions)
    })
    .await
    .unwrap_or_default();
    publish_view(&view);
    Json(view).into_response()
}

#[derive(Deserialize, Default)]
pub struct LockSlotsBody {
    #[serde(default)]
    pub locked_projects: Option<BTreeMap<String, usize>>,
    #[serde(default)]
    pub locked_sessions: Option<BTreeMap<String, usize>>,
}

pub async fn update_sidebar_lock_slots(Json(body): Json<LockSlotsBody>) -> impl IntoResponse {
    let path = state_path();
    let view = tokio::task::spawn_blocking(move || {
        update_lock_slots_in(&path, body.locked_projects, body.locked_sessions)
    })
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

    #[test]
    fn reorder_pins_and_lock_slots_and_purge_project_state() {
        let mut state = SidebarFile::default();
        assert!(apply_pin_entry(&mut state.pinned_projects, "proj-a", true));
        assert!(apply_pin_entry(&mut state.pinned_projects, "proj-b", true));
        assert!(apply_pin_entry(&mut state.pinned_sessions, "sess-1", true));
        assert!(apply_pin_entry(&mut state.pinned_sessions, "sess-2", true));

        let mut next_proj_pins = BTreeMap::new();
        next_proj_pins.insert("proj-a".to_string(), 9000);
        next_proj_pins.insert("proj-b".to_string(), 8000);
        next_proj_pins.insert("unpinned-proj".to_string(), 99999);
        let mut next_sess_pins = BTreeMap::new();
        next_sess_pins.insert("sess-1".to_string(), 7500);
        next_sess_pins.insert("sess-2".to_string(), 7400);
        reorder_pins_in_state(&mut state, Some(&next_proj_pins), Some(&next_sess_pins));
        assert_eq!(state.pinned_projects.get("proj-a"), Some(&9000));
        assert!(!state.pinned_projects.contains_key("unpinned-proj"));
        assert_eq!(state.pinned_sessions.get("sess-1"), Some(&7500));

        let mut proj_locks = BTreeMap::new();
        proj_locks.insert("proj-c".to_string(), 0);
        proj_locks.insert("proj-a".to_string(), 1); // already pinned -> ignored
        let mut sess_locks = BTreeMap::new();
        sess_locks.insert("sess-3".to_string(), 2);
        update_lock_slots_in_state(&mut state, Some(&proj_locks), Some(&sess_locks));
        assert_eq!(state.locked_projects.get("proj-c"), Some(&0));
        assert!(!state.locked_projects.contains_key("proj-a"));
        assert_eq!(state.locked_sessions.get("sess-3"), Some(&2));

        purge_project_state_in_file(
            &mut state,
            "proj-a",
            &["sess-1".to_string(), "sess-3".to_string()],
        );
        assert!(state.hidden.contains("proj-a"));
        assert!(!state.pinned_projects.contains_key("proj-a"));
        assert!(!state.pinned_sessions.contains_key("sess-1"));
        assert!(!state.locked_sessions.contains_key("sess-3"));
        assert_eq!(state.pinned_sessions.get("sess-2"), Some(&7400));
        assert_eq!(state.locked_projects.get("proj-c"), Some(&0));
    }
}
