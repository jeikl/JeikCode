//! Best-effort models.dev pricing catalog.
//!
//! Pricing is metadata, never a provider-runtime dependency: download/cache failures
//! return no price and must not prevent an agent from starting or sending a request.

use jeikcode_config::config::provider_preset::{
    context_window_from_model_name, normalize_model_id_for_catalog, UpstreamModel,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

const MODELS_DEV_URL: &str = "https://models.dev/api.json";
const CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const FETCH_TIMEOUT: Duration = Duration::from_secs(3);

static REFRESHING: AtomicBool = AtomicBool::new(false);
static PARSED_CACHE: OnceLock<Mutex<Option<ParsedCache>>> = OnceLock::new();

struct RefreshGuard;

impl Drop for RefreshGuard {
    fn drop(&mut self) {
        REFRESHING.store(false, Ordering::Release);
    }
}

struct ParsedCache {
    modified: Option<SystemTime>,
    len: u64,
    catalog: Catalog,
    /// Built only when a capability recommendation is requested. Pricing keeps
    /// using the plain catalog above and never pays for this index.
    capabilities: OnceLock<CapabilityIndex>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CatalogPricing {
    pub input_per_million: f64,
    pub output_per_million: f64,
    pub cached_input_per_million: f64,
}

#[derive(Debug, Deserialize)]
struct CatalogProvider {
    id: String,
    #[serde(default)]
    api: Option<String>,
    #[serde(default)]
    models: HashMap<String, CatalogModel>,
}

#[derive(Debug, Deserialize)]
struct CatalogModel {
    id: String,
    #[serde(default)]
    cost: Option<CatalogCost>,
    #[serde(default)]
    provider: Option<CatalogModelProvider>,
    #[serde(default)]
    limit: Option<CatalogLimit>,
    #[serde(default)]
    modalities: Option<CatalogModalities>,
    #[serde(default)]
    reasoning: Option<bool>,
    #[serde(default)]
    reasoning_options: Vec<CatalogReasoningOption>,
    #[serde(default)]
    canonical_model_id: Option<String>,
    #[serde(default)]
    release_date: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CatalogLimit {
    #[serde(default)]
    context: Option<u32>,
    #[serde(default)]
    input: Option<u32>,
    #[serde(default)]
    output: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct CatalogModalities {
    #[serde(default)]
    input: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct CatalogReasoningOption {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    values: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct CatalogModelProvider {
    #[serde(default)]
    api: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CatalogCost {
    input: f64,
    output: f64,
    #[serde(default)]
    cache_read: Option<f64>,
}

type Catalog = HashMap<String, CatalogProvider>;

fn cache_path() -> PathBuf {
    crate::paths::config_dir()
        .join("cache")
        .join("models-dev.json")
}

/// Populate the on-disk catalog when absent or older than 24 hours.
///
/// An existing stale cache remains usable while a failed refresh is ignored. The
/// first run waits at most three seconds, matching OpenCode's initial-populate
/// semantics with a tighter startup bound.
pub async fn ensure_models_dev_catalog() {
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
        pool_idle_timeout: Some(std::time::Duration::from_secs(15)),
        skip_tls_verify: false,
        force_tls12: jeikcode_config::tls::should_cap_url(MODELS_DEV_URL),
        user_agent: Some("jeikcode".to_string()),
        ..Default::default()
    };
    let Ok(client) = crate::http_pool::shared_http_client(&spec) else {
        return;
    };
    let Ok(response) = client.get(MODELS_DEV_URL).send().await else {
        return;
    };
    if !response.status().is_success() {
        return;
    }
    let Ok(bytes) = response.bytes().await else {
        return;
    };
    if serde_json::from_slice::<Catalog>(&bytes).is_err() {
        return;
    }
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
    // Another process may have completed the same refresh while this request
    // was in flight. Keep its fresh cache instead of replacing it again.
    if cache_is_fresh(&path, SystemTime::now()) {
        return;
    }
    let temporary = path.with_extension(format!("json.{}.tmp", std::process::id()));
    if fs::write(&temporary, &bytes).is_ok() {
        replace_cache_file(&temporary, &path);
    }
}

/// Refresh the optional pricing catalog without putting metadata I/O on a
/// caller's startup critical path.
///
/// The task is deliberately detached: callers continue using the existing
/// cache (including a stale cache) while this best-effort refresh runs. The
/// process-wide `REFRESHING` guard inside [`ensure_models_dev_catalog`] keeps
/// concurrent CLI/daemon startup paths from issuing duplicate requests.
pub fn spawn_models_dev_catalog_refresh() {
    tokio::spawn(async {
        ensure_models_dev_catalog().await;
    });
}

/// Resolve a price from the current disk cache.
///
/// Provider ID is preferred. If it does not identify a catalog provider, an
/// official API URL may identify exactly one provider. Arbitrary proxy URLs are
/// deliberately not inferred from the model name.
pub fn resolve_models_dev_pricing(
    provider_id: &str,
    base_url: &str,
    model_id: &str,
) -> Option<CatalogPricing> {
    with_parsed_cache(|cache| {
        resolve_from_catalog(&cache.catalog, provider_id, base_url, model_id)
    })?
}

fn with_parsed_cache<T>(read: impl FnOnce(&ParsedCache) -> T) -> Option<T> {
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
    if let Some(cached) = parsed.as_ref() {
        if cached.modified == modified && cached.len == len {
            return Some(read(cached));
        }
    }
    let bytes = fs::read(path).ok()?;
    let catalog: Catalog = serde_json::from_slice(&bytes).ok()?;
    let cache = ParsedCache {
        modified,
        len,
        catalog,
        capabilities: OnceLock::new(),
    };
    let result = read(&cache);
    *parsed = Some(cache);
    Some(result)
}

fn resolve_from_catalog(
    catalog: &Catalog,
    provider_id: &str,
    base_url: &str,
    model_id: &str,
) -> Option<CatalogPricing> {
    let provider = if !base_url.trim().is_empty() {
        let requested = normalize_api_url(base_url)?;
        let mut matches = catalog.values().filter(|item| {
            let Some(model) = find_model(item, model_id) else {
                return false;
            };
            item.api.as_deref().and_then(normalize_api_url) == Some(requested.clone())
                || model
                    .provider
                    .as_ref()
                    .and_then(|provider| provider.api.as_deref())
                    .and_then(normalize_api_url)
                    == Some(requested.clone())
        });
        let first = matches.next()?;
        matches.next().is_none().then_some(first)?
    } else {
        catalog
            .get(provider_id)
            .or_else(|| catalog.values().find(|item| item.id == provider_id))?
    };
    let model = find_model(provider, model_id)?;
    let cost = model.cost.as_ref()?;
    let pricing = CatalogPricing {
        input_per_million: cost.input,
        output_per_million: cost.output,
        cached_input_per_million: cost.cache_read.unwrap_or(cost.input),
    };
    [
        pricing.input_per_million,
        pricing.output_per_million,
        pricing.cached_input_per_million,
    ]
    .into_iter()
    .all(|value| value.is_finite() && value >= 0.0)
    .then_some(pricing)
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

#[derive(Debug, Clone)]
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

fn input_has_modality(input: &[String], expected: &str) -> bool {
    input.iter().any(|kind| kind.eq_ignore_ascii_case(expected))
}

fn input_has_rich_media(input: &[String]) -> bool {
    input.iter().any(|kind| {
        kind.eq_ignore_ascii_case("pdf")
            || kind.eq_ignore_ascii_case("document")
            || kind.eq_ignore_ascii_case("file")
    })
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
    fn build(catalog: &Catalog) -> Self {
        let mut votes: HashMap<String, ModelVotes> = HashMap::new();
        let mut dates: HashMap<String, String> = HashMap::new();
        let mut seen: HashSet<(String, String)> = HashSet::new();
        let mut providers: Vec<_> = catalog.iter().collect();
        providers.sort_by(|a, b| a.0.cmp(b.0));

        for (provider_id, provider) in providers.iter().copied() {
            for (map_key, model) in &provider.models {
                let raw_id = if model.id.is_empty() {
                    map_key
                } else {
                    &model.id
                };
                let key = normalize_model_id_for_catalog(raw_id);
                if matches!(key.as_str(), "auto" | "default" | "free") {
                    continue;
                }
                if !seen.insert((provider_id.clone(), key.clone())) {
                    continue;
                }
                let vote = votes.entry(key.clone()).or_default();
                if let Some(date) = model.release_date.as_ref().filter(|date| !date.is_empty()) {
                    let entry = dates.entry(key.clone()).or_default();
                    if entry.as_str() < date.as_str() {
                        *entry = date.clone();
                    }
                }
                if let Some(limit) = model.limit.as_ref() {
                    let mut context = limit.input.filter(|value| *value >= 2048);
                    if context.is_none() {
                        context = limit.context.filter(|value| *value >= 2048);
                    }
                    if let (Some(input), Some(window)) = (context, limit.context) {
                        if window >= 2048 && input > window {
                            context = Some(window);
                        }
                    }
                    if let Some(context) = context {
                        *vote.context.entry(context).or_default() += 1;
                    }
                    if let Some(output) = limit.output.filter(|value| *value > 0) {
                        *vote.output.entry(output).or_default() += 1;
                    }
                }
                if let Some(modalities) = model.modalities.as_ref() {
                    if let Some(input) = modalities.input.as_ref() {
                        if input_has_modality(input, "image") {
                            vote.image_yes += 1;
                        } else {
                            vote.image_no += 1;
                        }
                        if input_has_modality(input, "video") {
                            vote.video_yes += 1;
                        } else {
                            vote.video_no += 1;
                        }
                        if input_has_modality(input, "audio") {
                            vote.audio_yes += 1;
                        } else {
                            vote.audio_no += 1;
                        }
                        if input_has_rich_media(input) {
                            vote.rich_media_yes += 1;
                        } else {
                            vote.rich_media_no += 1;
                        }
                    }
                }
                if let Some(reasoning) = model.reasoning {
                    if reasoning {
                        vote.reasoning_yes += 1;
                    } else {
                        vote.reasoning_no += 1;
                    }
                }
                let levels: Vec<String> = model
                    .reasoning_options
                    .iter()
                    .filter(|option| option.kind == "effort")
                    .flat_map(|option| option.values.iter().flatten().cloned())
                    .map(|value| value.trim().to_ascii_lowercase())
                    .filter(|value| !value.is_empty())
                    .collect::<HashSet<_>>()
                    .into_iter()
                    .collect();
                if !levels.is_empty() {
                    let mut levels = levels;
                    levels.sort();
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
        for (_provider_id, provider) in providers.iter().copied() {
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
                    model.id.as_str()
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
        // This keeps real names such as `deepseek-chat` intact.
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

/// Resolve a capability recommendation for one model id. This reads only the
/// local models.dev cache and never performs network I/O.
pub fn resolve_model_capabilities(
    model_id: &str,
    vendor: Option<&UpstreamModel>,
) -> ModelCapabilities {
    with_parsed_cache(|cache| {
        let index = cache
            .capabilities
            .get_or_init(|| CapabilityIndex::build(&cache.catalog));
        resolve_with_index(index, model_id, vendor)
    })
    .unwrap_or_else(|| resolve_with_index(&CapabilityIndex::default(), model_id, vendor))
}

fn resolve_with_index(
    index: &CapabilityIndex,
    model_id: &str,
    vendor: Option<&UpstreamModel>,
) -> ModelCapabilities {
    let mut result = ModelCapabilities::default();
    let catalog = index.lookup(model_id);

    if let Some(context) = vendor
        .and_then(|model| model.context_window)
        .filter(|context| *context >= 2048)
    {
        result.context_window = Some(context);
        result.context_window_source = CapabilitySource::VendorList;
    } else if let Some(context) = catalog.and_then(|model| model.context_window) {
        result.context_window = Some(context);
        result.context_window_source = CapabilitySource::ModelsDev;
    } else if let Some(context) = context_window_from_model_name(model_id) {
        result.context_window = Some(context);
        result.context_window_source = CapabilitySource::NameInference;
    }

    if let Some(output) = vendor.and_then(|model| model.max_output_tokens) {
        result.max_output_tokens = Some(output);
        result.max_output_tokens_source = CapabilitySource::VendorList;
    } else if let Some(output) = catalog.and_then(|model| model.max_output_tokens) {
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
    } else {
        if let Some(images) = catalog.and_then(|model| model.supports_vision) {
            result.supports_vision = Some(images);
            result.supports_vision_source = CapabilitySource::ModelsDev;
        }
        if let Some(video) = catalog.and_then(|model| model.supports_video) {
            result.supports_video = Some(video);
            result.supports_video_source = CapabilitySource::ModelsDev;
        }
        if let Some(audio) = catalog.and_then(|model| model.supports_audio) {
            result.supports_audio = Some(audio);
            result.supports_audio_source = CapabilitySource::ModelsDev;
        }
        if let Some(rich_media) = catalog.and_then(|model| model.supports_rich_media) {
            result.supports_rich_media = Some(rich_media);
            result.supports_rich_media_source = CapabilitySource::ModelsDev;
        }
    }

    if let Some(reasoning) = vendor.and_then(|model| model.reasoning_model) {
        result.reasoning_model = Some(reasoning);
        result.reasoning_model_source = CapabilitySource::VendorList;
    } else if let Some(reasoning) = catalog.and_then(|model| model.reasoning_model) {
        result.reasoning_model = Some(reasoning);
        result.reasoning_model_source = CapabilitySource::ModelsDev;
    }

    if let Some(levels) = vendor
        .and_then(|model| model.reasoning_levels.as_ref())
        .filter(|levels| !levels.is_empty())
    {
        result.reasoning_levels = Some(levels.clone());
        result.reasoning_levels_source = CapabilitySource::VendorList;
    } else if let Some(levels) = catalog.and_then(|model| model.reasoning_levels.as_ref()) {
        result.reasoning_levels = Some(levels.clone());
        result.reasoning_levels_source = CapabilitySource::ModelsDev;
    } else if let Some(levels) = index.family_levels(model_id) {
        result.reasoning_levels = Some(levels.to_vec());
        result.reasoning_levels_source = CapabilitySource::NameInference;
    }

    result
}

fn find_model<'a>(provider: &'a CatalogProvider, model_id: &str) -> Option<&'a CatalogModel> {
    provider
        .models
        .get(model_id)
        .or_else(|| provider.models.values().find(|item| item.id == model_id))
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
    let fresh = fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|modified| now.duration_since(modified).ok())
        .is_some_and(|age| age < CACHE_TTL);
    fresh
        && fs::read(path)
            .ok()
            .is_some_and(|bytes| serde_json::from_slice::<Catalog>(&bytes).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        serde_json::from_str(
            r#"{
              "deepseek": {
                "id": "deepseek",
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
                "api": "https://other.example/v1",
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
        std::fs::write(&path, r#"{"deepseek":{"id":"deepseek","models":{}}}"#).unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();

        assert!(cache_is_fresh(&path, modified + Duration::from_secs(1)));
        assert!(!cache_is_fresh(
            &path,
            modified + CACHE_TTL + Duration::from_secs(1)
        ));

        std::fs::write(&path, b"{not-json").unwrap();
        assert!(!cache_is_fresh(&path, SystemTime::now()));
    }

    #[test]
    fn capability_index_votes_across_providers() {
        let catalog: Catalog = serde_json::from_str(
            r#"{
              "a": {"id":"a","models":{"shared":{"id":"shared","limit":{"context":128000,"input":128000,"output":32000},"modalities":{"input":["text","image"]},"reasoning":true,"reasoning_options":[{"type":"effort","values":["low","high"]}],"release_date":"2026-01-01"}}},
              "b": {"id":"b","models":{"shared":{"id":"shared","limit":{"context":128000,"output":64000},"modalities":{"input":["text","image"]},"reasoning":true,"reasoning_options":[{"type":"effort","values":["low","high"]}],"release_date":"2026-02-01"}}},
              "c": {"id":"c","models":{"shared":{"id":"shared","limit":{"context":200000,"output":64000},"modalities":{"input":["text"]},"reasoning":false}}}
            }"#,
        )
        .unwrap();
        let index = CapabilityIndex::build(&catalog);
        let result = resolve_with_index(&index, "vendor/shared", None);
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
        let catalog: Catalog = serde_json::from_str(
            r#"{"a":{"id":"a","models":{"m":{"id":"m","limit":{"context":128000,"output":64000},"modalities":{"input":["text","image"]},"reasoning":true}}}}"#,
        )
        .unwrap();
        let index = CapabilityIndex::build(&catalog);
        let vendor = UpstreamModel {
            id: "m".into(),
            name: None,
            context_window: Some(100_000),
            max_output_tokens: Some(200_000),
            input_modalities: Some(vec!["text".into()]),
            output_modalities: None,
            reasoning_levels: Some(Vec::new()),
            reasoning_model: Some(false),
        };
        let result = resolve_with_index(&index, "m", Some(&vendor));
        assert_eq!(result.context_window, Some(100_000));
        assert_eq!(result.max_output_tokens, Some(100_000));
        assert_eq!(result.supports_vision, Some(false));
        assert_eq!(result.reasoning_model, Some(false));
        assert_eq!(result.context_window_source, CapabilitySource::VendorList);
        assert_eq!(
            result.max_output_tokens_source,
            CapabilitySource::VendorList
        );
        assert_eq!(result.supports_vision_source, CapabilitySource::VendorList);
        assert_eq!(result.supports_video, Some(false));
        assert_eq!(result.supports_audio, Some(false));
        assert_eq!(result.supports_rich_media, Some(false));
    }

    #[test]
    fn capability_resolution_tracks_video_audio_and_rich_media_modalities() {
        let catalog: Catalog = serde_json::from_str(
            r#"{
                "a":{"id":"a","models":{"omni":{"id":"omni","modalities":{"input":["text","image","video","audio","pdf"]}}}},
                "b":{"id":"b","models":{"omni":{"id":"omni","modalities":{"input":["text","image","video","audio","document"]}}}},
                "c":{"id":"c","models":{"omni":{"id":"omni","modalities":{"input":["text","image"]}}}}
            }"#,
        )
        .unwrap();
        let index = CapabilityIndex::build(&catalog);
        let from_catalog = resolve_with_index(&index, "omni", None);
        assert_eq!(from_catalog.supports_vision, Some(true));
        assert_eq!(from_catalog.supports_video, Some(true));
        assert_eq!(from_catalog.supports_audio, Some(true));
        assert_eq!(from_catalog.supports_rich_media, Some(true));
        assert_eq!(
            from_catalog.supports_rich_media_source,
            CapabilitySource::ModelsDev
        );

        let vendor = UpstreamModel {
            id: "omni".into(),
            input_modalities: Some(vec!["text".into(), "file".into()]),
            ..Default::default()
        };
        let from_vendor = resolve_with_index(&index, "omni", Some(&vendor));
        assert_eq!(from_vendor.supports_video, Some(false));
        assert_eq!(from_vendor.supports_audio, Some(false));
        assert_eq!(from_vendor.supports_rich_media, Some(true));
        assert_eq!(
            from_vendor.supports_rich_media_source,
            CapabilitySource::VendorList
        );
    }

    #[test]
    fn relay_prefix_and_family_levels_are_fallbacks() {
        let catalog: Catalog = serde_json::from_str(
            r#"{"a":{"id":"a","models":{"deepseek-v4-1-flash":{"id":"deepseek-v4-1-flash","reasoning":true,"reasoning_options":[{"type":"effort","values":["low","high"]}],"release_date":"2026-01-01"}}}}"#,
        )
        .unwrap();
        let index = CapabilityIndex::build(&catalog);
        let direct = resolve_with_index(&index, "claude-deepseek-v4.1-flash", None);
        assert_eq!(
            direct.reasoning_levels,
            Some(vec!["high".into(), "low".into()])
        );
        assert_eq!(direct.reasoning_levels_source, CapabilitySource::ModelsDev);
        let kin = resolve_with_index(&index, "deepseek-v4-2-flash", None);
        assert_eq!(
            kin.reasoning_levels,
            Some(vec!["high".into(), "low".into()])
        );
        assert_eq!(kin.reasoning_levels_source, CapabilitySource::NameInference);
    }

    #[test]
    fn canonical_alias_and_name_window_are_supported() {
        let catalog: Catalog = serde_json::from_str(
            r#"{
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
        let canonical = resolve_with_index(&index, "deepseek-v4-1-flash", None);
        assert_eq!(canonical.context_window, Some(1_000_000));
        let named = resolve_with_index(&index, "qwen-3.8-27b-128k", None);
        assert_eq!(named.context_window, Some(128_000));
        assert_eq!(named.context_window_source, CapabilitySource::NameInference);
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
}
