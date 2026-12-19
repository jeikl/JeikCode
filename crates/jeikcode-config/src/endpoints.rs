//! Every server address the client talks to, resolved in one place.
//!
//! These addresses used to be `const`s spread across eight crates, so running
//! against anything other than the hosted service meant editing source in eight
//! places. Each one keeps its current value as the default and gains an env
//! override.
//!
//! # Resolution
//!
//! Each address is its own variable holding a **complete URL** — there is
//! deliberately no single "domain" knob that the rest are derived from. A
//! self-hosted deployment is not obliged to mirror the hosted service's
//! subdomain layout: its auth broker might be `sso.corp.example`, its gateway
//! `ai.corp.example/v1`, its mirror an IP and port. Deriving those from one
//! root would only work for a deployment that copied our naming.
//!
//! With nothing set, every address is byte-identical to the const it replaced —
//! [`tests::nothing_configured_keeps_the_hosted_addresses`] pins that, so this
//! is additive and carries no behaviour change.
//!
//! # Scope
//!
//! Addresses, plus the two settings that only make sense beside them:
//! [`relay_enabled`] (a deployment with no relay to reach) and
//! [`codingplan_provider_prefix`] (the name its CodingPlan entries carry).
//!
//! Being one module is the point: a distribution retargets a build by
//! replacing this file, so anything it needs to change belongs here rather
//! than scattered across the crates that consume it.

use std::sync::OnceLock;

/// Address overrides. Each takes a complete URL.
pub const PLATFORM_SERVER_ENV: &str = "JEIKCODE_PLATFORM_SERVER";
pub const CODINGPLAN_API_BASE_ENV: &str = "JEIKCODE_CODINGPLAN_API_BASE";
pub const CODINGPLAN_LLM_BASE_URL_ENV: &str = "JEIKCODE_CODINGPLAN_LLM_BASE_URL";
pub const UPDATE_MANIFEST_URL_ENV: &str = "JEIKCODE_UPDATE_MANIFEST_URL";
pub const UPDATE_DOWNLOAD_BASE_ENV: &str = "JEIKCODE_UPDATE_DOWNLOAD_BASE";
pub const UPDATE_MIRROR_ENV: &str = "JEIKCODE_MIRROR";
pub const DESKTOP_DOWNLOAD_URL_ENV: &str = "JEIKCODE_DESKTOP_DOWNLOAD_URL";
pub const RELAY_URL_ENV: &str = "JEIKCODE_APP_RELAY";

/// Whether `/app` remote access is offered. Defaults to on.
pub const ENABLE_RELAY_ENV: &str = "JEIKCODE_ENABLE_RELAY";

/// Overrides the prefix CodingPlan provider keys are written with.
pub const CODINGPLAN_PROVIDER_PREFIX_ENV: &str = "JEIKCODE_CODINGPLAN_PROVIDER_PREFIX";

/// Hosts to treat as first-party, comma-separated. **Replaces** the default
/// set rather than adding to it: a deployment that has moved off the hosted
/// service should stop trusting it, not accumulate both.
pub const TRUSTED_HOSTS_ENV: &str = "JEIKCODE_TRUSTED_HOSTS";

// ---------------------------------------------------------------------------
// Hosted-service addresses
//
// The values these call sites used to hardcode. They remain the default, so a
// build with nothing configured behaves exactly as before.
// ---------------------------------------------------------------------------

const HOSTED_PLATFORM_SERVER: &str = "";
const HOSTED_CODINGPLAN_API_BASE: &str = "";
const HOSTED_CODINGPLAN_LLM_BASE_URL: &str = "";
/// Release asset, same idea as Antigravity's `updater.json`. Not a file on
/// `main`, so publishing does not add a commit downstream must pull.
/// Uses official GitHub Releases by default (overridable via `JEIKCODE_MIRROR`).
const HOSTED_UPDATE_MANIFEST_URL: &str =
    "https://github.com/jeikl/JeikCode/releases/latest/download/latest.json";
const HOSTED_UPDATE_DOWNLOAD_BASE: &str = "https://github.com/jeikl/JeikCode/releases/download";
const FALLBACK_UPDATE_MANIFEST_URL: &str =
    "https://github.com/jeikl/JeikCode/releases/latest/download/latest.json";
const FALLBACK_UPDATE_DOWNLOAD_BASE: &str = "https://github.com/jeikl/JeikCode/releases/download";
const HOSTED_DESKTOP_DOWNLOAD_URL: &str = "https://github.com/jeikl/JeikCode/releases";

pub const BUILTIN_UPDATE_MIRRORS: &[&str] = &[
    "https://v4.gh-proxy.org",
    "https://gh-proxy.org",
    "https://v6.gh-proxy.org",
    "https://g.blfrp.cn",
];
pub const DEFAULT_CHINA_MIRROR: &str = "https://v4.gh-proxy.org";
const HOSTED_RELAY_URL: &str = "";
const HOSTED_TRUSTED_DOMAINS: &[&str] = &[];
/// Prefix for CodingPlan provider keys. User-visible: it is the selection id in
/// the model picker's left column and the account label in its right one, so a
/// build serving its own gateway wants it to say something else.
const HOSTED_CODINGPLAN_PROVIDER_PREFIX: &str = "JeikCode";
/// Narrower than [`HOSTED_TRUSTED_DOMAINS`], and deliberately so: the TLS-1.2
/// fallback has only ever applied to `api.github.com/JeikCode/JeikCode`, not to github.com/JeikCode/JeikCode at
/// large. Listing the full host here matches that exactly — it has no
/// subdomains of its own for the suffix rule to widen.
const HOSTED_TLS_FALLBACK_DOMAINS: &[&str] = &[];

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn env_var_dual(key: &str) -> Option<String> {
    if let Some(rest) = key.strip_prefix("JEIKCODE_") {
        let jeik_key = format!("JEIKCODE_{rest}");
        if let Ok(v) = std::env::var(&jeik_key) {
            if !v.trim().is_empty() {
                return Some(v);
            }
        }
    }
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

/// Read `key`, treating whitespace-only as unset and stripping a trailing `/`
/// so callers can concatenate `"{base}/path"` without doubling the separator.
fn env_url(key: &str) -> Option<String> {
    env_var_dual(key)
        .map(|v| v.trim().trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty())
}

/// Resolve one address: the override if set, else the hosted default.
///
/// Every accessor caches its result, so within one process all URL-derived work
/// targets the same host even if the environment mutates mid-flight — a login
/// flow that resolved a host at step 1 must not land on a different box at
/// step 3.
fn resolve(key: &str, hosted: &str) -> String {
    env_url(key).unwrap_or_else(|| hosted.to_string())
}

/// Parse a boolean switch. Anything unrecognised is `None` so the caller keeps
/// its own default rather than guessing at a typo's intent.
fn env_bool(key: &str) -> Option<bool> {
    let raw = env_var_dual(key)?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Split a comma-separated env list, trimming entries and dropping blanks.
fn split_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn raw_env_dual(key: &str) -> Option<String> {
    if let Some(rest) = key.strip_prefix("JEIKCODE_") {
        let jeik_key = format!("JEIKCODE_{rest}");
        if let Ok(v) = std::env::var(&jeik_key) {
            return Some(v);
        }
    }
    std::env::var(key).ok()
}

/// A list-valued setting: the env value replaces the default when the variable
/// is present, including when it is empty.
fn resolve_list(key: &str, hosted: &[&str]) -> Vec<String> {
    match raw_env_dual(key) {
        Some(raw) => split_list(&raw),
        None => hosted.iter().map(|s| s.to_string()).collect(),
    }
}

// ---------------------------------------------------------------------------
// Addresses
// ---------------------------------------------------------------------------

/// Auth broker base — serves `/auth/login`, `/auth/check`, `/auth/token` and
/// `/oauth/refresh`. The client secret stays on the broker.
pub fn platform_server() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| resolve(PLATFORM_SERVER_ENV, HOSTED_PLATFORM_SERVER))
}

/// CodingPlan REST control plane, including the API version segment.
pub fn codingplan_api_base() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| resolve(CODINGPLAN_API_BASE_ENV, HOSTED_CODINGPLAN_API_BASE))
}

/// OpenAI-compatible LLM gateway for CodingPlan-managed providers. The
/// `models-v2` payload may override this per model.
pub fn codingplan_llm_base_url() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| resolve(CODINGPLAN_LLM_BASE_URL_ENV, HOSTED_CODINGPLAN_LLM_BASE_URL))
}

fn apply_mirror_to_url(mirror: &str, raw_url: &str) -> String {
    let trimmed = mirror.trim().trim_end_matches('/');
    if trimmed.contains("{url}") {
        return trimmed.replace("{url}", raw_url);
    }
    if trimmed.ends_with("/releases") || trimmed.contains("/releases/") {
        if let Some(rest) = raw_url.strip_prefix("https://github.com/jeikl/JeikCode/releases") {
            return format!("{trimmed}{rest}");
        }
    }
    format!("{trimmed}/{raw_url}")
}

/// Version manifest (`latest.json`) for self-update.
pub fn update_manifest_url() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| {
        if let Some(v) = env_url(UPDATE_MANIFEST_URL_ENV) {
            return v;
        }
        if let Some(mirror) = env_url(UPDATE_MIRROR_ENV) {
            return apply_mirror_to_url(&mirror, FALLBACK_UPDATE_MANIFEST_URL);
        }
        HOSTED_UPDATE_MANIFEST_URL.to_string()
    })
}

/// Base for release binary downloads; the updater appends `/<version>/<asset>`.
pub fn update_download_base() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| {
        if let Some(v) = env_url(UPDATE_DOWNLOAD_BASE_ENV) {
            return v;
        }
        if let Some(mirror) = env_url(UPDATE_MIRROR_ENV) {
            return apply_mirror_to_url(&mirror, FALLBACK_UPDATE_DOWNLOAD_BASE);
        }
        HOSTED_UPDATE_DOWNLOAD_BASE.to_string()
    })
}

/// Official GitHub fallback manifest URL when the primary mirror is unreachable.
pub fn fallback_update_manifest_url() -> &'static str {
    FALLBACK_UPDATE_MANIFEST_URL
}

/// Official GitHub fallback download base when the primary mirror is unreachable.
pub fn fallback_update_download_base() -> &'static str {
    FALLBACK_UPDATE_DOWNLOAD_BASE
}

pub fn normalize_mirror_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return None;
    };
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return None;
    }
    Some(trimmed.to_string())
}

pub fn canonical_builtin_mirror(raw: &str) -> Option<&'static str> {
    let norm = normalize_mirror_url(raw)?;
    BUILTIN_UPDATE_MIRRORS
        .iter()
        .copied()
        .find(|builtin| builtin.eq_ignore_ascii_case(&norm))
}

pub fn is_builtin_mirror(raw: &str) -> bool {
    canonical_builtin_mirror(raw).is_some()
}

/// Resolve active `(manifest_url, download_base)` dynamically without permanent `OnceLock`
/// pinning, so WebUI/CLI mirror changes and installer writes take effect immediately.
/// Precedence: explicit URL env > `JEIKCODE_MIRROR` env > config explicit URL >
/// config `(update_region, update_mirror)` > official GitHub defaults.
pub fn resolve_effective_update_endpoints(cfg: Option<&crate::Config>) -> (String, String) {
    let env_manifest = env_url(UPDATE_MANIFEST_URL_ENV);
    let env_base = env_url(UPDATE_DOWNLOAD_BASE_ENV);
    let env_mirror = env_url(UPDATE_MIRROR_ENV);

    let mut manifest = if let Some(v) = env_manifest {
        v
    } else if let Some(ref mirror) = env_mirror {
        apply_mirror_to_url(mirror, FALLBACK_UPDATE_MANIFEST_URL)
    } else if let Some(v) = cfg.and_then(|c| {
        c.update_manifest_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }) {
        v
    } else if cfg
        .and_then(|c| c.update_region.as_deref())
        .is_some_and(|r| r.trim().eq_ignore_ascii_case("china"))
    {
        let mirror = cfg
            .and_then(|c| c.update_mirror.as_deref())
            .and_then(normalize_mirror_url)
            .unwrap_or_else(|| DEFAULT_CHINA_MIRROR.to_string());
        apply_mirror_to_url(&mirror, FALLBACK_UPDATE_MANIFEST_URL)
    } else {
        HOSTED_UPDATE_MANIFEST_URL.to_string()
    };

    let download_base = if let Some(v) = env_base {
        v
    } else if let Some(ref mirror) = env_mirror {
        apply_mirror_to_url(mirror, FALLBACK_UPDATE_DOWNLOAD_BASE)
    } else if let Some(v) = cfg.and_then(|c| {
        c.update_download_base
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }) {
        v
    } else if cfg
        .and_then(|c| c.update_region.as_deref())
        .is_some_and(|r| r.trim().eq_ignore_ascii_case("china"))
    {
        let mirror = cfg
            .and_then(|c| c.update_mirror.as_deref())
            .and_then(normalize_mirror_url)
            .unwrap_or_else(|| DEFAULT_CHINA_MIRROR.to_string());
        apply_mirror_to_url(&mirror, FALLBACK_UPDATE_DOWNLOAD_BASE)
    } else {
        HOSTED_UPDATE_DOWNLOAD_BASE.to_string()
    };

    manifest = manifest.trim_end_matches('/').to_string();
    (manifest, download_base.trim_end_matches('/').to_string())
}

pub fn effective_update_manifest_url() -> String {
    let cfg = crate::Config::load(&crate::Config::default_path()).ok();
    resolve_effective_update_endpoints(cfg.as_ref()).0
}

pub fn effective_update_download_base() -> String {
    let cfg = crate::Config::load(&crate::Config::default_path()).ok();
    resolve_effective_update_endpoints(cfg.as_ref()).1
}

/// Rewrite a GitHub Release download URL to route through the active configured
/// mirror/download base when applicable.
pub fn rewrite_github_release_url(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    if let Some(rest) = trimmed.strip_prefix(FALLBACK_UPDATE_DOWNLOAD_BASE) {
        let base = effective_update_download_base();
        return format!("{}{}", base.trim_end_matches('/'), rest);
    }
    if trimmed == FALLBACK_UPDATE_MANIFEST_URL {
        return effective_update_manifest_url();
    }
    trimmed.to_string()
}

/// Currently active GitHub mirror URL, if any.
///
/// Precedence matches the updater: `JEIKCODE_MIRROR` env > config
/// `(update_region = "china", update_mirror)` > `DEFAULT_CHINA_MIRROR`.
/// Returns `None` in the global/direct region so callers fall back to GitHub.
pub fn active_update_mirror() -> Option<String> {
    if let Some(mirror) = env_url(UPDATE_MIRROR_ENV) {
        return Some(mirror);
    }
    crate::Config::load(&crate::Config::default_path())
        .ok()
        .and_then(|cfg| {
            if !cfg
                .update_region
                .as_deref()
                .is_some_and(|r| r.trim().eq_ignore_ascii_case("china"))
            {
                return None;
            }
            Some(
                cfg.update_mirror
                    .as_deref()
                    .and_then(normalize_mirror_url)
                    .unwrap_or_else(|| DEFAULT_CHINA_MIRROR.to_string()),
            )
        })
}

fn mirror_candidate_urls_for(mirror: Option<&str>, raw_url: &str) -> Vec<String> {
    let trimmed = raw_url.trim();
    let mut urls = Vec::new();
    if trimmed.is_empty() {
        return urls;
    }
    if let Some(mirror) = mirror.map(str::trim).filter(|m| !m.is_empty()) {
        let wrapped = apply_mirror_to_url(mirror, trimmed);
        if wrapped != trimmed {
            urls.push(wrapped);
        }
    }
    if !urls.iter().any(|u| u == trimmed) {
        urls.push(trimmed.to_string());
    }
    urls
}

/// Candidate URLs for a GitHub-hosted resource (API / raw / release asset):
/// prefers the active configured mirror, then falls back to GitHub directly.
pub fn update_mirror_candidate_urls(raw_url: &str) -> Vec<String> {
    mirror_candidate_urls_for(active_update_mirror().as_deref(), raw_url)
}

/// Candidate URLs for a raw GitHub file (`raw.githubusercontent.com/...`).
/// Shares the same mirror preference as all other update requests.
pub fn github_raw_candidate_urls(raw_url: &str) -> Vec<String> {
    update_mirror_candidate_urls(raw_url)
}

/// Persisted region & mirror preference surfaced to WebUI, CLI, and installers.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UpdateSourcePreference {
    pub region: String,
    pub mirror: String,
    pub custom_mirrors: Vec<String>,
}

fn sanitize_custom_mirrors(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: Vec<String> = BUILTIN_UPDATE_MIRRORS
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    for item in raw {
        let Some(norm) = normalize_mirror_url(item) else {
            continue;
        };
        let lower = norm.to_ascii_lowercase();
        if seen.contains(&lower) {
            continue;
        }
        seen.push(lower);
        out.push(norm);
    }
    out
}

pub fn update_source_preference_from_config(cfg: &crate::Config) -> UpdateSourcePreference {
    let custom_mirrors = sanitize_custom_mirrors(&cfg.update_custom_mirrors);
    let region = if cfg
        .update_region
        .as_deref()
        .is_some_and(|r| r.trim().eq_ignore_ascii_case("china"))
    {
        "china".to_string()
    } else {
        "global".to_string()
    };
    let mirror = cfg
        .update_mirror
        .as_deref()
        .and_then(|raw| {
            canonical_builtin_mirror(raw)
                .map(str::to_string)
                .or_else(|| normalize_mirror_url(raw))
        })
        .unwrap_or_else(|| DEFAULT_CHINA_MIRROR.to_string());
    UpdateSourcePreference {
        region,
        mirror,
        custom_mirrors,
    }
}

pub fn get_update_source_preference() -> UpdateSourcePreference {
    if let Ok(cfg) = crate::Config::load(&crate::Config::default_path()) {
        return update_source_preference_from_config(&cfg);
    }
    UpdateSourcePreference {
        region: "global".to_string(),
        mirror: DEFAULT_CHINA_MIRROR.to_string(),
        custom_mirrors: Vec::new(),
    }
}

pub fn save_update_source_preference(
    region: &str,
    mirror: Option<&str>,
    custom_mirrors: Option<Vec<String>>,
) -> anyhow::Result<UpdateSourcePreference> {
    let norm_region = if region.trim().eq_ignore_ascii_case("china") {
        "china".to_string()
    } else {
        "global".to_string()
    };

    let mut saved = UpdateSourcePreference {
        region: norm_region.clone(),
        mirror: DEFAULT_CHINA_MIRROR.to_string(),
        custom_mirrors: Vec::new(),
    };

    crate::store::ConfigStore::default_store().update(|cfg| {
        let mut custom = match custom_mirrors.clone() {
            Some(list) => sanitize_custom_mirrors(&list),
            None => sanitize_custom_mirrors(&cfg.update_custom_mirrors),
        };
        let requested_mirror = mirror
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(cfg.update_mirror.as_deref());
        let resolved_mirror = if let Some(raw_m) = requested_mirror {
            if let Some(builtin) = canonical_builtin_mirror(raw_m) {
                builtin.to_string()
            } else if let Some(norm) = normalize_mirror_url(raw_m) {
                if !custom.iter().any(|c| c.eq_ignore_ascii_case(&norm)) {
                    custom.push(norm.clone());
                }
                norm
            } else {
                anyhow::bail!("Invalid mirror URL '{raw_m}'. Expected http:// or https:// URL.");
            }
        } else {
            DEFAULT_CHINA_MIRROR.to_string()
        };

        cfg.update_region = Some(norm_region.clone());
        cfg.update_mirror = Some(resolved_mirror.clone());
        cfg.update_custom_mirrors = custom.clone();
        // Clear stale explicit URL overrides so region/mirror toggle takes effect immediately.
        cfg.update_manifest_url = None;
        cfg.update_download_base = None;

        saved = UpdateSourcePreference {
            region: norm_region.clone(),
            mirror: resolved_mirror,
            custom_mirrors: custom,
        };
        Ok(())
    })?;

    Ok(saved)
}

/// Landing page the `/desktop` command points users at.
pub fn desktop_download_url() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| resolve(DESKTOP_DOWNLOAD_URL_ENV, HOSTED_DESKTOP_DOWNLOAD_URL))
}

/// Relay base URL. Only meaningful when [`relay_enabled`] is true.
pub fn relay_url() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| resolve(RELAY_URL_ENV, HOSTED_RELAY_URL))
}

/// Whether `/app` remote access is offered.
///
/// On by default, so this changes nothing unless asked. A deployment with no
/// relay of its own sets [`ENABLE_RELAY_ENV`] to `0`, which is better than
/// letting `/app` reach an unrelated relay and download a client binary from a
/// host the operator does not run.
pub fn relay_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_bool(ENABLE_RELAY_ENV).unwrap_or(true))
}

/// Prefix that new CodingPlan entries are written with.
///
/// Recognition of already-written keys is a separate question owned by
/// `config::is_codingplan_provider_name`, which keeps accepting the historical
/// prefix whatever this returns — so changing it does not orphan an existing
/// `config.toml`.
pub fn codingplan_provider_prefix() -> &'static str {
    static PREFIX: OnceLock<String> = OnceLock::new();
    PREFIX.get_or_init(|| {
        std::env::var(CODINGPLAN_PROVIDER_PREFIX_ENV)
            .ok()
            .and_then(|raw| normalize_codingplan_prefix(&raw))
            .unwrap_or_else(|| HOSTED_CODINGPLAN_PROVIDER_PREFIX.to_string())
    })
}

/// Accept only what survives as a TOML bare key, since the prefix becomes one.
/// A rejected value falls back to the default rather than producing a config
/// file that cannot be re-read.
fn normalize_codingplan_prefix(raw: &str) -> Option<String> {
    let prefix = raw.trim();
    let is_bare_key = !prefix.is_empty()
        && prefix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    is_bare_key.then(|| prefix.to_string())
}

// ---------------------------------------------------------------------------
// Host trust
// ---------------------------------------------------------------------------

/// A domain list, lowercased with blanks dropped.
fn normalized_list(key: &str, hosted: &[&str]) -> Vec<String> {
    resolve_list(key, hosted)
        .into_iter()
        .map(|d| d.trim_matches('.').to_ascii_lowercase())
        .filter(|d| !d.is_empty())
        .collect()
}

/// Domains whose hosts may receive an OAuth token. Each matches itself and its
/// subdomains.
pub fn trusted_domains() -> &'static [String] {
    static DOMAINS: OnceLock<Vec<String>> = OnceLock::new();
    DOMAINS.get_or_init(|| normalized_list(TRUSTED_HOSTS_ENV, HOSTED_TRUSTED_DOMAINS))
}

/// Whether `host` is `domain` itself or a subdomain of it.
///
/// Label-aware on purpose: the `.` in the suffix check rejects
/// `evilgithub.com/JeikCode/JeikCode`, and requiring `domain` to be a *suffix* rejects
/// `github.com/JeikCode/JeikCode.attacker.test`.
pub fn host_matches_domain(host: &str, domain: &str) -> bool {
    // No trailing-dot normalization: `url` already lowercases a parsed host but
    // keeps `example.com.` distinct, and upstream treated that as untrusted.
    // Widening a trust check is not a change to make in passing.
    let host = host.to_ascii_lowercase();
    let domain = domain.to_ascii_lowercase();
    host == domain || host.ends_with(&format!(".{}", domain))
}

/// Whether `host` belongs to the deployment. Gates OAuth-token injection into
/// git remotes — never widen without weighing token leakage.
pub fn is_trusted_host(host: &str) -> bool {
    trusted_domains()
        .iter()
        .any(|d| host_matches_domain(host, d))
}

/// Hosts eligible for the automatic TLS-1.2 downgrade retry. Follows
/// [`TRUSTED_HOSTS_ENV`] when set; otherwise the narrower hosted set.
fn tls_fallback_domains() -> &'static [String] {
    static DOMAINS: OnceLock<Vec<String>> = OnceLock::new();
    DOMAINS.get_or_init(|| normalized_list(TRUSTED_HOSTS_ENV, HOSTED_TLS_FALLBACK_DOMAINS))
}

/// Whether `raw` is an HTTPS URL on a host we operate.
///
/// HTTPS is mandatory: these URLs carry bearer credentials, so classifying a
/// plaintext URL as first-party would let a misconfigured base URL leak a token.
pub fn is_managed_https_url(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "https" {
        return false;
    }
    url.host_str().is_some_and(|host| {
        tls_fallback_domains()
            .iter()
            .any(|d| host_matches_domain(host, d))
    })
}

/// Parse a user-provided repository or manifest URL into `(manifest_url, download_base)`.
///
/// Supports:
/// - GitHub repo URLs: `https://github.com/owner/repo`, `github.com/owner/repo`, `owner/repo`
/// - Direct raw manifest URLs: `https://raw.githubusercontent.com/owner/repo/main/latest.json`
/// - Custom HTTP(S) URLs: mirrors or internal servers
pub fn parse_custom_update_source(input: &str) -> anyhow::Result<(String, String)> {
    let raw = input.trim();
    if raw.is_empty() {
        anyhow::bail!("Update source URL or repository cannot be empty");
    }

    let trimmed = raw.trim_end_matches('/').trim_end_matches(".git");

    // Case 1: raw.githubusercontent.com URL
    if let Some(pos) = trimmed.find("raw.githubusercontent.com/") {
        let after = &trimmed[pos + "raw.githubusercontent.com/".len()..];
        let segments: Vec<&str> = after.split('/').collect();
        if segments.len() >= 2 {
            let owner = segments[0];
            let repo = segments[1];
            let download_base = format!("https://github.com/{owner}/{repo}/releases/download");
            let manifest_url = if trimmed.ends_with(".json") {
                trimmed.to_string()
            } else {
                format!("{trimmed}/latest.json")
            };
            return Ok((manifest_url, download_base));
        }
    }

    // Case 2: github.com URL
    if let Some(pos) = trimmed.find("github.com/") {
        let after = &trimmed[pos + "github.com/".len()..];
        let segments: Vec<&str> = after.split('/').filter(|s| !s.is_empty()).collect();
        if segments.len() >= 2 {
            let owner = segments[0];
            let repo = segments[1];
            let manifest_url =
                format!("https://github.com/{owner}/{repo}/releases/latest/download/latest.json");
            let download_base = format!("https://github.com/{owner}/{repo}/releases/download");
            return Ok((manifest_url, download_base));
        }
    }

    // Case 3: shorthand `owner/repo` (e.g. `jeikl/JeikCode`)
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        let segments: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
        if segments.len() == 2 && !segments[0].contains('.') {
            let owner = segments[0];
            let repo = segments[1];
            let manifest_url =
                format!("https://github.com/{owner}/{repo}/releases/latest/download/latest.json");
            let download_base = format!("https://github.com/{owner}/{repo}/releases/download");
            return Ok((manifest_url, download_base));
        }
    }

    // Case 4: Custom HTTP(S) URL
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        if trimmed.ends_with(".json") {
            let base = trimmed.rsplit_once('/').map(|(b, _)| b).unwrap_or(trimmed);
            let download_base = format!("{base}/releases/download");
            return Ok((trimmed.to_string(), download_base));
        } else {
            let manifest_url = format!("{trimmed}/latest.json");
            let download_base = format!("{trimmed}/releases/download");
            return Ok((manifest_url, download_base));
        }
    }

    anyhow::bail!(
        "Invalid update source '{input}'. Expected a GitHub repository (e.g. https://github.com/jeikl/JeikCode or jeikl/JeikCode) or an HTTP(S) URL."
    )
}

/// Information about the active update source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSourceInfo {
    pub manifest_url: String,
    pub download_base: String,
    pub is_custom: bool,
    pub source_origin: String,
}

/// Query the currently resolved update source, indicating whether it came from
/// environment variables, persistent config.toml, or the built-in default.
pub fn get_current_update_source() -> UpdateSourceInfo {
    let env_manifest = env_url(UPDATE_MANIFEST_URL_ENV);
    let env_base = env_url(UPDATE_DOWNLOAD_BASE_ENV);
    let env_mirror = env_url(UPDATE_MIRROR_ENV);
    if env_manifest.is_some() || env_base.is_some() || env_mirror.is_some() {
        let (m, d) = resolve_effective_update_endpoints(None);
        return UpdateSourceInfo {
            manifest_url: m,
            download_base: d,
            is_custom: true,
            source_origin: "Environment variables (JEIKCODE_UPDATE_* / JEIKCODE_MIRROR)"
                .to_string(),
        };
    }

    if let Ok(cfg) = crate::Config::load(&crate::Config::default_path()) {
        let cfg_manifest = cfg
            .update_manifest_url
            .as_deref()
            .filter(|s| !s.trim().is_empty());
        let cfg_base = cfg
            .update_download_base
            .as_deref()
            .filter(|s| !s.trim().is_empty());
        let is_china = cfg
            .update_region
            .as_deref()
            .is_some_and(|r| r.trim().eq_ignore_ascii_case("china"));
        if cfg_manifest.is_some() || cfg_base.is_some() || is_china {
            let (m, d) = resolve_effective_update_endpoints(Some(&cfg));
            let origin = if is_china {
                let mirror = cfg.update_mirror.as_deref().unwrap_or(DEFAULT_CHINA_MIRROR);
                format!(
                    "Config file ({}, region: china, mirror: {})",
                    crate::Config::default_path().display(),
                    mirror
                )
            } else {
                format!("Config file ({})", crate::Config::default_path().display())
            };
            return UpdateSourceInfo {
                manifest_url: m,
                download_base: d,
                is_custom: true,
                source_origin: origin,
            };
        }
    }

    UpdateSourceInfo {
        manifest_url: HOSTED_UPDATE_MANIFEST_URL.to_string(),
        download_base: HOSTED_UPDATE_DOWNLOAD_BASE.to_string(),
        is_custom: false,
        source_origin: "Built-in official default".to_string(),
    }
}

/// Set and persist a custom update source into `~/.jeikcode/config.toml`.
pub fn set_custom_update_source(input: &str) -> anyhow::Result<(String, String)> {
    let trimmed = input.trim();
    if trimmed.eq_ignore_ascii_case("global") {
        save_update_source_preference("global", None, None)?;
        return Ok((
            HOSTED_UPDATE_MANIFEST_URL.to_string(),
            HOSTED_UPDATE_DOWNLOAD_BASE.to_string(),
        ));
    }
    if trimmed.eq_ignore_ascii_case("china") {
        let pref = save_update_source_preference("china", None, None)?;
        return Ok((
            apply_mirror_to_url(&pref.mirror, FALLBACK_UPDATE_MANIFEST_URL),
            apply_mirror_to_url(&pref.mirror, FALLBACK_UPDATE_DOWNLOAD_BASE),
        ));
    }
    if let Some(builtin) = canonical_builtin_mirror(trimmed) {
        let pref = save_update_source_preference("china", Some(builtin), None)?;
        return Ok((
            apply_mirror_to_url(&pref.mirror, FALLBACK_UPDATE_MANIFEST_URL),
            apply_mirror_to_url(&pref.mirror, FALLBACK_UPDATE_DOWNLOAD_BASE),
        ));
    }
    let (manifest_url, download_base) = parse_custom_update_source(trimmed)?;
    crate::store::ConfigStore::default_store().update(|cfg| {
        cfg.update_manifest_url = Some(manifest_url.clone());
        cfg.update_download_base = Some(download_base.clone());
        Ok(())
    })?;
    Ok((manifest_url, download_base))
}

/// Reset update source in `~/.jeikcode/config.toml` back to official default.
pub fn reset_update_source() -> anyhow::Result<()> {
    crate::store::ConfigStore::default_store().update(|cfg| {
        cfg.update_manifest_url = None;
        cfg.update_download_base = None;
        cfg.update_region = None;
        cfg.update_mirror = None;
        Ok(())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // The accessors read process env once and cache, so the env-dependent paths
    // are covered through the pure helpers rather than by mutating a variable a
    // parallel test may already have observed.

    #[test]
    fn nothing_configured_keeps_the_hosted_addresses() {
        // The central promise of this module: it is additive. With no variable
        // set, every address is byte-identical to the const it replaced.
        assert_eq!(platform_server(), HOSTED_PLATFORM_SERVER);
        assert_eq!(codingplan_api_base(), HOSTED_CODINGPLAN_API_BASE);
        assert_eq!(codingplan_llm_base_url(), HOSTED_CODINGPLAN_LLM_BASE_URL);
        assert_eq!(update_manifest_url(), HOSTED_UPDATE_MANIFEST_URL);
        assert_eq!(update_download_base(), HOSTED_UPDATE_DOWNLOAD_BASE);
        assert_eq!(desktop_download_url(), HOSTED_DESKTOP_DOWNLOAD_URL);
        assert_eq!(relay_url(), HOSTED_RELAY_URL);
        assert_eq!(
            codingplan_provider_prefix(),
            HOSTED_CODINGPLAN_PROVIDER_PREFIX
        );
        assert!(relay_enabled());
    }

    #[test]
    fn an_override_is_taken_whole_not_derived() {
        // A deployment need not mirror the hosted subdomain layout.
        std::env::set_var(
            "JEIKCODE_TEST_EP_WHOLE",
            "https://sso.corp.example:8443/auth",
        );
        assert_eq!(
            resolve("JEIKCODE_TEST_EP_WHOLE", "https://hosted.test"),
            "https://sso.corp.example:8443/auth"
        );
        std::env::remove_var("JEIKCODE_TEST_EP_WHOLE");
    }

    #[test]
    fn an_unset_override_falls_back_to_the_hosted_address() {
        assert_eq!(
            resolve("JEIKCODE_TEST_EP_ABSENT", "https://hosted.test"),
            "https://hosted.test"
        );
    }

    #[test]
    fn env_url_strips_trailing_slash_and_treats_blank_as_unset() {
        std::env::set_var("JEIKCODE_TEST_EP_URL", "https://x.test/api/v4/");
        assert_eq!(
            env_url("JEIKCODE_TEST_EP_URL").as_deref(),
            Some("https://x.test/api/v4")
        );
        std::env::set_var("JEIKCODE_TEST_EP_URL", "   ");
        assert_eq!(env_url("JEIKCODE_TEST_EP_URL"), None);
        std::env::remove_var("JEIKCODE_TEST_EP_URL");
    }

    #[test]
    fn a_present_list_replaces_the_default_and_may_be_empty() {
        std::env::set_var("JEIKCODE_TEST_EP_LIST", "a.git, b.git");
        assert_eq!(
            resolve_list("JEIKCODE_TEST_EP_LIST", &["hosted.git"]),
            vec!["a.git".to_string(), "b.git".to_string()]
        );
        // Present-but-empty means "none", not "fall back to the default" —
        // this is how a deployment opts out of marketplaces entirely.
        std::env::set_var("JEIKCODE_TEST_EP_LIST", "");
        assert!(resolve_list("JEIKCODE_TEST_EP_LIST", &["hosted.git"]).is_empty());
        std::env::remove_var("JEIKCODE_TEST_EP_LIST");
        assert_eq!(
            resolve_list("JEIKCODE_TEST_EP_LIST", &["hosted.git"]),
            vec!["hosted.git".to_string()]
        );
    }

    #[test]
    fn bool_switch_accepts_common_spellings_and_ignores_junk() {
        std::env::set_var("JEIKCODE_TEST_EP_BOOL", "ON");
        assert_eq!(env_bool("JEIKCODE_TEST_EP_BOOL"), Some(true));
        std::env::set_var("JEIKCODE_TEST_EP_BOOL", "0");
        assert_eq!(env_bool("JEIKCODE_TEST_EP_BOOL"), Some(false));
        std::env::set_var("JEIKCODE_TEST_EP_BOOL", "maybe");
        assert_eq!(env_bool("JEIKCODE_TEST_EP_BOOL"), None);
        std::env::remove_var("JEIKCODE_TEST_EP_BOOL");
    }

    #[test]
    fn list_split_trims_and_drops_blanks() {
        assert_eq!(
            split_list(" a.git , , b.git ,"),
            vec!["a.git".to_string(), "b.git".to_string()]
        );
        assert!(split_list("").is_empty());
    }

    #[test]
    fn a_prefix_must_survive_as_a_toml_bare_key() {
        assert_eq!(
            normalize_codingplan_prefix("Longyuan").as_deref(),
            Some("Longyuan")
        );
        assert_eq!(
            normalize_codingplan_prefix("  Longyuan  ").as_deref(),
            Some("Longyuan")
        );
        assert_eq!(
            normalize_codingplan_prefix("ly_gw-1").as_deref(),
            Some("ly_gw-1")
        );
    }

    #[test]
    fn a_prefix_that_would_break_the_config_file_is_rejected() {
        // Each would produce a key TOML cannot round-trip, leaving a config
        // that no longer parses — fall back to the default instead.
        for bad in ["", "   ", "Long Yuan", "long.yuan", "[ly]", "ly=1", "ly\"q"] {
            assert_eq!(normalize_codingplan_prefix(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn host_matching_is_label_aware() {
        assert!(host_matches_domain("example.com", "example.com"));
        assert!(host_matches_domain("api.example.com", "example.com"));
        assert!(host_matches_domain("a.b.corp.example", "corp.example"));
        assert!(host_matches_domain("API.EXAMPLE.COM", "example.com"));
        assert!(!host_matches_domain("example.com.", "example.com"));
        assert!(!host_matches_domain("evilexample.com", "example.com"));
        assert!(!host_matches_domain(
            "example.com.attacker.test",
            "example.com"
        ));
    }

    #[test]
    fn managed_url_requires_https_and_a_tls_fallback_host() {
        assert!(!is_managed_https_url("http://api.openai.com/v1"));
        assert!(!is_managed_https_url("https://api.openai.com/v1"));
        assert!(!is_managed_https_url("not a url"));
    }

    #[test]
    fn parse_custom_update_source_cases() {
        // GitHub full URL
        let (m, d) = parse_custom_update_source("https://github.com/jeikl/JeikCode").unwrap();
        assert_eq!(
            m,
            "https://github.com/jeikl/JeikCode/releases/latest/download/latest.json"
        );
        assert_eq!(d, "https://github.com/jeikl/JeikCode/releases/download");

        // GitHub full URL with .git and trailing slash
        let (m, d) = parse_custom_update_source("https://github.com/jeikl/JeikCode.git/").unwrap();
        assert_eq!(
            m,
            "https://github.com/jeikl/JeikCode/releases/latest/download/latest.json"
        );
        assert_eq!(d, "https://github.com/jeikl/JeikCode/releases/download");

        // Shorthand owner/repo
        let (m, d) = parse_custom_update_source("jeikl/JeikCode").unwrap();
        assert_eq!(
            m,
            "https://github.com/jeikl/JeikCode/releases/latest/download/latest.json"
        );
        assert_eq!(d, "https://github.com/jeikl/JeikCode/releases/download");

        // Raw latest.json URL
        let (m, d) = parse_custom_update_source(
            "https://raw.githubusercontent.com/jeikl/JeikCode/main/latest.json",
        )
        .unwrap();
        assert_eq!(
            m,
            "https://raw.githubusercontent.com/jeikl/JeikCode/main/latest.json"
        );
        assert_eq!(d, "https://github.com/jeikl/JeikCode/releases/download");

        // Custom base URL
        let (m, d) = parse_custom_update_source("https://mirror.example.com/jeikcode").unwrap();
        assert_eq!(m, "https://mirror.example.com/jeikcode/latest.json");
        assert_eq!(d, "https://mirror.example.com/jeikcode/releases/download");
    }

    #[test]
    fn mirror_candidate_urls_prefer_mirror_and_keep_direct_fallback() {
        let raw = "https://api.github.com/repos/jeikl/JeikCode/releases?per_page=100";
        assert_eq!(mirror_candidate_urls_for(None, raw), vec![raw.to_string()]);
        assert_eq!(
            mirror_candidate_urls_for(Some("https://v4.gh-proxy.org/"), raw),
            vec![format!("https://v4.gh-proxy.org/{raw}"), raw.to_string()]
        );
        assert_eq!(
            mirror_candidate_urls_for(Some("https://mirror.example/{url}"), raw),
            vec![format!("https://mirror.example/{raw}"), raw.to_string()]
        );
        assert!(mirror_candidate_urls_for(None, "  ").is_empty());
    }

    #[test]
    fn resolve_effective_update_endpoints_tracks_china_region_and_mirror() {
        let mut cfg = crate::Config::default();
        let (m0, d0) = resolve_effective_update_endpoints(Some(&cfg));
        assert_eq!(m0, HOSTED_UPDATE_MANIFEST_URL);
        assert_eq!(d0, HOSTED_UPDATE_DOWNLOAD_BASE);

        cfg.update_region = Some("china".to_string());
        cfg.update_mirror = Some("https://v4.gh-proxy.org/".to_string());
        let (m1, d1) = resolve_effective_update_endpoints(Some(&cfg));
        assert_eq!(
            m1,
            "https://v4.gh-proxy.org/https://github.com/jeikl/JeikCode/releases/latest/download/latest.json"
        );
        assert_eq!(
            d1,
            "https://v4.gh-proxy.org/https://github.com/jeikl/JeikCode/releases/download"
        );

        cfg.update_region = Some("global".to_string());
        let (m2, d2) = resolve_effective_update_endpoints(Some(&cfg));
        assert_eq!(m2, HOSTED_UPDATE_MANIFEST_URL);
        assert_eq!(d2, HOSTED_UPDATE_DOWNLOAD_BASE);
    }

    #[test]
    fn save_update_source_preference_reuses_builtins_and_dedups_custom() {
        let _dir = crate::test_util::isolated_home();
        let saved1 =
            save_update_source_preference("china", Some("https://v4.gh-proxy.org/"), None).unwrap();
        assert_eq!(saved1.region, "china");
        assert_eq!(saved1.mirror, "https://v4.gh-proxy.org");
        assert!(saved1.custom_mirrors.is_empty());

        let saved2 =
            save_update_source_preference("china", Some("https://mirror.custom.test/proxy/"), None)
                .unwrap();
        assert_eq!(saved2.mirror, "https://mirror.custom.test/proxy");
        assert_eq!(
            saved2.custom_mirrors,
            vec!["https://mirror.custom.test/proxy".to_string()]
        );

        let info = get_current_update_source();
        assert!(info.is_custom);
        assert_eq!(
            info.download_base,
            "https://mirror.custom.test/proxy/https://github.com/jeikl/JeikCode/releases/download"
        );

        let (_m_china, d_china) = set_custom_update_source("china").unwrap();
        assert_eq!(
            d_china,
            "https://mirror.custom.test/proxy/https://github.com/jeikl/JeikCode/releases/download"
        );
        let (_m_global, d_global) = set_custom_update_source("global").unwrap();
        assert_eq!(d_global, HOSTED_UPDATE_DOWNLOAD_BASE);
        drop(_dir);
    }
}
