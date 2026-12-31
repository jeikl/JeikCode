//! Best-effort models.dev metadata catalog.
//!
//! Metadata is never a provider-runtime dependency: download/cache failures fall
//! back to the bundled snapshot and must not prevent an agent from starting.
//! The online v2 catalog is preferred; the legacy v1 endpoint is a compatibility
//! fallback. Both are normalized by `jeikcode_config::config::model_metadata`.

use jeikcode_config::config::model_metadata::{
    bundled_model_catalog, canonical_provider_id, input_has_modality, input_has_rich_media,
    ModelCatalog, ModelMetadata, ModelRoute,
};
use jeikcode_config::config::provider_preset::{
    context_window_from_model_name, normalize_model_id_for_catalog, UpstreamModel,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

#[cfg(feature = "codeintel")]
#[path = "pricing_catalog_db.rs"]
mod pricing_catalog_db;

const MODELS_DEV_URL: &str = "https://models.dev/experimental/v2.0/api.json?type=chat";
const MODELS_DEV_V1_URL: &str = "https://models.dev/api.json";
const CACHE_TTL: Duration = Duration::from_secs(12 * 60 * 60);
/// 完整 `models-dev.json` 解析树在闲置 15 秒后释放，兼顾批量列表页连查命中与低常驻内存。
pub const MODELS_DEV_PARSED_IDLE_TTL: Duration = Duration::from_secs(15);
const PARSED_CACHE_IDLE_TTL: Duration = MODELS_DEV_PARSED_IDLE_TTL;
const LOOKUP_MEMO_MAX_ENTRIES: usize = 256;
const LOOKUP_MEMO_SCHEMA_VERSION: u32 = 1;
const FETCH_TIMEOUT: Duration = Duration::from_secs(3);

static REFRESHING: AtomicBool = AtomicBool::new(false);
static PARSED_CACHE: OnceLock<Mutex<Option<ParsedCacheEntry>>> = OnceLock::new();
static LOOKUP_MEMO: OnceLock<Mutex<LookupMemo>> = OnceLock::new();

struct ParsedCacheEntry {
    cache: Arc<ParsedCache>,
    last_access: Instant,
}

type MemoKey = (String, String, String);
type MemoCapValue = (Option<CatalogCapabilities>, Option<Vec<String>>);

#[derive(Default)]
struct LookupMemo {
    disk_path: Option<PathBuf>,
    stamp: Option<(Option<u128>, u64)>,
    pricing: HashMap<MemoKey, Option<CatalogPricing>>,
    capabilities: HashMap<MemoKey, MemoCapValue>,
    routes: HashMap<MemoKey, Option<ModelRoute>>,
}

#[derive(Serialize, Deserialize)]
struct PersistedLookupMemo {
    version: u32,
    modified_nanos: Option<u128>,
    len: u64,
    #[serde(default)]
    pricing: Vec<(String, String, String, Option<CatalogPricing>)>,
    #[serde(default)]
    capabilities: Vec<(
        String,
        String,
        String,
        Option<CatalogCapabilities>,
        Option<Vec<String>>,
    )>,
    #[serde(default)]
    routes: Vec<(String, String, String, Option<ModelRoute>)>,
}

fn memo_cache_path() -> PathBuf {
    cache_path().with_file_name("models-dev.memo.json")
}

fn system_time_nanos(t: Option<SystemTime>) -> Option<u128> {
    t.and_then(|ts| ts.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
}

fn load_persisted_lookup_memo(path: &Path, stamp: (Option<u128>, u64)) -> Option<LookupMemo> {
    let bytes = fs::read(path).ok()?;
    let disk: PersistedLookupMemo = serde_json::from_slice(&bytes).ok()?;
    if disk.version != LOOKUP_MEMO_SCHEMA_VERSION
        || disk.modified_nanos != stamp.0
        || disk.len != stamp.1
    {
        return None;
    }
    let mut memo = LookupMemo {
        disk_path: Some(path.to_path_buf()),
        stamp: Some(stamp),
        pricing: HashMap::with_capacity(disk.pricing.len().min(LOOKUP_MEMO_MAX_ENTRIES)),
        capabilities: HashMap::with_capacity(disk.capabilities.len().min(LOOKUP_MEMO_MAX_ENTRIES)),
        routes: HashMap::with_capacity(disk.routes.len().min(LOOKUP_MEMO_MAX_ENTRIES)),
    };
    for (p, u, m, v) in disk.pricing.into_iter().take(LOOKUP_MEMO_MAX_ENTRIES) {
        memo.pricing.insert((p, u, m), v);
    }
    for (p, u, m, c, l) in disk.capabilities.into_iter().take(LOOKUP_MEMO_MAX_ENTRIES) {
        memo.capabilities.insert((p, u, m), (c, l));
    }
    for (p, u, m, r) in disk.routes.into_iter().take(LOOKUP_MEMO_MAX_ENTRIES) {
        memo.routes.insert((p, u, m), r);
    }
    Some(memo)
}

fn save_persisted_lookup_memo(path: &Path, memo: &LookupMemo) {
    let Some(stamp) = memo.stamp else {
        return;
    };
    if stamp.0.is_none() {
        return;
    }
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let payload = PersistedLookupMemo {
        version: LOOKUP_MEMO_SCHEMA_VERSION,
        modified_nanos: stamp.0,
        len: stamp.1,
        pricing: memo
            .pricing
            .iter()
            .map(|((p, u, m), v)| (p.clone(), u.clone(), m.clone(), *v))
            .collect(),
        capabilities: memo
            .capabilities
            .iter()
            .map(|((p, u, m), (c, l))| (p.clone(), u.clone(), m.clone(), c.clone(), l.clone()))
            .collect(),
        routes: memo
            .routes
            .iter()
            .map(|((p, u, m), r)| (p.clone(), u.clone(), m.clone(), r.clone()))
            .collect(),
    };
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return;
    };
    let tmp = path.with_file_name(format!("models-dev.memo.json.{}.tmp", std::process::id()));
    if fs::write(&tmp, bytes).is_ok() {
        replace_cache_file(&tmp, path);
    }
}

impl LookupMemo {
    fn sync_stamp(&mut self, memo_path: &Path, stamp: (Option<u128>, u64)) {
        let path_changed = self.disk_path.as_deref() != Some(memo_path);
        if path_changed || self.stamp != Some(stamp) {
            if stamp.0.is_some() {
                if let Some(loaded) = load_persisted_lookup_memo(memo_path, stamp) {
                    *self = loaded;
                    return;
                }
            }
            self.disk_path = Some(memo_path.to_path_buf());
            self.stamp = Some(stamp);
            self.pricing.clear();
            self.capabilities.clear();
            self.routes.clear();
        }
    }
}

fn lookup_memo() -> &'static Mutex<LookupMemo> {
    LOOKUP_MEMO.get_or_init(|| Mutex::new(LookupMemo::default()))
}

struct RefreshGuard;

impl Drop for RefreshGuard {
    fn drop(&mut self) {
        REFRESHING.store(false, Ordering::Release);
    }
}

struct ParsedCache {
    modified: Option<SystemTime>,
    len: u64,
    catalog: Arc<ModelCatalog>,
    /// Built only when a capability recommendation is requested. Pricing keeps
    /// using the plain catalog above and never pays for this index.
    capabilities: OnceLock<CapabilityIndex>,
}

static BUNDLED_CACHE: OnceLock<Arc<ParsedCache>> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CatalogPricing {
    pub input_per_million: f64,
    pub output_per_million: f64,
    pub cached_input_per_million: f64,
}

/// Where a recommended capability value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilitySource {
    VendorList,
    ModelsDev,
    NameInference,
    Unknown,
}

/// A non-authoritative capability recommendation for one model id.
///
/// Every value is optional: `None` means no source knew enough to recommend it.
/// The caller may prefill an add-model form with these values, but must never
/// write them back to configuration without the user confirming the save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelCapabilities {
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub supports_vision: Option<bool>,
    pub supports_video: Option<bool>,
    pub supports_audio: Option<bool>,
    pub supports_rich_media: Option<bool>,
    pub reasoning_model: Option<bool>,
    pub reasoning_levels: Option<Vec<String>>,
    pub context_window_source: CapabilitySource,
    pub max_output_tokens_source: CapabilitySource,
    pub supports_vision_source: CapabilitySource,
    pub supports_video_source: CapabilitySource,
    pub supports_audio_source: CapabilitySource,
    pub supports_rich_media_source: CapabilitySource,
    pub reasoning_model_source: CapabilitySource,
    pub reasoning_levels_source: CapabilitySource,
}

impl Default for ModelCapabilities {
    fn default() -> Self {
        Self {
            context_window: None,
            max_output_tokens: None,
            supports_vision: None,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: None,
            reasoning_levels: None,
            context_window_source: CapabilitySource::Unknown,
            max_output_tokens_source: CapabilitySource::Unknown,
            supports_vision_source: CapabilitySource::Unknown,
            supports_video_source: CapabilitySource::Unknown,
            supports_audio_source: CapabilitySource::Unknown,
            supports_rich_media_source: CapabilitySource::Unknown,
            reasoning_model_source: CapabilitySource::Unknown,
            reasoning_levels_source: CapabilitySource::Unknown,
        }
    }
}

#[derive(Debug, Default)]
struct ModelVotes {
    context: HashMap<u32, usize>,
    output: HashMap<u32, usize>,
    image_yes: usize,
    image_no: usize,
    video_yes: usize,
    video_no: usize,
    audio_yes: usize,
    audio_no: usize,
    rich_media_yes: usize,
    rich_media_no: usize,
    reasoning_yes: usize,
    reasoning_no: usize,
    levels: HashMap<Vec<String>, usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CatalogCapabilities {
    context_window: Option<u32>,
    max_output_tokens: Option<u32>,
    supports_vision: Option<bool>,
    supports_video: Option<bool>,
    supports_audio: Option<bool>,
    supports_rich_media: Option<bool>,
    reasoning_model: Option<bool>,
    reasoning_levels: Option<Vec<String>>,
    release_date: Option<String>,
}

impl CatalogCapabilities {
    fn from_metadata(model: &ModelMetadata) -> Self {
        let mut context = model.limits.input.or(model.limits.context);
        if let (Some(input), Some(window)) = (context, model.limits.context) {
            if input > window {
                context = Some(window);
            }
        }
        let reasoning_levels =
            (!model.reasoning.effort.is_empty()).then(|| model.reasoning.effort.clone());
        let reasoning_model = model
            .reasoning
            .supported
            .or_else(|| reasoning_levels.as_ref().map(|_| true));
        let has_modalities = !model.modalities.input.is_empty();
        Self {
            context_window: context.filter(|value| *value >= 2048),
            max_output_tokens: model.limits.output.filter(|value| *value > 0),
            supports_vision: has_modalities
                .then(|| input_has_modality(&model.modalities.input, "image")),
            supports_video: has_modalities
                .then(|| input_has_modality(&model.modalities.input, "video")),
            supports_audio: has_modalities
                .then(|| input_has_modality(&model.modalities.input, "audio")),
            supports_rich_media: has_modalities
                .then(|| input_has_rich_media(&model.modalities.input)),
            reasoning_model,
            reasoning_levels,
            release_date: model.release_date.clone(),
        }
    }
}

#[derive(Debug, Clone)]
struct FamilyLevels {
    release_date: Option<String>,
    levels: Vec<String>,
}

#[derive(Debug, Default)]
struct CapabilityIndex {
    models: HashMap<String, CatalogCapabilities>,
    families: HashMap<String, FamilyLevels>,
}

fn most_common_number(votes: &HashMap<u32, usize>) -> Option<u32> {
    let mut best: Option<(u32, usize)> = None;
    for (&value, &count) in votes {
        let replace = match best {
            None => true,
            Some((best_value, best_count)) => {
                count > best_count || count == best_count && value < best_value
            }
        };
        if replace {
            best = Some((value, count));
        }
    }
    best.map(|(value, _)| value)
}

fn most_common_levels(votes: &HashMap<Vec<String>, usize>) -> Option<Vec<String>> {
    let mut best: Option<(&Vec<String>, usize)> = None;
    for (levels, &count) in votes {
        let replace = match best {
            None => true,
            Some((best_levels, best_count)) => {
                count > best_count
                    || count == best_count
                        && (levels.len() < best_levels.len()
                            || levels.len() == best_levels.len() && levels < best_levels)
            }
        };
        if replace {
            best = Some((levels, count));
        }
    }
    best.map(|(levels, _)| levels.clone())
}

fn majority(yes: usize, no: usize) -> Option<bool> {
    match yes.cmp(&no) {
        std::cmp::Ordering::Greater => Some(true),
        std::cmp::Ordering::Less => Some(false),
        std::cmp::Ordering::Equal => None,
    }
}

impl CapabilityIndex {
    fn build(catalog: &ModelCatalog) -> Self {
        let mut votes: HashMap<String, ModelVotes> = HashMap::new();
        let mut dates: HashMap<String, String> = HashMap::new();
        let mut seen: HashSet<(String, String)> = HashSet::new();
        let mut providers: Vec<_> = catalog.providers.values().collect();
        providers.sort_by(|a, b| a.id.cmp(&b.id));

        for provider in &providers {
            for (map_key, model) in &provider.models {
                if model
                    .status
                    .as_deref()
                    .is_some_and(|status| status == "deprecated")
                {
                    continue;
                }
                let raw_id = if model.id.is_empty() {
                    map_key
                } else {
                    &model.id
                };
                let key = normalize_model_id_for_catalog(raw_id);
                if matches!(key.as_str(), "auto" | "default" | "free") {
                    continue;
                }
                if !seen.insert((provider.id.clone(), key.clone())) {
                    continue;
                }
                let facts = CatalogCapabilities::from_metadata(model);
                let vote = votes.entry(key.clone()).or_default();
                if let Some(date) = model.release_date.as_ref().filter(|date| !date.is_empty()) {
                    let entry = dates.entry(key.clone()).or_default();
                    if entry.as_str() < date.as_str() {
                        *entry = date.clone();
                    }
                }
                if let Some(context) = facts.context_window {
                    *vote.context.entry(context).or_default() += 1;
                }
                if let Some(output) = facts.max_output_tokens {
                    *vote.output.entry(output).or_default() += 1;
                }
                if let Some(images) = facts.supports_vision {
                    if images {
                        vote.image_yes += 1;
                    } else {
                        vote.image_no += 1;
                    }
                }
                if let Some(video) = facts.supports_video {
                    if video {
                        vote.video_yes += 1;
                    } else {
                        vote.video_no += 1;
                    }
                }
                if let Some(audio) = facts.supports_audio {
                    if audio {
                        vote.audio_yes += 1;
                    } else {
                        vote.audio_no += 1;
                    }
                }
                if let Some(rich_media) = facts.supports_rich_media {
                    if rich_media {
                        vote.rich_media_yes += 1;
                    } else {
                        vote.rich_media_no += 1;
                    }
                }
                if let Some(reasoning) = facts.reasoning_model {
                    if reasoning {
                        vote.reasoning_yes += 1;
                    } else {
                        vote.reasoning_no += 1;
                    }
                }
                if let Some(levels) = facts.reasoning_levels.filter(|levels| !levels.is_empty()) {
                    *vote.levels.entry(levels).or_default() += 1;
                }
            }
        }

        let mut models = HashMap::new();
        for (key, vote) in votes {
            let reasoning_levels = most_common_levels(&vote.levels);
            let reasoning_model = majority(vote.reasoning_yes, vote.reasoning_no)
                .or_else(|| reasoning_levels.as_ref().map(|_| true));
            models.insert(
                key.clone(),
                CatalogCapabilities {
                    context_window: most_common_number(&vote.context),
                    max_output_tokens: most_common_number(&vote.output),
                    supports_vision: majority(vote.image_yes, vote.image_no),
                    supports_video: majority(vote.video_yes, vote.video_no),
                    supports_audio: majority(vote.audio_yes, vote.audio_no),
                    supports_rich_media: majority(vote.rich_media_yes, vote.rich_media_no),
                    reasoning_model,
                    reasoning_levels,
                    release_date: dates.get(&key).cloned(),
                },
            );
        }

        // A provider may list a model only under its canonical id. Keep that
        // spelling reachable without voting for the same provider twice.
        for provider in &providers {
            let mut model_keys: Vec<_> = provider.models.keys().collect();
            model_keys.sort();
            for map_key in model_keys {
                let model = &provider.models[map_key];
                let Some(canonical) = model.canonical_model_id.as_ref() else {
                    continue;
                };
                let raw_id = if model.id.is_empty() {
                    map_key.as_str()
                } else {
                    &model.id
                };
                let source_key = normalize_model_id_for_catalog(raw_id);
                let canonical_key = normalize_model_id_for_catalog(canonical);
                if canonical_key.is_empty()
                    || canonical_key == source_key
                    || models.contains_key(&canonical_key)
                {
                    continue;
                }
                if let Some(source) = models.get(&source_key) {
                    models.insert(canonical_key, source.clone());
                }
            }
        }

        let mut families: HashMap<String, FamilyLevels> = HashMap::new();
        let mut keys: Vec<_> = models.keys().collect();
        keys.sort();
        for key in keys {
            let Some(model) = models.get(key) else {
                continue;
            };
            let Some(levels) = model.reasoning_levels.as_ref() else {
                continue;
            };
            let family = family_key(key);
            let replace = match families.get(&family) {
                None => true,
                Some(current) => {
                    model.release_date.as_deref().unwrap_or("")
                        > current.release_date.as_deref().unwrap_or("")
                }
            };
            if replace {
                families.insert(
                    family,
                    FamilyLevels {
                        release_date: model.release_date.clone(),
                        levels: levels.clone(),
                    },
                );
            }
        }

        Self { models, families }
    }

    fn lookup(&self, model_id: &str) -> Option<&CatalogCapabilities> {
        let key = normalize_model_id_for_catalog(model_id);
        if let Some(model) = self.models.get(&key) {
            return Some(model);
        }
        // Relay prefixes are removed only when the remainder is a known key.
        let parts: Vec<_> = key.split('-').collect();
        for start in 1..parts.len() {
            let candidate = parts[start..].join("-");
            if let Some(model) = self.models.get(&candidate) {
                return Some(model);
            }
        }
        None
    }

    fn family_levels(&self, model_id: &str) -> Option<&[String]> {
        let key = normalize_model_id_for_catalog(model_id);
        self.families
            .get(&family_key(&key))
            .map(|family| family.levels.as_slice())
    }
}

fn family_key(model_id: &str) -> String {
    model_id
        .split('-')
        .map(|part| {
            if part.is_empty() {
                return part.to_string();
            }
            let lower = part.to_ascii_lowercase();
            let size_like = matches!(lower.as_bytes()[lower.len() - 1], b'b' | b'm' | b'k' | b'e')
                && lower
                    .trim_end_matches(['b', 'm', 'k', 'e'])
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b'.' || byte == b'x');
            if size_like {
                return lower;
            }
            let digits = lower.trim_start_matches('v');
            if !digits.is_empty()
                && digits
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b'.')
                && digits.bytes().any(|byte| byte.is_ascii_digit())
            {
                return format!("{}#", if lower.starts_with('v') { "v" } else { "" });
            }
            if lower.len() > 1
                && lower.as_bytes()[0].is_ascii_alphabetic()
                && lower.as_bytes()[lower.len() - 1].is_ascii_digit()
            {
                return format!("{}#", &lower[..lower.len() - 1]);
            }
            if lower.len() > 1
                && lower.as_bytes()[0].is_ascii_digit()
                && lower.as_bytes()[lower.len() - 1].is_ascii_alphabetic()
            {
                return format!("#{}", &lower[1..]);
            }
            lower
        })
        .collect::<Vec<_>>()
        .join("-")
}

fn cache_path() -> PathBuf {
    crate::paths::config_dir()
        .join("cache")
        .join("models-dev.json")
}

#[cfg(feature = "codeintel")]
fn db_cache_path() -> PathBuf {
    cache_path().with_file_name("models-dev.db")
}

/// Returns true when offline mode is requested via `JEIKCODE_OFFLINE`.
pub fn offline_mode_enabled() -> bool {
    std::env::var("JEIKCODE_OFFLINE").is_ok_and(|raw| {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// Populate the on-disk catalog when absent or older than 12 hours.
///
/// The v2 endpoint is preferred. A v1-compatible mirror or an older server can
/// still serve `/api.json`; both formats normalize to the same `ModelCatalog`.
pub async fn ensure_models_dev_catalog() {
    if offline_mode_enabled() {
        return;
    }
    let path = cache_path();
    if cache_is_fresh(&path, SystemTime::now()) {
        return;
    }
    if REFRESHING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let _refresh_guard = RefreshGuard;
    let spec = crate::http_pool::HttpClientSpec {
        connect_timeout: FETCH_TIMEOUT,
        request_timeout: Some(FETCH_TIMEOUT),
        pool_idle_timeout: Some(Duration::from_secs(15)),
        skip_tls_verify: false,
        force_tls12: jeikcode_config::tls::should_cap_url(MODELS_DEV_URL),
        user_agent: Some("jeikcode".to_string()),
        ..Default::default()
    };
    let Ok(client) = crate::http_pool::shared_http_client(&spec) else {
        return;
    };
    let bytes = match client.get(MODELS_DEV_URL).send().await {
        Ok(response) if response.status().is_success() => match response.bytes().await {
            Ok(bytes) => bytes,
            Err(_) => return,
        },
        _ => match client.get(MODELS_DEV_V1_URL).send().await {
            Ok(response) if response.status().is_success() => match response.bytes().await {
                Ok(bytes) => bytes,
                Err(_) => return,
            },
            _ => return,
        },
    };
    let Ok(parsed_catalog) = ModelCatalog::parse_v1_v2(&bytes) else {
        return;
    };
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(lock) = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(path.with_extension("lock"))
    else {
        return;
    };
    if fs2::FileExt::try_lock_exclusive(&lock).is_err() {
        return;
    }
    if cache_is_fresh(&path, SystemTime::now()) {
        return;
    }
    let temporary = path.with_extension(format!("json.{}.tmp", std::process::id()));
    if fs::write(&temporary, &bytes).is_ok() {
        replace_cache_file(&temporary, &path);
        #[cfg(feature = "codeintel")]
        if let Ok(md) = fs::metadata(&path) {
            let stamp = (system_time_nanos(md.modified().ok()), md.len());
            let cap_index = CapabilityIndex::build(&parsed_catalog);
            let _ = pricing_catalog_db::build_db_atomic(
                &path.with_file_name("models-dev.db"),
                &parsed_catalog,
                &cap_index,
                stamp,
            );
        }
    }
}

/// Refresh the optional catalog without putting metadata I/O on a caller's
/// startup critical path.
pub fn spawn_models_dev_catalog_refresh() {
    if offline_mode_enabled() {
        return;
    }
    tokio::spawn(async {
        ensure_models_dev_catalog().await;
    });
}

/// 闲置超过 `ttl` 时卸载完整 `models-dev.json` 解析树（`PARSED_CACHE`），
/// 同时保留体积仅数 KB 的已查模型小缓存 `LOOKUP_MEMO`，避免常用模型重复读盘。
pub fn sweep_idle_models_dev_cache(ttl: Duration) -> bool {
    let Some(cell) = PARSED_CACHE.get() else {
        return false;
    };
    let Ok(mut guard) = cell.try_lock() else {
        return false;
    };
    let should_evict = guard
        .as_ref()
        .is_some_and(|entry| entry.last_access.elapsed() >= ttl);
    if should_evict {
        *guard = None;
        true
    } else {
        false
    }
}

/// Non-blocking summary of cached `models.dev` catalog memory state for `JEIKCODE_PERF_TRACE`.
pub fn models_dev_cache_stats_json() -> serde_json::Value {
    let parsed_summary = PARSED_CACHE
        .get()
        .and_then(|m| m.try_lock().ok())
        .and_then(|g| {
            g.as_ref().map(|entry| {
                let c = &entry.cache;
                serde_json::json!({
                    "loaded": true,
                    "file_bytes": c.len,
                    "providers": c.catalog.providers.len(),
                    "models_total": c.catalog.providers.values().map(|p| p.models.len()).sum::<usize>(),
                    "capabilities_built": c.capabilities.get().is_some(),
                })
            })
        })
        .unwrap_or_else(|| serde_json::json!({ "loaded": false }));
    let (memo_pricing, memo_caps, memo_routes) = LOOKUP_MEMO
        .get()
        .and_then(|m| m.try_lock().ok())
        .map(|g| (g.pricing.len(), g.capabilities.len(), g.routes.len()))
        .unwrap_or((0, 0, 0));
    let bundled_loaded = BUNDLED_CACHE.get().is_some();
    #[cfg(feature = "codeintel")]
    let sqlite_index_present = current_disk_stamp()
        .is_some_and(|stamp| pricing_catalog_db::db_stamp_matches(&db_cache_path(), stamp));
    #[cfg(not(feature = "codeintel"))]
    let sqlite_index_present = false;
    serde_json::json!({
        "disk_cache": parsed_summary,
        "bundled_loaded": bundled_loaded,
        "sqlite_index_present": sqlite_index_present,
        "memo_pricing_entries": memo_pricing,
        "memo_cap_entries": memo_caps,
        "memo_route_entries": memo_routes,
        "ttl_secs": PARSED_CACHE_IDLE_TTL.as_secs(),
        "refresh_ttl_secs": CACHE_TTL.as_secs(),
    })
}

fn current_disk_stamp() -> Option<(Option<u128>, u64)> {
    let path = cache_path();
    let md = fs::metadata(&path).ok()?;
    Some((system_time_nanos(md.modified().ok()), md.len()))
}

/// Resolve a price from the tiny persisted per-model memo or disk cache, falling back to
/// the bundled snapshot. A custom proxy URL never inherits an official provider's price.
pub fn resolve_models_dev_pricing(
    provider_id: &str,
    base_url: &str,
    model_id: &str,
) -> Option<CatalogPricing> {
    let key = (
        provider_id.to_string(),
        base_url.to_string(),
        model_id.to_string(),
    );
    let memo_path = memo_cache_path();
    let stamp = current_disk_stamp().unwrap_or((None, 0));
    if let Ok(mut memo) = lookup_memo().lock() {
        memo.sync_stamp(&memo_path, stamp);
        if let Some(hit) = memo.pricing.get(&key) {
            return *hit;
        }
    }
    #[cfg(feature = "codeintel")]
    let resolved = {
        let db_path = db_cache_path();
        if let Some(hit) =
            pricing_catalog_db::lookup_pricing(&db_path, stamp, provider_id, base_url, model_id)
        {
            hit
        } else {
            with_parsed_cache(|cache| {
                if cache.len > 0 {
                    let cap_index = cache
                        .capabilities
                        .get_or_init(|| CapabilityIndex::build(&cache.catalog));
                    let _ = pricing_catalog_db::build_db_atomic(
                        &db_path,
                        &cache.catalog,
                        cap_index,
                        (system_time_nanos(cache.modified), cache.len),
                    );
                }
                resolve_from_catalog(&cache.catalog, provider_id, base_url, model_id)
            })
        }
    };
    #[cfg(not(feature = "codeintel"))]
    let resolved = with_parsed_cache(|cache| {
        resolve_from_catalog(&cache.catalog, provider_id, base_url, model_id)
    });
    if let Ok(mut memo) = lookup_memo().lock() {
        memo.sync_stamp(&memo_path, stamp);
        if memo.pricing.len() >= LOOKUP_MEMO_MAX_ENTRIES {
            if let Some(oldest) = memo.pricing.keys().next().cloned() {
                memo.pricing.remove(&oldest);
            }
        }
        memo.pricing.insert(key, resolved);
        save_persisted_lookup_memo(&memo_path, &memo);
    }
    resolved
}

fn with_parsed_cache<T>(read: impl FnOnce(&ParsedCache) -> T) -> T {
    if let Some(cached) = read_cached_catalog() {
        return read(&cached);
    }
    let bundled = BUNDLED_CACHE.get_or_init(|| {
        Arc::new(ParsedCache {
            modified: None,
            len: 0,
            catalog: Arc::new(bundled_model_catalog().clone()),
            capabilities: OnceLock::new(),
        })
    });
    read(bundled)
}

fn read_cached_catalog() -> Option<Arc<ParsedCache>> {
    let path = cache_path();
    let lock = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(path.with_extension("lock"))
        .ok()?;
    fs2::FileExt::try_lock_shared(&lock).ok()?;
    let metadata = fs::metadata(&path).ok()?;
    let modified = metadata.modified().ok();
    let len = metadata.len();
    let mut parsed = PARSED_CACHE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(entry) = parsed.as_mut() {
        if entry.cache.modified == modified && entry.cache.len == len {
            entry.last_access = Instant::now();
            return Some(entry.cache.clone());
        }
    }
    #[cfg(feature = "session")]
    crate::session::perf_trace::record_phase_mem("models_cat_before");
    let file = fs::File::open(&path).ok()?;
    let catalog = ModelCatalog::parse_v1_v2_reader(std::io::BufReader::new(file)).ok()?;
    #[cfg(feature = "session")]
    crate::session::perf_trace::record_phase_mem("models_cat_parsed");
    let cache = Arc::new(ParsedCache {
        modified,
        len,
        catalog: Arc::new(catalog),
        capabilities: OnceLock::new(),
    });
    let result = Arc::clone(&cache);
    *parsed = Some(ParsedCacheEntry {
        cache,
        last_access: Instant::now(),
    });
    Some(result)
}

fn exact_model<'a>(
    catalog: &'a ModelCatalog,
    provider_id: &str,
    base_url: &str,
    model_id: &str,
) -> Option<&'a ModelMetadata> {
    let requested_url = if base_url.trim().is_empty() {
        None
    } else {
        Some(normalize_api_url(base_url)?)
    };
    if let Some(provider) = catalog.provider(provider_id) {
        let model = provider
            .models
            .get(model_id)
            .or_else(|| provider.models.values().find(|model| model.id == model_id))
            .or_else(|| {
                provider
                    .models
                    .values()
                    .find(|model| model.canonical_model_id.as_deref() == Some(model_id))
            })?;
        if let Some(url) = requested_url {
            if !model.routes.is_empty()
                && !model
                    .routes
                    .iter()
                    .any(|route| normalize_api_url(&route.base_url).as_ref() == Some(&url))
            {
                return None;
            }
        }
        return Some(model);
    }

    // Unknown/custom provider ids may still point at one official API URL.
    // Require a unique provider match; never guess from a model name alone.
    let url = requested_url?;
    let mut matches = HashSet::new();
    let mut found = None;
    for (provider_id, model) in catalog.models() {
        if model.id != model_id && model.canonical_model_id.as_deref() != Some(model_id) {
            continue;
        }
        if model
            .routes
            .iter()
            .any(|route| normalize_api_url(&route.base_url).as_ref() == Some(&url))
            && matches.insert(provider_id)
        {
            if found.is_some() {
                return None;
            }
            found = Some(model);
        }
    }
    found
}

fn resolve_from_catalog(
    catalog: &ModelCatalog,
    provider_id: &str,
    base_url: &str,
    model_id: &str,
) -> Option<CatalogPricing> {
    let model = exact_model(catalog, provider_id, base_url, model_id)?;
    model.pricing.as_ref().map(|pricing| CatalogPricing {
        input_per_million: pricing.input_per_million,
        output_per_million: pricing.output_per_million,
        cached_input_per_million: pricing.cached_input_per_million,
    })
}

/// Resolve a capability recommendation for one model id. This reads only the
/// local cache or bundled snapshot and never performs network I/O.
pub fn resolve_model_capabilities(
    model_id: &str,
    vendor: Option<&UpstreamModel>,
) -> ModelCapabilities {
    resolve_model_capabilities_for_provider("", "", model_id, vendor)
}

/// Resolve capabilities using the exact provider/model entry before falling
/// back to cross-provider votes for unknown ids.
pub fn resolve_model_capabilities_for_provider(
    provider_id: &str,
    base_url: &str,
    model_id: &str,
    vendor: Option<&UpstreamModel>,
) -> ModelCapabilities {
    let key = (
        provider_id.to_string(),
        base_url.to_string(),
        model_id.to_string(),
    );
    let memo_path = memo_cache_path();
    let stamp = current_disk_stamp().unwrap_or((None, 0));
    let cached = lookup_memo().lock().ok().and_then(|mut memo| {
        memo.sync_stamp(&memo_path, stamp);
        memo.capabilities.get(&key).cloned()
    });
    let (metadata, family_levels) = match cached {
        Some(pair) => pair,
        None => {
            #[cfg(feature = "codeintel")]
            let pair = {
                let db_path = db_cache_path();
                if let Some(hit) = pricing_catalog_db::lookup_capabilities(
                    &db_path,
                    stamp,
                    provider_id,
                    base_url,
                    model_id,
                ) {
                    hit
                } else {
                    with_parsed_cache(|cache| {
                        let index = cache
                            .capabilities
                            .get_or_init(|| CapabilityIndex::build(&cache.catalog));
                        if cache.len > 0 {
                            let _ = pricing_catalog_db::build_db_atomic(
                                &db_path,
                                &cache.catalog,
                                index,
                                (system_time_nanos(cache.modified), cache.len),
                            );
                        }
                        let exact = exact_model(&cache.catalog, provider_id, base_url, model_id)
                            .map(CatalogCapabilities::from_metadata);
                        let metadata = exact.or_else(|| index.lookup(model_id).cloned());
                        let family_levels = index.family_levels(model_id).map(|l| l.to_vec());
                        (metadata, family_levels)
                    })
                }
            };
            #[cfg(not(feature = "codeintel"))]
            let pair = with_parsed_cache(|cache| {
                let index = cache
                    .capabilities
                    .get_or_init(|| CapabilityIndex::build(&cache.catalog));
                let exact = exact_model(&cache.catalog, provider_id, base_url, model_id)
                    .map(CatalogCapabilities::from_metadata);
                let metadata = exact.or_else(|| index.lookup(model_id).cloned());
                let family_levels = index.family_levels(model_id).map(|l| l.to_vec());
                (metadata, family_levels)
            });
            if let Ok(mut memo) = lookup_memo().lock() {
                memo.sync_stamp(&memo_path, stamp);
                if memo.capabilities.len() >= LOOKUP_MEMO_MAX_ENTRIES {
                    if let Some(oldest) = memo.capabilities.keys().next().cloned() {
                        memo.capabilities.remove(&oldest);
                    }
                }
                memo.capabilities.insert(key, pair.clone());
                save_persisted_lookup_memo(&memo_path, &memo);
            }
            pair
        }
    };
    resolve_with_cached_metadata(
        metadata.as_ref(),
        family_levels.as_deref(),
        model_id,
        vendor,
    )
}

#[cfg(test)]
fn resolve_with_index(
    index: &CapabilityIndex,
    model_id: &str,
    vendor: Option<&UpstreamModel>,
    exact: Option<&ModelMetadata>,
) -> ModelCapabilities {
    let exact = exact.map(CatalogCapabilities::from_metadata);
    let metadata = exact.as_ref().or_else(|| index.lookup(model_id));
    resolve_with_cached_metadata(metadata, index.family_levels(model_id), model_id, vendor)
}

fn resolve_with_cached_metadata(
    metadata: Option<&CatalogCapabilities>,
    family_levels: Option<&[String]>,
    model_id: &str,
    vendor: Option<&UpstreamModel>,
) -> ModelCapabilities {
    let mut result = ModelCapabilities::default();

    if let Some(context) = vendor
        .and_then(|model| model.context_window)
        .filter(|context| *context >= 2048)
    {
        result.context_window = Some(context);
        result.context_window_source = CapabilitySource::VendorList;
    } else if let Some(context) = metadata.and_then(|model| model.context_window) {
        result.context_window = Some(context);
        result.context_window_source = CapabilitySource::ModelsDev;
    } else if let Some(context) = context_window_from_model_name(model_id) {
        result.context_window = Some(context);
        result.context_window_source = CapabilitySource::NameInference;
    }

    if let Some(output) = vendor.and_then(|model| model.max_output_tokens) {
        result.max_output_tokens = Some(output);
        result.max_output_tokens_source = CapabilitySource::VendorList;
    } else if let Some(output) = metadata.and_then(|model| model.max_output_tokens) {
        result.max_output_tokens = Some(output);
        result.max_output_tokens_source = CapabilitySource::ModelsDev;
    }
    if let (Some(context), Some(output)) = (result.context_window, result.max_output_tokens) {
        if output > context {
            result.max_output_tokens = Some(context);
        }
    }

    if let Some(input) = vendor.and_then(|model| model.input_modalities.as_ref()) {
        result.supports_vision = Some(input_has_modality(input, "image"));
        result.supports_vision_source = CapabilitySource::VendorList;
        result.supports_video = Some(input_has_modality(input, "video"));
        result.supports_video_source = CapabilitySource::VendorList;
        result.supports_audio = Some(input_has_modality(input, "audio"));
        result.supports_audio_source = CapabilitySource::VendorList;
        result.supports_rich_media = Some(input_has_rich_media(input));
        result.supports_rich_media_source = CapabilitySource::VendorList;
    } else if let Some(model) = metadata {
        result.supports_vision = model.supports_vision;
        result.supports_vision_source = CapabilitySource::ModelsDev;
        result.supports_video = model.supports_video;
        result.supports_video_source = CapabilitySource::ModelsDev;
        result.supports_audio = model.supports_audio;
        result.supports_audio_source = CapabilitySource::ModelsDev;
        result.supports_rich_media = model.supports_rich_media;
        result.supports_rich_media_source = CapabilitySource::ModelsDev;
    }

    if let Some(reasoning) = vendor.and_then(|model| model.reasoning_model) {
        result.reasoning_model = Some(reasoning);
        result.reasoning_model_source = CapabilitySource::VendorList;
    } else if let Some(reasoning) = metadata.and_then(|model| model.reasoning_model) {
        result.reasoning_model = Some(reasoning);
        result.reasoning_model_source = CapabilitySource::ModelsDev;
    }

    if let Some(levels) = vendor
        .and_then(|model| model.reasoning_levels.as_ref())
        .filter(|levels| !levels.is_empty())
    {
        result.reasoning_levels = Some(levels.clone());
        result.reasoning_levels_source = CapabilitySource::VendorList;
    } else if let Some(levels) = metadata.and_then(|model| model.reasoning_levels.as_ref()) {
        result.reasoning_levels = Some(levels.clone());
        result.reasoning_levels_source = CapabilitySource::ModelsDev;
    } else if let Some(levels) = family_levels {
        result.reasoning_levels = Some(levels.to_vec());
        result.reasoning_levels_source = CapabilitySource::NameInference;
    }

    result
}

/// Return the models.dev route recommended for this exact provider/model.
pub fn recommended_model_route(
    provider_id: &str,
    base_url: &str,
    model_id: &str,
) -> Option<ModelRoute> {
    let key = (
        provider_id.to_string(),
        base_url.to_string(),
        model_id.to_string(),
    );
    let memo_path = memo_cache_path();
    let stamp = current_disk_stamp().unwrap_or((None, 0));
    if let Ok(mut memo) = lookup_memo().lock() {
        memo.sync_stamp(&memo_path, stamp);
        if let Some(hit) = memo.routes.get(&key) {
            return hit.clone();
        }
    }
    #[cfg(feature = "codeintel")]
    let resolved = {
        let db_path = db_cache_path();
        if let Some(hit) = pricing_catalog_db::lookup_recommended_route(
            &db_path,
            stamp,
            provider_id,
            base_url,
            model_id,
        ) {
            hit
        } else {
            with_parsed_cache(|cache| {
                if cache.len > 0 {
                    let cap_index = cache
                        .capabilities
                        .get_or_init(|| CapabilityIndex::build(&cache.catalog));
                    let _ = pricing_catalog_db::build_db_atomic(
                        &db_path,
                        &cache.catalog,
                        cap_index,
                        (system_time_nanos(cache.modified), cache.len),
                    );
                }
                let model = cache
                    .catalog
                    .provider(provider_id)
                    .and_then(|provider| {
                        provider
                            .models
                            .get(model_id)
                            .or_else(|| provider.models.values().find(|model| model.id == model_id))
                            .or_else(|| {
                                provider.models.values().find(|model| {
                                    model.canonical_model_id.as_deref() == Some(model_id)
                                })
                            })
                    })
                    .or_else(|| exact_model(&cache.catalog, provider_id, base_url, model_id))?;
                let protocol = model.recommended_protocol.as_ref()?;
                model
                    .routes
                    .iter()
                    .find(|route| &route.protocol == protocol)
                    .cloned()
            })
        }
    };
    #[cfg(not(feature = "codeintel"))]
    let resolved = with_parsed_cache(|cache| {
        let model = cache
            .catalog
            .provider(provider_id)
            .and_then(|provider| {
                provider
                    .models
                    .get(model_id)
                    .or_else(|| provider.models.values().find(|model| model.id == model_id))
                    .or_else(|| {
                        provider
                            .models
                            .values()
                            .find(|model| model.canonical_model_id.as_deref() == Some(model_id))
                    })
            })
            .or_else(|| exact_model(&cache.catalog, provider_id, base_url, model_id))?;
        let protocol = model.recommended_protocol.as_ref()?;
        model
            .routes
            .iter()
            .find(|route| &route.protocol == protocol)
            .cloned()
    });
    if let Ok(mut memo) = lookup_memo().lock() {
        memo.sync_stamp(&memo_path, stamp);
        if memo.routes.len() >= LOOKUP_MEMO_MAX_ENTRIES {
            if let Some(oldest) = memo.routes.keys().next().cloned() {
                memo.routes.remove(&oldest);
            }
        }
        memo.routes.insert(key, resolved.clone());
        save_persisted_lookup_memo(&memo_path, &memo);
    }
    resolved
}

/// Mark whether the endpoint that produced a vendor model row is the
/// recommended route. `None` means neither source could rank the endpoints.
pub fn is_recommended_model_endpoint(
    provider_id: &str,
    base_url: &str,
    protocol: &str,
    model_id: &str,
    vendor: Option<&UpstreamModel>,
) -> Option<bool> {
    let current_protocol = canonical_protocol(protocol)?;
    if let Some(supported) = vendor.and_then(|model| model.supported_endpoints.as_ref()) {
        let protocols: HashSet<_> = supported
            .iter()
            .filter_map(|route| endpoint_protocol(route))
            .collect();
        if !protocols.is_empty() {
            if !protocols.contains(current_protocol) {
                return Some(false);
            }
            if protocols.len() == 1 {
                return Some(true);
            }
        }
    }
    let route = recommended_model_route(provider_id, base_url, model_id)?;
    if route.protocol != current_protocol {
        return Some(false);
    }
    Some(normalize_api_url(&route.base_url)? == normalize_api_url(base_url)?)
}

fn canonical_protocol(protocol: &str) -> Option<&'static str> {
    jeikcode_config::config::model_metadata::normalize_protocol(protocol)
}

fn endpoint_protocol(route: &str) -> Option<&'static str> {
    let lower = route.to_ascii_lowercase();
    if lower.contains("/chat/completions") {
        Some("chat-completions")
    } else if lower.contains("/responses") {
        Some("responses")
    } else if lower.contains("/messages") {
        Some("anthropic")
    } else if lower.contains(":generatecontent") || lower.contains(":streamgeneratecontent") {
        Some("gemini")
    } else {
        canonical_protocol(route)
    }
}

fn normalize_api_url(raw: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    let path = url.path().trim_end_matches('/');
    let path = path.strip_suffix("/v1").unwrap_or(path).to_string();
    url.set_path(if path.is_empty() { "/" } else { &path });
    let mut normalized = url.to_string();
    while normalized.ends_with('/') {
        normalized.pop();
    }
    Some(normalized)
}

fn replace_cache_file(temporary: &Path, destination: &Path) {
    if fs::rename(temporary, destination).is_ok() {
        return;
    }
    // Windows does not replace an existing destination with rename. Readers
    // hold the sibling lock file, so the remove+rename window is not observable
    // by another JeikCode process. Preserve the previous bytes if replacement
    // still fails.
    let previous = fs::read(destination).ok();
    if fs::remove_file(destination).is_ok() && fs::rename(temporary, destination).is_ok() {
        return;
    }
    if let Some(previous) = previous {
        let _ = fs::write(destination, previous);
    }
    let _ = fs::remove_file(temporary);
}

fn cache_is_fresh(path: &Path, now: SystemTime) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if meta.len() == 0 {
        return false;
    }
    let Ok(modified) = meta.modified() else {
        return false;
    };
    let fresh = now
        .duration_since(modified)
        .is_ok_and(|age| age < CACHE_TTL);
    if !fresh {
        return false;
    }
    // 命中与 `(modified_nanos, len)` 一致的 SQLite 索引库或持久化 memo 时，免读/免解析整份 13 MB 目录。
    let stamp = (system_time_nanos(Some(modified)), meta.len());
    #[cfg(feature = "codeintel")]
    {
        let db_path = path.with_file_name("models-dev.db");
        if pricing_catalog_db::db_stamp_matches(&db_path, stamp) {
            return true;
        }
    }
    let memo_path = path.with_file_name("models-dev.memo.json");
    if memo_path.is_file() && load_persisted_lookup_memo(&memo_path, stamp).is_some() {
        return true;
    }
    // 尚无 memo 时改为 BufReader 流式校验，避免 `fs::read` 额外常驻一份 13 MB 原始字节缓冲。
    fs::File::open(path)
        .ok()
        .is_some_and(|file| ModelCatalog::parse_v1_v2_reader(std::io::BufReader::new(file)).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> ModelCatalog {
        ModelCatalog::parse_v1_v2(
            br#"{
              "deepseek": {
                "id": "deepseek",
                "name": "DeepSeek",
                "npm": "@ai-sdk/openai-compatible",
                "api": "https://api.deepseek.com/v1",
                "models": {
                  "deepseek-chat": {
                    "id": "deepseek-chat",
                    "cost": {"input": 0.27, "output": 1.1, "cache_read": 0.07}
                  }
                }
              },
              "other": {
                "id": "other",
                "name": "Other",
                "models": {}
              }
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn resolves_by_catalog_provider_id() {
        let price = resolve_from_catalog(&catalog(), "deepseek", "", "deepseek-chat").unwrap();
        assert_eq!(price.input_per_million, 0.27);
        assert_eq!(price.cached_input_per_million, 0.07);
    }

    #[test]
    fn arbitrary_provider_id_resolves_by_normalized_official_url() {
        let price = resolve_from_catalog(
            &catalog(),
            "my-provider",
            "https://API.DEEPSEEK.com/",
            "deepseek-chat",
        )
        .unwrap();
        assert_eq!(price.output_per_million, 1.1);
    }

    #[test]
    fn provider_id_cannot_override_a_custom_proxy_url() {
        assert!(resolve_from_catalog(
            &catalog(),
            "deepseek",
            "https://proxy.example/v1",
            "deepseek-chat"
        )
        .is_none());
    }

    #[test]
    fn unknown_proxy_and_unknown_model_do_not_guess() {
        assert!(resolve_from_catalog(
            &catalog(),
            "custom",
            "https://proxy.example/v1",
            "deepseek-chat"
        )
        .is_none());
        assert!(resolve_from_catalog(
            &catalog(),
            "deepseek",
            "https://api.deepseek.com",
            "not-a-model"
        )
        .is_none());
    }

    #[test]
    fn url_normalization_only_removes_trailing_v1() {
        assert_eq!(
            normalize_api_url("https://API.DeepSeek.com/v1/"),
            normalize_api_url("https://api.deepseek.com")
        );
        assert_ne!(
            normalize_api_url("https://proxy.example/deepseek/v1"),
            normalize_api_url("https://api.deepseek.com/v1")
        );
    }

    #[test]
    fn fresh_cache_requires_valid_catalog_and_expires_at_ttl() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("models.json");
        std::fs::write(
            &path,
            r#"{"deepseek":{"id":"deepseek","models":{"m":{"id":"m"}}}}"#,
        )
        .unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();

        assert!(cache_is_fresh(&path, modified + Duration::from_secs(1)));
        assert!(!cache_is_fresh(
            &path,
            modified + CACHE_TTL + Duration::from_secs(1)
        ));

        std::fs::write(&path, b"{not-json").unwrap();
        assert!(!cache_is_fresh(&path, SystemTime::now()));

        // Matching sibling memo must satisfy freshness without re-parsing the catalog file.
        let memo_path = dir.path().join("models-dev.memo.json");
        let meta = std::fs::metadata(&path).unwrap();
        let memo = PersistedLookupMemo {
            version: LOOKUP_MEMO_SCHEMA_VERSION,
            modified_nanos: system_time_nanos(meta.modified().ok()),
            len: meta.len(),
            pricing: Vec::new(),
            capabilities: Vec::new(),
            routes: Vec::new(),
        };
        std::fs::write(&memo_path, serde_json::to_vec(&memo).unwrap()).unwrap();
        assert!(cache_is_fresh(&path, SystemTime::now()));
    }

    #[test]
    fn missing_modalities_remain_unknown() {
        let catalog =
            ModelCatalog::parse_v1_v2(br#"{"a":{"id":"a","models":{"m":{"id":"m"}}}}"#).unwrap();
        let facts = CatalogCapabilities::from_metadata(catalog.model("a", "m").unwrap());
        assert_eq!(facts.supports_vision, None);
        assert_eq!(facts.supports_video, None);
        assert_eq!(facts.supports_audio, None);
        assert_eq!(facts.supports_rich_media, None);
    }

    #[test]
    fn capability_index_votes_across_providers() {
        let catalog = ModelCatalog::parse_v1_v2(
            br#"{
              "a": {"id":"a","models":{"shared":{"id":"shared","limit":{"context":128000,"input":128000,"output":32000},"modalities":{"input":["text","image"]},"reasoning":true,"reasoning_options":[{"type":"effort","values":["low","high"]}],"release_date":"2026-01-01"}}},
              "b": {"id":"b","models":{"shared":{"id":"shared","limit":{"context":128000,"output":64000},"modalities":{"input":["text","image"]},"reasoning":true,"reasoning_options":[{"type":"effort","values":["low","high"]}],"release_date":"2026-02-01"}}},
              "c": {"id":"c","models":{"shared":{"id":"shared","limit":{"context":200000,"output":64000},"modalities":{"input":["text"]},"reasoning":false}}}
            }"#,
        )
        .unwrap();
        let index = CapabilityIndex::build(&catalog);
        let result = resolve_with_index(&index, "vendor/shared", None, None);
        assert_eq!(result.context_window, Some(128000));
        assert_eq!(result.max_output_tokens, Some(64000));
        assert_eq!(result.supports_vision, Some(true));
        assert_eq!(result.reasoning_model, Some(true));
        assert_eq!(
            result.reasoning_levels,
            Some(vec!["high".into(), "low".into()])
        );
        assert_eq!(result.context_window_source, CapabilitySource::ModelsDev);
    }

    #[test]
    fn vendor_facts_win_and_output_is_clamped_to_window() {
        let catalog = ModelCatalog::parse_v1_v2(
            br#"{"a":{"id":"a","models":{"m":{"id":"m","limit":{"context":128000,"output":64000},"modalities":{"input":["text","image"]},"reasoning":true}}}}"#,
        )
        .unwrap();
        let index = CapabilityIndex::build(&catalog);
        let vendor = UpstreamModel {
            id: "m".into(),
            context_window: Some(100_000),
            max_output_tokens: Some(200_000),
            input_modalities: Some(vec!["text".into()]),
            reasoning_levels: Some(Vec::new()),
            reasoning_model: Some(false),
            ..Default::default()
        };
        let result = resolve_with_index(&index, "m", Some(&vendor), None);
        assert_eq!(result.context_window, Some(100_000));
        assert_eq!(result.max_output_tokens, Some(100_000));
        assert_eq!(result.supports_vision, Some(false));
        assert_eq!(result.reasoning_model, Some(false));
        assert_eq!(result.context_window_source, CapabilitySource::VendorList);
        assert_eq!(result.supports_video, Some(false));
        assert_eq!(result.supports_audio, Some(false));
        assert_eq!(result.supports_rich_media, Some(false));
    }

    #[test]
    fn capability_resolution_tracks_video_audio_and_rich_media_modalities() {
        let catalog = ModelCatalog::parse_v1_v2(
            br#"{
                "a":{"id":"a","models":{"omni":{"id":"omni","modalities":{"input":["text","image","video","audio","pdf"]}}}},
                "b":{"id":"b","models":{"omni":{"id":"omni","modalities":{"input":["text","image","video","audio","document"]}}}},
                "c":{"id":"c","models":{"omni":{"id":"omni","modalities":{"input":["text","image"]}}}}
            }"#,
        )
        .unwrap();
        let index = CapabilityIndex::build(&catalog);
        let from_catalog = resolve_with_index(&index, "omni", None, None);
        assert_eq!(from_catalog.supports_vision, Some(true));
        assert_eq!(from_catalog.supports_video, Some(true));
        assert_eq!(from_catalog.supports_audio, Some(true));
        assert_eq!(from_catalog.supports_rich_media, Some(true));

        let vendor = UpstreamModel {
            id: "omni".into(),
            input_modalities: Some(vec!["text".into(), "file".into()]),
            ..Default::default()
        };
        let from_vendor = resolve_with_index(&index, "omni", Some(&vendor), None);
        assert_eq!(from_vendor.supports_video, Some(false));
        assert_eq!(from_vendor.supports_audio, Some(false));
        assert_eq!(from_vendor.supports_rich_media, Some(true));
    }

    #[test]
    fn relay_prefix_and_family_levels_are_fallbacks() {
        let catalog = ModelCatalog::parse_v1_v2(
            br#"{"a":{"id":"a","models":{"deepseek-v4-1-flash":{"id":"deepseek-v4-1-flash","reasoning":true,"reasoning_options":[{"type":"effort","values":["low","high"]}],"release_date":"2026-01-01"}}}}"#,
        )
        .unwrap();
        let index = CapabilityIndex::build(&catalog);
        let direct = resolve_with_index(&index, "claude-deepseek-v4.1-flash", None, None);
        assert_eq!(
            direct.reasoning_levels,
            Some(vec!["high".into(), "low".into()])
        );
        assert_eq!(direct.reasoning_levels_source, CapabilitySource::ModelsDev);
        let kin = resolve_with_index(&index, "deepseek-v4-2-flash", None, None);
        assert_eq!(
            kin.reasoning_levels,
            Some(vec!["high".into(), "low".into()])
        );
        assert_eq!(kin.reasoning_levels_source, CapabilitySource::NameInference);
    }

    #[test]
    fn canonical_alias_and_name_window_are_supported() {
        let catalog = ModelCatalog::parse_v1_v2(
            br#"{
              "a": {
                "id": "a",
                "models": {
                  "deepseek-flash": {
                    "id": "deepseek-flash",
                    "canonical_model_id": "deepseek/deepseek-v4.1-flash",
                    "limit": {"context": 1000000, "output": 384000}
                  }
                }
              }
            }"#,
        )
        .unwrap();
        let index = CapabilityIndex::build(&catalog);
        let canonical = resolve_with_index(&index, "deepseek-v4-1-flash", None, None);
        assert_eq!(canonical.context_window, Some(1_000_000));
        let named = resolve_with_index(&index, "qwen-3.8-27b-128k", None, None);
        assert_eq!(named.context_window, Some(128_000));
        assert_eq!(named.context_window_source, CapabilitySource::NameInference);
    }

    #[test]
    fn exact_provider_metadata_beats_cross_provider_votes() {
        let catalog = ModelCatalog::parse_v1_v2(
            br#"{
              "a":{"id":"a","api":"https://a.example/v1","models":{"shared":{"id":"shared","limit":{"context":100000,"output":10000},"modalities":{"input":["text","video/mp4"]}}}},
              "b":{"id":"b","api":"https://b.example/v1","models":{"shared":{"id":"shared","limit":{"context":200000,"output":20000},"modalities":{"input":["text","image"]}}}}
            }"#,
        )
        .unwrap();
        let exact = exact_model(&catalog, "a", "https://a.example/v1", "shared").unwrap();
        let index = CapabilityIndex::build(&catalog);
        let result = resolve_with_index(&index, "shared", None, Some(exact));
        assert_eq!(result.context_window, Some(100_000));
        assert_eq!(result.max_output_tokens, Some(10_000));
        assert_eq!(result.supports_video, Some(true));
        assert_eq!(result.supports_vision, Some(false));
    }

    #[test]
    fn v2_recommended_route_drives_endpoint_marking() {
        let catalog = ModelCatalog::parse_v1_v2(
            br#"{
              "gateway":{"id":"gateway","models":{"m":{"id":"m","api":{
                "chat-completions":{"base_url":"https://gw.example/v1"},
                "responses":{"base_url":"https://gw.example/v1"}
              },"recommended_api":"responses"}}}
            }"#,
        )
        .unwrap();
        let model = exact_model(&catalog, "gateway", "https://gw.example/v1", "m").unwrap();
        let index = CapabilityIndex::build(&catalog);
        let _ = resolve_with_index(&index, "m", None, Some(model));
        let route = model.routes.iter().find(|route| route.recommended).unwrap();
        assert_eq!(route.protocol, "responses");
        assert!(model
            .routes
            .iter()
            .any(|route| route.protocol == "chat-completions"));
    }

    #[test]
    fn vendor_supported_endpoints_can_rank_the_current_route() {
        let vendor = UpstreamModel {
            id: "m".into(),
            supported_endpoints: Some(vec!["/v1/messages".into()]),
            ..Default::default()
        };
        assert_eq!(
            is_recommended_model_endpoint(
                "custom",
                "https://gw.example",
                "anthropic",
                "m",
                Some(&vendor)
            ),
            Some(true)
        );
        assert_eq!(
            is_recommended_model_endpoint(
                "custom",
                "https://gw.example",
                "chat-completions",
                "m",
                Some(&vendor)
            ),
            Some(false)
        );
    }

    #[test]
    fn cache_replacement_preserves_valid_new_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("models.json");
        let temporary = dir.path().join("models.tmp");
        std::fs::write(&destination, b"old").unwrap();
        std::fs::write(&temporary, b"new").unwrap();

        replace_cache_file(&temporary, &destination);

        assert_eq!(std::fs::read(&destination).unwrap(), b"new");
        assert!(!temporary.exists());
    }

    #[test]
    fn persisted_lookup_memo_roundtrips_and_invalidates_on_stamp_change() {
        let dir = tempfile::tempdir().unwrap();
        let memo_path = dir.path().join("models-dev.memo.json");
        let stamp = (Some(1_700_000_000_000u128), 12_345u64);
        let key = (
            "openai".to_string(),
            "https://api.openai.com/v1".to_string(),
            "gpt-5".to_string(),
        );
        let mut memo = LookupMemo {
            disk_path: Some(memo_path.clone()),
            stamp: Some(stamp),
            ..Default::default()
        };
        memo.pricing.insert(
            key.clone(),
            Some(CatalogPricing {
                input_per_million: 1.5,
                output_per_million: 6.0,
                cached_input_per_million: 0.25,
            }),
        );
        memo.routes.insert(
            key.clone(),
            Some(ModelRoute {
                protocol: "responses".to_string(),
                base_url: "https://api.openai.com/v1".to_string(),
                recommended: true,
                reasoning_field: None,
                max_tokens_field: None,
            }),
        );
        save_persisted_lookup_memo(&memo_path, &memo);
        assert!(memo_path.exists());

        let loaded = load_persisted_lookup_memo(&memo_path, stamp).expect("matching stamp");
        assert_eq!(
            loaded
                .pricing
                .get(&key)
                .copied()
                .flatten()
                .unwrap()
                .input_per_million,
            1.5
        );
        assert_eq!(
            loaded.routes.get(&key).cloned().flatten().unwrap().protocol,
            "responses"
        );
        assert!(
            load_persisted_lookup_memo(&memo_path, (Some(1_700_000_000_001), 12_345)).is_none()
        );
        assert!(
            load_persisted_lookup_memo(&memo_path, (Some(1_700_000_000_000), 12_346)).is_none()
        );
    }

    #[cfg(feature = "codeintel")]
    #[test]
    fn sqlite_index_matches_pricing_capabilities_and_routes_without_json_reload() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("models-dev.db");
        let cat = catalog();
        let cap_index = CapabilityIndex::build(&cat);
        let stamp = (Some(1_700_000_000_000u128), 999u64);
        assert!(pricing_catalog_db::build_db_atomic(
            &db_path, &cat, &cap_index, stamp
        ));
        assert!(pricing_catalog_db::db_stamp_matches(&db_path, stamp));
        assert!(!pricing_catalog_db::db_stamp_matches(
            &db_path,
            (Some(1_700_000_000_001u128), 999u64)
        ));

        // 精确 provider 命中。
        let price =
            pricing_catalog_db::lookup_pricing(&db_path, stamp, "deepseek", "", "deepseek-chat")
                .unwrap()
                .unwrap();
        assert_eq!(price.input_per_million, 0.27);
        assert_eq!(price.cached_input_per_million, 0.07);

        // 自定义 provider_id 仅通过唯一官方 URL 命中。
        let by_url = pricing_catalog_db::lookup_pricing(
            &db_path,
            stamp,
            "my-custom-provider",
            "https://API.DEEPSEEK.com/",
            "deepseek-chat",
        )
        .unwrap()
        .unwrap();
        assert_eq!(by_url.output_per_million, 1.1);

        // 官方 provider_id 不得覆盖自定义代理 URL。
        assert_eq!(
            pricing_catalog_db::lookup_pricing(
                &db_path,
                stamp,
                "deepseek",
                "https://proxy.example/v1",
                "deepseek-chat",
            ),
            Some(None)
        );

        // 能力查询与跨厂商投票回退。
        let (caps, _) = pricing_catalog_db::lookup_capabilities(
            &db_path,
            stamp,
            "deepseek",
            "",
            "deepseek-chat",
        )
        .unwrap();
        assert!(caps.is_some());
        let (voted, _) = pricing_catalog_db::lookup_capabilities(
            &db_path,
            stamp,
            "unknown",
            "",
            "relay-deepseek-chat",
        )
        .unwrap();
        assert!(voted.is_some());

        // stamp 失配时必须返回 None 让调用方回退刷新/解析。
        assert!(pricing_catalog_db::lookup_pricing(
            &db_path,
            (Some(1u128), 1u64),
            "deepseek",
            "",
            "deepseek-chat",
        )
        .is_none());
    }
}
