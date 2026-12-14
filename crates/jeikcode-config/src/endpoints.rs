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

/// Marketplace git URLs, comma-separated. Replaces the default list; an
/// explicitly empty value registers none.
pub const PLUGIN_MARKETPLACES_ENV: &str = "JEIKCODE_PLUGIN_MARKETPLACES";

/// Which of [`PLUGIN_MARKETPLACES_ENV`] are force-installed, comma-separated.
/// Replaces the default; an explicitly empty value installs none.
pub const PLUGIN_AUTO_INSTALL_ENV: &str = "JEIKCODE_PLUGIN_AUTO_INSTALL";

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
const HOSTED_RELAY_URL: &str = "";
const HOSTED_MARKETPLACES: &[&str] = &[];
const HOSTED_AUTO_INSTALL: &[&str] = &[];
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

/// Git URLs of the marketplaces registered on first run, in order.
pub fn plugin_marketplaces() -> &'static [String] {
    static URLS: OnceLock<Vec<String>> = OnceLock::new();
    URLS.get_or_init(|| resolve_list(PLUGIN_MARKETPLACES_ENV, HOSTED_MARKETPLACES))
}

/// Subset of [`plugin_marketplaces`] whose plugins are force-installed.
pub fn plugin_auto_install() -> &'static [String] {
    static URLS: OnceLock<Vec<String>> = OnceLock::new();
    URLS.get_or_init(|| resolve_list(PLUGIN_AUTO_INSTALL_ENV, HOSTED_AUTO_INSTALL))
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
    let env_manifest = std::env::var(UPDATE_MANIFEST_URL_ENV)
        .ok()
        .filter(|s| !s.trim().is_empty());
    let env_base = std::env::var(UPDATE_DOWNLOAD_BASE_ENV)
        .ok()
        .filter(|s| !s.trim().is_empty());
    if env_manifest.is_some() || env_base.is_some() {
        return UpdateSourceInfo {
            manifest_url: env_manifest.unwrap_or_else(|| update_manifest_url().to_string()),
            download_base: env_base.unwrap_or_else(|| update_download_base().to_string()),
            is_custom: true,
            source_origin: "Environment variables (JEIKCODE_UPDATE_MANIFEST_URL / JEIKCODE_UPDATE_DOWNLOAD_BASE)".to_string(),
        };
    }

    if let Ok(cfg) = crate::Config::load(&crate::Config::default_path()) {
        let cfg_manifest = cfg.update_manifest_url.filter(|s| !s.trim().is_empty());
        let cfg_base = cfg.update_download_base.filter(|s| !s.trim().is_empty());
        if cfg_manifest.is_some() || cfg_base.is_some() {
            return UpdateSourceInfo {
                manifest_url: cfg_manifest.unwrap_or_else(|| update_manifest_url().to_string()),
                download_base: cfg_base.unwrap_or_else(|| update_download_base().to_string()),
                is_custom: true,
                source_origin: format!("Config file ({})", crate::Config::default_path().display()),
            };
        }
    }

    UpdateSourceInfo {
        manifest_url: update_manifest_url().to_string(),
        download_base: update_download_base().to_string(),
        is_custom: false,
        source_origin: "Built-in official default".to_string(),
    }
}

/// Set and persist a custom update source into `~/.jeikcode/config.toml`.
pub fn set_custom_update_source(input: &str) -> anyhow::Result<(String, String)> {
    let (manifest_url, download_base) = parse_custom_update_source(input)?;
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
        assert_eq!(plugin_marketplaces(), HOSTED_MARKETPLACES);
        assert_eq!(plugin_auto_install(), HOSTED_AUTO_INSTALL);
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
}
