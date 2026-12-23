//! In-app announcement center (通知中心).
//!
//! The daemon polls `notifications/manifest.json` on both `main` and `beta`,
//! picks the higher announcement `version`, caches the selected announcement
//! body for the user's language, and exposes lightweight local APIs to the
//! WebUI. Read state / auto-popup state live in `~/.jeikcode/notifications/`
//! so restarts, tabs, and desktop/web clients stay in sync.

use axum::{
    extract::Query,
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::AppState;

const REPO_RAW_BASE: &str = "https://raw.githubusercontent.com/jeikl/JeikCode";
const BRANCH_MAIN: &str = "main";
const BRANCH_BETA: &str = "beta";
const WATCHDOG_FIRST_DELAY: Duration = Duration::from_secs(4);
const WATCHDOG_INTERVAL: Duration = Duration::from_secs(15 * 60);
const SYNC_THROTTLE: Duration = Duration::from_secs(30);
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_MANIFEST_BYTES: usize = 128 * 1024;
const MAX_BODY_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct LocaleEntry {
    #[serde(default)]
    file: String,
    #[serde(default)]
    rev: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct NotificationManifest {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    version: u64,
    #[serde(default)]
    id: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    default_locale: String,
    #[serde(default)]
    title: BTreeMap<String, String>,
    #[serde(default)]
    locales: BTreeMap<String, LocaleEntry>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct CachedBranch {
    #[serde(default)]
    etag: Option<String>,
    #[serde(default)]
    fetched_at: Option<u64>,
    #[serde(default)]
    manifest: Option<NotificationManifest>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct UserState {
    #[serde(default)]
    read_id: Option<String>,
    #[serde(default)]
    auto_shown_id: Option<String>,
    #[serde(default = "default_true")]
    auto_popup_enabled: bool,
    #[serde(default)]
    preferred_locale: Option<String>,
}

impl Default for UserState {
    fn default() -> Self {
        Self {
            read_id: None,
            auto_shown_id: None,
            auto_popup_enabled: true,
            preferred_locale: None,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize, Default)]
pub struct LocaleQuery {
    #[serde(default)]
    pub locale: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct IdPayload {
    pub id: String,
}

#[derive(Debug, Deserialize)]
pub struct AutoPopupPayload {
    pub enabled: bool,
}

#[derive(Debug, Serialize)]
struct NotificationLatestDto {
    id: String,
    version: u64,
    title: String,
    published_at: String,
    unread: bool,
    body_ready: bool,
    locale: String,
    resolved_locale: String,
    default_locale: String,
    locales: Vec<String>,
    source: String,
}

#[derive(Debug, Serialize)]
struct NotificationStateDto {
    enabled: bool,
    auto_popup_enabled: bool,
    latest: Option<NotificationLatestDto>,
}

#[derive(Debug, Serialize)]
struct NotificationBodyDto {
    id: String,
    version: u64,
    title: String,
    published_at: String,
    locale: String,
    resolved_locale: String,
    fallback: bool,
    body: String,
    locales: Vec<String>,
}

struct ResolvedBody {
    requested_locale: String,
    resolved_locale: String,
    fallback: bool,
    body: String,
}

enum BranchFetch {
    Updated {
        manifest: NotificationManifest,
        etag: Option<String>,
    },
    NotModified,
    Failed,
}

static SYNC_GUARD: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
static LAST_SYNC_ATTEMPT: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
static USER_STATE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static PREFETCH_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn notifications_root() -> PathBuf {
    jeikcode_config::Config::config_dir().join("notifications")
}

fn branch_cache_path(branch: &str) -> PathBuf {
    notifications_root().join(format!("cache-{branch}.json"))
}

fn user_state_path() -> PathBuf {
    notifications_root().join("state.json")
}

fn safe_component(raw: &str) -> String {
    let out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = out.trim_matches('.').to_string();
    if trimmed.is_empty() {
        "default".to_string()
    } else {
        trimmed
    }
}

fn bodies_dir(id: &str) -> PathBuf {
    notifications_root().join("bodies").join(safe_component(id))
}

fn body_file_path(id: &str, locale_key: &str) -> PathBuf {
    bodies_dir(id).join(format!("{}.md", safe_component(locale_key)))
}

fn body_meta_path(id: &str) -> PathBuf {
    bodies_dir(id).join("meta.json")
}

fn write_text_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = path.with_extension(format!("tmp-{}-{nanos}", std::process::id()));
    std::fs::write(&tmp, content)?;
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    std::fs::rename(&tmp, path)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn valid_md_filename(file: &str) -> bool {
    !file.is_empty()
        && file.len() <= 128
        && file.ends_with(".md")
        && !file.contains("..")
        && file
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && file
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn valid_locale_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 32
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn manifest_is_valid(manifest: &NotificationManifest) -> bool {
    manifest.schema == 1
        && manifest.version > 0
        && valid_id(&manifest.id)
        && !manifest.updated_at.trim().is_empty()
        && !manifest.locales.is_empty()
        && manifest
            .locales
            .iter()
            .all(|(key, entry)| valid_locale_key(key) && valid_md_filename(&entry.file))
}

/// Normalize WebUI / BCP-47-ish locale aliases to the announcement file keys.
fn normalize_locale(raw: &str) -> String {
    let norm = raw.trim().to_lowercase().replace('_', "-");
    match norm.as_str() {
        "zh" | "zh-cn" | "zh-hans" | "zh-sg" => "zh-CN".to_string(),
        "zh-tw" | "zh-hk" | "zh-mo" => "zh-TW".to_string(),
        s if s.starts_with("zh-hans") => "zh-CN".to_string(),
        s if s.starts_with("zh-hant") => "zh-TW".to_string(),
        s if s == "en" || s.starts_with("en-") => "en".to_string(),
        s if s == "vi" || s.starts_with("vi-") => "vi".to_string(),
        s if s == "ja" || s.starts_with("ja-") => "ja".to_string(),
        s if s == "ko" || s.starts_with("ko-") => "ko".to_string(),
        s if s == "ru" || s.starts_with("ru-") => "ru".to_string(),
        s if s == "fr" || s.starts_with("fr-") => "fr".to_string(),
        s if s == "es" || s.starts_with("es-") => "es".to_string(),
        s if s == "de" || s.starts_with("de-") => "de".to_string(),
        s if s == "ar" || s.starts_with("ar-") => "ar".to_string(),
        other => other.to_string(),
    }
}

fn resolve_locale(manifest: &NotificationManifest, requested: &str) -> String {
    let req_norm = normalize_locale(requested);
    if let Some(key) = manifest
        .locales
        .keys()
        .find(|k| k.eq_ignore_ascii_case(&req_norm) || normalize_locale(k) == req_norm)
    {
        return key.clone();
    }
    let default_norm = normalize_locale(&manifest.default_locale);
    if let Some(key) = manifest.locales.keys().find(|k| {
        k.eq_ignore_ascii_case(&manifest.default_locale) || normalize_locale(k) == default_norm
    }) {
        return key.clone();
    }
    if let Some(key) = manifest
        .locales
        .keys()
        .find(|k| normalize_locale(k) == "en")
    {
        return key.clone();
    }
    manifest
        .locales
        .keys()
        .next()
        .cloned()
        .unwrap_or_else(|| "en".to_string())
}

fn title_for(manifest: &NotificationManifest, locale_key: &str) -> String {
    if let Some(title) = manifest
        .title
        .get(locale_key)
        .filter(|t| !t.trim().is_empty())
    {
        return title.clone();
    }
    let target = normalize_locale(locale_key);
    if let Some((_, title)) = manifest
        .title
        .iter()
        .find(|(k, t)| normalize_locale(k) == target && !t.trim().is_empty())
    {
        return title.clone();
    }
    for fb in [manifest.default_locale.as_str(), "en"] {
        let fb_norm = normalize_locale(fb);
        if let Some(title) = manifest.title.get(fb).filter(|t| !t.trim().is_empty()) {
            return title.clone();
        }
        if let Some((_, title)) = manifest
            .title
            .iter()
            .find(|(k, t)| normalize_locale(k) == fb_norm && !t.trim().is_empty())
        {
            return title.clone();
        }
    }
    manifest
        .title
        .values()
        .find(|t| !t.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| manifest.id.clone())
}

fn ordered_locales(manifest: &NotificationManifest) -> Vec<String> {
    const CANONICAL: [&str; 11] = [
        "zh-CN", "zh-TW", "en", "vi", "ja", "ko", "ru", "fr", "es", "de", "ar",
    ];
    let mut out: Vec<String> = Vec::new();
    for target in CANONICAL {
        let target_norm = normalize_locale(target);
        if let Some(key) = manifest
            .locales
            .keys()
            .find(|k| normalize_locale(k) == target_norm)
        {
            if !out.contains(key) {
                out.push(key.clone());
            }
        }
    }
    for key in manifest.locales.keys() {
        if !out.contains(key) {
            out.push(key.clone());
        }
    }
    out
}

fn load_branch_cache(branch: &str) -> CachedBranch {
    std::fs::read_to_string(branch_cache_path(branch))
        .ok()
        .and_then(|text| serde_json::from_str::<CachedBranch>(&text).ok())
        .filter(|cached| cached.manifest.as_ref().map_or(true, manifest_is_valid))
        .unwrap_or_default()
}

fn save_branch_cache(branch: &str, cache: &CachedBranch) {
    if let Ok(text) = serde_json::to_string_pretty(cache) {
        let _ = write_text_atomic(&branch_cache_path(branch), &text);
    }
}

fn load_user_state() -> UserState {
    std::fs::read_to_string(user_state_path())
        .ok()
        .and_then(|text| serde_json::from_str::<UserState>(&text).ok())
        .unwrap_or_default()
}

fn save_user_state(state: &UserState) {
    if let Ok(text) = serde_json::to_string_pretty(state) {
        let _ = write_text_atomic(&user_state_path(), &text);
    }
}

fn state_lock() -> MutexGuard<'static, ()> {
    USER_STATE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn load_body_meta(id: &str) -> BTreeMap<String, String> {
    std::fs::read_to_string(body_meta_path(id))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn body_cache_current(manifest: &NotificationManifest, locale_key: &str) -> bool {
    let Some(entry) = manifest.locales.get(locale_key) else {
        return false;
    };
    let path = body_file_path(&manifest.id, locale_key);
    if !std::fs::metadata(&path)
        .map(|m| m.len() > 0)
        .unwrap_or(false)
    {
        return false;
    }
    if entry.rev.trim().is_empty() {
        return true;
    }
    load_body_meta(&manifest.id)
        .get(locale_key)
        .map(|rev| rev == &entry.rev)
        .unwrap_or(false)
}

fn read_cached_body(manifest: &NotificationManifest, locale_key: &str) -> Option<String> {
    std::fs::read_to_string(body_file_path(&manifest.id, locale_key))
        .ok()
        .filter(|body| !body.trim().is_empty())
}

fn store_body(manifest: &NotificationManifest, locale_key: &str, body: &str) {
    let path = body_file_path(&manifest.id, locale_key);
    if write_text_atomic(&path, body).is_err() {
        return;
    }
    let rev = manifest
        .locales
        .get(locale_key)
        .map(|entry| entry.rev.clone())
        .unwrap_or_default();
    let mut meta = load_body_meta(&manifest.id);
    meta.insert(locale_key.to_string(), rev);
    if let Ok(text) = serde_json::to_string_pretty(&meta) {
        let _ = write_text_atomic(&body_meta_path(&manifest.id), &text);
    }
}

fn manifest_beta_wins(main: &NotificationManifest, beta: &NotificationManifest) -> bool {
    match beta.version.cmp(&main.version) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => match beta.updated_at.cmp(&main.updated_at) {
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Less => false,
            std::cmp::Ordering::Equal => true,
        },
    }
}

fn select_manifest(
    main: Option<NotificationManifest>,
    beta: Option<NotificationManifest>,
) -> Option<(String, NotificationManifest)> {
    match (main, beta) {
        (Some(main), None) => Some((BRANCH_MAIN.to_string(), main)),
        (None, Some(beta)) => Some((BRANCH_BETA.to_string(), beta)),
        (None, None) => None,
        (Some(main), Some(beta)) => {
            if manifest_beta_wins(&main, &beta) {
                Some((BRANCH_BETA.to_string(), beta))
            } else {
                Some((BRANCH_MAIN.to_string(), main))
            }
        }
    }
}

fn load_selected_manifest() -> Option<(String, NotificationManifest)> {
    let main = load_branch_cache(BRANCH_MAIN).manifest;
    let beta = load_branch_cache(BRANCH_BETA).manifest;
    select_manifest(main, beta)
}

fn build_client() -> Option<reqwest::Client> {
    jeikcode_config::proxy::ensure_runtime_initialized();
    let mut builder = reqwest::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .user_agent(concat!("jeikcode/", env!("CARGO_PKG_VERSION")));
    if std::env::var(jeikcode_config::proxy::MODE_ENV)
        .ok()
        .as_deref()
        == Some(jeikcode_config::proxy::ProxyMode::NoProxy.as_str())
    {
        builder = builder.no_proxy();
    }
    builder.build().ok()
}

async fn fetch_manifest_branch(
    client: &reqwest::Client,
    branch: &str,
    cached: &CachedBranch,
) -> BranchFetch {
    let raw_url = format!("{REPO_RAW_BASE}/{branch}/notifications/manifest.json");
    for url in jeikcode_config::endpoints::github_raw_candidate_urls(&raw_url) {
        let mut req = client.get(&url);
        if let Some(etag) = cached.etag.as_deref() {
            req = req.header(reqwest::header::IF_NONE_MATCH, etag);
        }
        let resp = match req.send().await {
            Ok(resp) => resp,
            Err(_) => continue,
        };
        if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
            if cached.manifest.is_some() {
                return BranchFetch::NotModified;
            }
            continue;
        }
        if !resp.status().is_success() {
            continue;
        }
        let etag = resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let text = match resp.text().await {
            Ok(text) => text,
            Err(_) => continue,
        };
        if text.len() > MAX_MANIFEST_BYTES {
            continue;
        }
        let manifest = match serde_json::from_str::<NotificationManifest>(&text) {
            Ok(manifest) => manifest,
            Err(_) => continue,
        };
        if !manifest_is_valid(&manifest) {
            continue;
        }
        return BranchFetch::Updated { manifest, etag };
    }
    BranchFetch::Failed
}

async fn download_body_text(client: &reqwest::Client, branch: &str, file: &str) -> Option<String> {
    if !valid_md_filename(file) {
        return None;
    }
    let raw_url = format!("{REPO_RAW_BASE}/{branch}/notifications/{file}");
    for url in jeikcode_config::endpoints::github_raw_candidate_urls(&raw_url) {
        let resp = match client.get(&url).send().await {
            Ok(resp) => resp,
            Err(_) => continue,
        };
        if !resp.status().is_success() {
            continue;
        }
        let text = match resp.text().await {
            Ok(text) => text,
            Err(_) => continue,
        };
        if text.trim().is_empty() || text.len() > MAX_BODY_BYTES {
            continue;
        }
        return Some(text);
    }
    None
}

fn apply_branch_fetch(
    branch: &str,
    cached: &CachedBranch,
    result: BranchFetch,
) -> Option<NotificationManifest> {
    match result {
        BranchFetch::Updated { manifest, etag } => {
            let next = CachedBranch {
                etag,
                fetched_at: Some(now_unix()),
                manifest: Some(manifest.clone()),
            };
            save_branch_cache(branch, &next);
            Some(manifest)
        }
        BranchFetch::NotModified => cached.manifest.clone().map(|manifest| {
            let next = CachedBranch {
                etag: cached.etag.clone(),
                fetched_at: Some(now_unix()),
                manifest: Some(manifest.clone()),
            };
            save_branch_cache(branch, &next);
            manifest
        }),
        BranchFetch::Failed => cached.manifest.clone(),
    }
}

fn publish_notifications_updated() {
    crate::publish_global(crate::GlobalWireEvent::NotificationsUpdated);
}

async fn prefetch_body_for_manifest(
    client: &reqwest::Client,
    branch: &str,
    manifest: &NotificationManifest,
) -> bool {
    let state = load_user_state();
    if state.read_id.as_deref() == Some(manifest.id.as_str()) {
        return false;
    }
    let preferred = state
        .preferred_locale
        .clone()
        .unwrap_or_else(|| manifest.default_locale.clone());
    let key = resolve_locale(manifest, &preferred);
    if body_cache_current(manifest, &key) {
        return false;
    }
    let Some(entry) = manifest.locales.get(&key) else {
        return false;
    };
    if let Some(body) = download_body_text(client, branch, &entry.file).await {
        store_body(manifest, &key, &body);
        return true;
    }
    false
}

fn spawn_prefetch_body() {
    if PREFETCH_IN_FLIGHT.swap(true, AtomicOrdering::SeqCst) {
        return;
    }
    tokio::spawn(async move {
        if !jeikcode_config::config::runtime_state::is_dead() {
            if let Some((branch, manifest)) = load_selected_manifest() {
                if let Some(client) = build_client() {
                    if prefetch_body_for_manifest(&client, &branch, &manifest).await {
                        publish_notifications_updated();
                    }
                }
            }
        }
        PREFETCH_IN_FLIGHT.store(false, AtomicOrdering::SeqCst);
    });
}

fn sync_recently_attempted() -> bool {
    LAST_SYNC_ATTEMPT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .ok()
        .and_then(|guard| *guard)
        .map(|instant| instant.elapsed() < SYNC_THROTTLE)
        .unwrap_or(false)
}

fn mark_sync_attempt() {
    if let Ok(mut guard) = LAST_SYNC_ATTEMPT.get_or_init(|| Mutex::new(None)).lock() {
        *guard = Some(Instant::now());
    }
}

/// Pull both `main` and `beta` manifests, select the higher `version`, and
/// prefetch the selected announcement body for the user's preferred language.
pub async fn sync_notifications(force: bool) -> bool {
    if jeikcode_config::config::runtime_state::is_dead() {
        return false;
    }
    if !force && sync_recently_attempted() {
        return false;
    }
    let guard = SYNC_GUARD
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    if !force && sync_recently_attempted() {
        return false;
    }
    mark_sync_attempt();
    let Some(client) = build_client() else {
        return false;
    };
    let main_cached = load_branch_cache(BRANCH_MAIN);
    let beta_cached = load_branch_cache(BRANCH_BETA);
    let (main_result, beta_result) = tokio::join!(
        fetch_manifest_branch(&client, BRANCH_MAIN, &main_cached),
        fetch_manifest_branch(&client, BRANCH_BETA, &beta_cached),
    );
    let main_manifest = apply_branch_fetch(BRANCH_MAIN, &main_cached, main_result);
    let beta_manifest = apply_branch_fetch(BRANCH_BETA, &beta_cached, beta_result);
    let selected = select_manifest(main_manifest, beta_manifest);
    if let Some((branch, manifest)) = &selected {
        let _ = prefetch_body_for_manifest(&client, branch, manifest).await;
    }
    let _ = crate::spawn_blocking_isolated(|| {
        prune_stale_notification_bodies(NOTIFICATION_BODY_MAX_AGE);
    })
    .await;
    drop(guard);
    if selected.is_some() {
        publish_notifications_updated();
    }
    selected.is_some()
}

const NOTIFICATION_BODY_MAX_AGE: Duration = Duration::from_secs(60 * 24 * 3600);

fn prune_stale_notification_bodies(max_age: Duration) {
    let dir = notifications_root().join("bodies");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        if now.duration_since(modified).is_ok_and(|age| age >= max_age) {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// 15-minute watchdog: first run shortly after daemon startup, then on a
/// jittered 15-minute cadence. Silent on network failures.
pub fn start_notifications_watchdog() {
    tokio::spawn(async move {
        tokio::time::sleep(WATCHDOG_FIRST_DELAY).await;
        loop {
            let _ = sync_notifications(true).await;
            let jitter = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| (d.subsec_nanos() as u64) % 120)
                .unwrap_or(0);
            tokio::time::sleep(WATCHDOG_INTERVAL + Duration::from_secs(jitter)).await;
        }
    });
}

fn requested_locale_from_query(locale: Option<&str>) -> String {
    if let Some(raw) = locale.map(str::trim).filter(|s| !s.is_empty()) {
        return normalize_locale(raw);
    }
    load_user_state()
        .preferred_locale
        .unwrap_or_else(|| "en".to_string())
}

fn remember_preferred_locale(locale: &str) -> UserState {
    let _guard = state_lock();
    let mut state = load_user_state();
    if state.preferred_locale.as_deref() != Some(locale) {
        state.preferred_locale = Some(locale.to_string());
        save_user_state(&state);
    }
    state
}

fn build_latest_dto(
    branch: &str,
    manifest: &NotificationManifest,
    state: &UserState,
    requested_locale: &str,
) -> NotificationLatestDto {
    let req_norm = normalize_locale(requested_locale);
    let key = resolve_locale(manifest, &req_norm);
    let unread = state.read_id.as_deref() != Some(manifest.id.as_str());
    NotificationLatestDto {
        id: manifest.id.clone(),
        version: manifest.version,
        title: title_for(manifest, &key),
        published_at: manifest.updated_at.clone(),
        unread,
        body_ready: body_cache_current(manifest, &key),
        locale: req_norm,
        default_locale: resolve_locale(manifest, &manifest.default_locale),
        resolved_locale: key,
        locales: ordered_locales(manifest),
        source: branch.to_string(),
    }
}

fn build_state_dto(requested_locale: &str, state: &UserState) -> NotificationStateDto {
    let enabled = !jeikcode_config::config::runtime_state::is_dead();
    let latest = load_selected_manifest()
        .map(|(branch, manifest)| build_latest_dto(&branch, &manifest, state, requested_locale));
    NotificationStateDto {
        enabled,
        auto_popup_enabled: state.auto_popup_enabled,
        latest,
    }
}

/// GET /api/notifications/state?locale=zh-CN
pub async fn get_notifications_state(Query(query): Query<LocaleQuery>) -> impl IntoResponse {
    let requested = requested_locale_from_query(query.locale.as_deref());
    let state = remember_preferred_locale(&requested);
    let dto = build_state_dto(&requested, &state);
    if let Some(latest) = &dto.latest {
        if latest.unread && !latest.body_ready {
            spawn_prefetch_body();
        }
    }
    Json(dto)
}

async fn load_or_fetch_body(
    client: Option<&reqwest::Client>,
    branch: &str,
    manifest: &NotificationManifest,
    requested_locale: &str,
) -> Option<ResolvedBody> {
    let req_norm = normalize_locale(requested_locale);
    let primary = resolve_locale(manifest, &req_norm);
    let mut candidates = vec![primary];
    for fallback in [manifest.default_locale.as_str(), "en"] {
        let key = resolve_locale(manifest, fallback);
        if !candidates.contains(&key) {
            candidates.push(key);
        }
    }
    for (idx, key) in candidates.iter().enumerate() {
        let Some(entry) = manifest.locales.get(key) else {
            continue;
        };
        if idx == 0 && body_cache_current(manifest, key) {
            if let Some(body) = read_cached_body(manifest, key) {
                return Some(ResolvedBody {
                    requested_locale: req_norm.clone(),
                    resolved_locale: key.clone(),
                    fallback: normalize_locale(key) != req_norm,
                    body,
                });
            }
        }
        if idx > 0 {
            if let Some(body) = read_cached_body(manifest, key) {
                return Some(ResolvedBody {
                    requested_locale: req_norm.clone(),
                    resolved_locale: key.clone(),
                    fallback: normalize_locale(key) != req_norm,
                    body,
                });
            }
        }
        if let Some(client) = client {
            if let Some(body) = download_body_text(client, branch, &entry.file).await {
                store_body(manifest, key, &body);
                return Some(ResolvedBody {
                    requested_locale: req_norm.clone(),
                    resolved_locale: key.clone(),
                    fallback: normalize_locale(key) != req_norm,
                    body,
                });
            }
        }
        if let Some(body) = read_cached_body(manifest, key) {
            return Some(ResolvedBody {
                requested_locale: req_norm.clone(),
                resolved_locale: key.clone(),
                fallback: normalize_locale(key) != req_norm,
                body,
            });
        }
    }
    None
}

/// GET /api/notifications/body?locale=ja
pub async fn get_notification_body(Query(query): Query<LocaleQuery>) -> impl IntoResponse {
    let requested = requested_locale_from_query(query.locale.as_deref());
    let Some((branch, manifest)) = load_selected_manifest() else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "no announcement available" })),
        )
            .into_response();
    };
    let client = build_client();
    let Some(resolved) = load_or_fetch_body(client.as_ref(), &branch, &manifest, &requested).await
    else {
        return (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "error": "announcement body unavailable" })),
        )
            .into_response();
    };
    Json(NotificationBodyDto {
        id: manifest.id.clone(),
        version: manifest.version,
        title: title_for(&manifest, &resolved.resolved_locale),
        published_at: manifest.updated_at.clone(),
        locale: resolved.requested_locale,
        resolved_locale: resolved.resolved_locale,
        fallback: resolved.fallback,
        body: resolved.body,
        locales: ordered_locales(&manifest),
    })
    .into_response()
}

/// POST /api/notifications/read
pub async fn post_notification_read(Json(payload): Json<IdPayload>) -> impl IntoResponse {
    let id = payload.id.trim().to_string();
    if id.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "missing id" })),
        )
            .into_response();
    }
    let latest_id = load_selected_manifest().map(|(_, manifest)| manifest.id);
    let mut changed = false;
    {
        let _guard = state_lock();
        let mut state = load_user_state();
        let matches_latest = latest_id
            .as_deref()
            .map_or(true, |latest| latest == id.as_str());
        if matches_latest && state.read_id.as_deref() != Some(id.as_str()) {
            state.read_id = Some(id.clone());
            save_user_state(&state);
            changed = true;
        }
    }
    if changed {
        publish_notifications_updated();
    }
    Json(serde_json::json!({ "ok": true, "read_id": id })).into_response()
}

/// POST /api/notifications/claim-auto-popup
/// Atomically claims the one-time auto-popup slot for an announcement id so
/// multiple tabs/windows never show the same announcement twice.
pub async fn post_claim_auto_popup(Json(payload): Json<IdPayload>) -> impl IntoResponse {
    let id = payload.id.trim().to_string();
    if id.is_empty() {
        return Json(serde_json::json!({ "show": false }));
    }
    let Some((_, manifest)) = load_selected_manifest() else {
        return Json(serde_json::json!({ "show": false }));
    };
    if manifest.id != id {
        return Json(serde_json::json!({ "show": false }));
    }
    let mut show = false;
    {
        let _guard = state_lock();
        let mut state = load_user_state();
        if state.auto_popup_enabled && state.auto_shown_id.as_deref() != Some(id.as_str()) {
            state.auto_shown_id = Some(id);
            save_user_state(&state);
            show = true;
        }
    }
    Json(serde_json::json!({ "show": show }))
}

/// POST /api/notifications/auto-popup
pub async fn post_notification_auto_popup(
    Json(payload): Json<AutoPopupPayload>,
) -> impl IntoResponse {
    {
        let _guard = state_lock();
        let mut state = load_user_state();
        state.auto_popup_enabled = payload.enabled;
        save_user_state(&state);
    }
    publish_notifications_updated();
    Json(serde_json::json!({ "auto_popup_enabled": payload.enabled }))
}

/// POST /api/notifications/check?locale=zh-CN
pub async fn post_notifications_check(Query(query): Query<LocaleQuery>) -> impl IntoResponse {
    let requested = requested_locale_from_query(query.locale.as_deref());
    let state = remember_preferred_locale(&requested);
    let dto = build_state_dto(&requested, &state);
    if let Some(latest) = &dto.latest {
        if latest.unread && !latest.body_ready {
            spawn_prefetch_body();
        }
    }
    tokio::spawn(async move {
        let _ = sync_notifications(false).await;
    });
    Json(dto)
}

/// Register announcement-center routes.
pub fn register_notification_routes(router: Router<AppState>) -> Router<AppState> {
    router
        .route("/api/notifications/state", get(get_notifications_state))
        .route("/api/notifications/body", get(get_notification_body))
        .route("/api/notifications/read", post(post_notification_read))
        .route(
            "/api/notifications/claim-auto-popup",
            post(post_claim_auto_popup),
        )
        .route(
            "/api/notifications/auto-popup",
            post(post_notification_auto_popup),
        )
        .route("/api/notifications/check", post(post_notifications_check))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest(version: u64, id: &str, updated_at: &str) -> NotificationManifest {
        let mut locales = BTreeMap::new();
        locales.insert(
            "zh-CN".to_string(),
            LocaleEntry {
                file: "zh-CN.md".to_string(),
                rev: "1".to_string(),
            },
        );
        locales.insert(
            "en".to_string(),
            LocaleEntry {
                file: "en.md".to_string(),
                rev: "1".to_string(),
            },
        );
        let mut title = BTreeMap::new();
        title.insert("zh-CN".to_string(), "中文标题".to_string());
        title.insert("en".to_string(), "English title".to_string());
        NotificationManifest {
            schema: 1,
            version,
            id: id.to_string(),
            updated_at: updated_at.to_string(),
            default_locale: "en".to_string(),
            title,
            locales,
        }
    }

    #[test]
    fn higher_version_wins_across_main_and_beta() {
        let main = sample_manifest(3, "2026-12-18-01", "2026-12-18T10:00:00Z");
        let beta = sample_manifest(4, "2026-12-19-01", "2026-12-19T10:00:00Z");
        let (branch, picked) = select_manifest(Some(main.clone()), Some(beta.clone())).unwrap();
        assert_eq!(branch, "beta");
        assert_eq!(picked.version, 4);

        let (branch, picked) = select_manifest(
            Some(main),
            Some(sample_manifest(2, "old", "2026-12-17T10:00:00Z")),
        )
        .unwrap();
        assert_eq!(branch, "main");
        assert_eq!(picked.version, 3);
    }

    #[test]
    fn equal_version_prefers_beta_then_newer_timestamp() {
        let main = sample_manifest(5, "a", "2026-12-19T10:00:00Z");
        let beta_same = sample_manifest(5, "a", "2026-12-19T10:00:00Z");
        assert!(manifest_beta_wins(&main, &beta_same));

        let beta_newer = sample_manifest(5, "a", "2026-12-19T11:00:00Z");
        assert!(manifest_beta_wins(&main, &beta_newer));

        let beta_older = sample_manifest(5, "a", "2026-12-19T09:00:00Z");
        assert!(!manifest_beta_wins(&main, &beta_older));
    }

    #[test]
    fn manifest_validation_rejects_unsafe_paths() {
        let mut manifest = sample_manifest(1, "2026-12-19-01", "2026-12-19T10:00:00Z");
        assert!(manifest_is_valid(&manifest));

        manifest.locales.get_mut("en").unwrap().file = "../secrets.md".to_string();
        assert!(!manifest_is_valid(&manifest));

        manifest.locales.get_mut("en").unwrap().file = "en.md".to_string();
        manifest.id = "../bad".to_string();
        assert!(!manifest_is_valid(&manifest));
    }

    #[test]
    fn locale_resolution_normalizes_and_falls_back() {
        let manifest = sample_manifest(1, "2026-12-19-01", "2026-12-19T10:00:00Z");
        assert_eq!(normalize_locale("zh"), "zh-CN");
        assert_eq!(normalize_locale("zh-Hans-CN"), "zh-CN");
        assert_eq!(resolve_locale(&manifest, "zh"), "zh-CN");
        assert_eq!(resolve_locale(&manifest, "fr"), "en");
        assert_eq!(title_for(&manifest, "zh-CN"), "中文标题");
        assert_eq!(title_for(&manifest, "fr"), "English title");
    }

    #[test]
    fn user_state_defaults_to_auto_popup_enabled() {
        let state = UserState::default();
        assert!(state.auto_popup_enabled);
    }
}
