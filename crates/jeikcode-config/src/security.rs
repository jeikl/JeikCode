//! Outbound network security policy configuration (`[security.network]`).
//!
//! User/administrator security configuration for SSRF and intranet access.
//! Cloud metadata endpoints (`169.254.169.254`, `169.254.170.2`, `100.100.100.200`,
//! `fd00:ec2::254`, `metadata.google.internal`, `metadata.goog`, `instance-data`)
//! and baseline protections (credential isolation, DNS pinning, redirect controls)
//! remain unconditionally enforced regardless of policy mode.

use serde::{Deserialize, Serialize};

/// Scenario-level outbound network policy preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NetworkSecurityMode {
    /// Block loopback, RFC1918/ULA private ranges, link-local, and CGNAT.
    #[default]
    Strict,
    /// Allow public plus non-link-local intranet targets (loopback, private, non-metadata CGNAT)
    /// over HTTP/HTTPS while keeping link-local and cloud metadata blocked.
    Local,
    /// Allow public targets over HTTP/HTTPS (strict CA) and non-link-local intranet targets
    /// over HTTPS only (auto-allowing self-signed/IP certificates for validated intranet hosts).
    #[serde(rename = "intranet_https")]
    IntranetHttps,
    /// Apply explicit per-range allowances (`allow_loopback`, `allow_private`,
    /// `allow_link_local`, `allow_cgnat`, `allow_whitelist` / `whitelist`). Metadata endpoints remain blocked.
    Custom,
}

impl NetworkSecurityMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Local => "local",
            Self::IntranetHttps => "intranet_https",
            Self::Custom => "custom",
        }
    }
}

/// Normalize a user-supplied IP or CIDR entry (`192.168.1.10` -> `192.168.1.10/32`,
/// `::1` -> `::1/128`, `10.0.0.0/8` -> `10.0.0.0/8`). Returns `None` if invalid.
pub fn normalize_whitelist_entry(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((addr_raw, prefix_raw)) = trimmed.split_once('/') {
        if prefix_raw.contains('/') {
            return None;
        }
        let addr_clean = addr_raw
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']');
        let ip: std::net::IpAddr = addr_clean.parse().ok()?;
        let prefix: u8 = prefix_raw.trim().parse().ok()?;
        match (ip, prefix) {
            (std::net::IpAddr::V4(v4), p) if p <= 32 => Some(format!("{v4}/{p}")),
            (std::net::IpAddr::V6(v6), p) if p <= 128 => Some(format!("{v6}/{p}")),
            _ => None,
        }
    } else {
        let addr_clean = trimmed.trim_start_matches('[').trim_end_matches(']');
        let ip: std::net::IpAddr = addr_clean.parse().ok()?;
        Some(match ip {
            std::net::IpAddr::V4(v4) => format!("{v4}/32"),
            std::net::IpAddr::V6(v6) => format!("{v6}/128"),
        })
    }
}

/// Normalize and deduplicate a list of IP/CIDR whitelist entries while preserving order.
pub fn normalize_whitelist(entries: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for entry in entries {
        if let Some(norm) = normalize_whitelist_entry(entry) {
            if !out.contains(&norm) {
                out.push(norm);
            }
        }
    }
    out
}

/// Resolved allowances consumed by `jeikcode-capabilities::security::network`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveNetworkPolicy {
    pub allow_loopback: bool,
    pub allow_private: bool,
    pub allow_link_local: bool,
    pub allow_cgnat: bool,
    pub allow_whitelist: bool,
    pub whitelist: Vec<String>,
    /// Require `https://` whenever target resolves to a non-public intranet IP.
    pub require_intranet_https: bool,
    /// Allow self-signed / IP TLS certificates only when all validated target IPs are intranet.
    pub allow_intranet_self_signed: bool,
    /// Require `https://` whenever target resolves to a public IP (with strict CA verification).
    pub require_public_https: bool,
}

/// Policy configuration for one outbound network scenario (`web_fetch` or `upstream_models`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkPolicyConfig {
    pub mode: NetworkSecurityMode,
    pub allow_loopback: bool,
    pub allow_private: bool,
    pub allow_link_local: bool,
    pub allow_cgnat: bool,
    pub allow_whitelist: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub whitelist: Vec<String>,
    pub require_intranet_https: bool,
    pub require_public_https: bool,
}

impl Default for NetworkPolicyConfig {
    fn default() -> Self {
        Self::strict_default()
    }
}

impl NetworkPolicyConfig {
    /// Strict preset: blocks all non-public IP classes.
    pub fn strict_default() -> Self {
        Self {
            mode: NetworkSecurityMode::Strict,
            allow_loopback: false,
            allow_private: false,
            allow_link_local: false,
            allow_cgnat: false,
            allow_whitelist: false,
            whitelist: Vec::new(),
            require_intranet_https: false,
            require_public_https: false,
        }
    }

    /// Local / unrestricted preset: permits public plus loopback, private RFC1918/ULA,
    /// and non-metadata CGNAT over HTTP/HTTPS while still blocking link-local and cloud metadata.
    pub fn local_default() -> Self {
        Self {
            mode: NetworkSecurityMode::Local,
            allow_loopback: true,
            allow_private: true,
            allow_link_local: false,
            allow_cgnat: true,
            allow_whitelist: false,
            whitelist: Vec::new(),
            require_intranet_https: false,
            require_public_https: false,
        }
    }

    /// Encrypted intranet preset: permits public targets over HTTP/HTTPS (strict CA) and
    /// loopback, private RFC1918/ULA, and non-metadata CGNAT targets over HTTPS only
    /// (with self-signed/IP TLS certificates allowed for validated intranet hosts).
    pub fn intranet_https_default() -> Self {
        Self {
            mode: NetworkSecurityMode::IntranetHttps,
            allow_loopback: true,
            allow_private: true,
            allow_link_local: false,
            allow_cgnat: true,
            allow_whitelist: false,
            whitelist: Vec::new(),
            require_intranet_https: true,
            require_public_https: false,
        }
    }

    /// Compute the effective enforcement flags & normalized whitelist for this policy.
    pub fn effective(&self) -> EffectiveNetworkPolicy {
        match self.mode {
            NetworkSecurityMode::Strict => EffectiveNetworkPolicy {
                allow_loopback: false,
                allow_private: false,
                allow_link_local: false,
                allow_cgnat: false,
                allow_whitelist: false,
                whitelist: Vec::new(),
                require_intranet_https: false,
                allow_intranet_self_signed: false,
                require_public_https: false,
            },
            NetworkSecurityMode::Local => EffectiveNetworkPolicy {
                allow_loopback: true,
                allow_private: true,
                allow_link_local: false,
                allow_cgnat: true,
                allow_whitelist: false,
                whitelist: Vec::new(),
                require_intranet_https: false,
                allow_intranet_self_signed: false,
                require_public_https: false,
            },
            NetworkSecurityMode::IntranetHttps => EffectiveNetworkPolicy {
                allow_loopback: true,
                allow_private: true,
                allow_link_local: false,
                allow_cgnat: true,
                allow_whitelist: false,
                whitelist: Vec::new(),
                require_intranet_https: true,
                allow_intranet_self_signed: true,
                require_public_https: false,
            },
            NetworkSecurityMode::Custom => EffectiveNetworkPolicy {
                allow_loopback: self.allow_loopback,
                allow_private: self.allow_private,
                allow_link_local: self.allow_link_local,
                allow_cgnat: self.allow_cgnat,
                allow_whitelist: self.allow_whitelist,
                whitelist: if self.allow_whitelist {
                    normalize_whitelist(&self.whitelist)
                } else {
                    Vec::new()
                },
                require_intranet_https: self.require_intranet_https,
                allow_intranet_self_signed: self.require_intranet_https,
                require_public_https: self.require_public_https,
            },
        }
    }

    /// Canonicalize stored flags to match preset modes and normalize CIDR entries.
    pub fn normalized(&self) -> Self {
        let eff = self.effective();
        Self {
            mode: self.mode,
            allow_loopback: eff.allow_loopback,
            allow_private: eff.allow_private,
            allow_link_local: eff.allow_link_local,
            allow_cgnat: eff.allow_cgnat,
            allow_whitelist: eff.allow_whitelist,
            whitelist: normalize_whitelist(&self.whitelist),
            require_intranet_https: eff.require_intranet_https,
            require_public_https: eff.require_public_https,
        }
    }
}

/// 浏览器 WebUI 凭据默认缓存时长（7 天，秒）；`0` 表示不持久缓存。
pub const DEFAULT_WEBUI_TOKEN_TTL_SECS: u64 = 7 * 24 * 60 * 60;
/// 允许配置的最大 WebUI 凭据缓存时长（10 年，秒）。
pub const MAX_WEBUI_TOKEN_TTL_SECS: u64 = 10 * 365 * 24 * 60 * 60;

fn default_webui_token_ttl_secs() -> u64 {
    DEFAULT_WEBUI_TOKEN_TTL_SECS
}

/// `[security.network]` policy table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkSecurityConfig {
    #[serde(default = "NetworkPolicyConfig::strict_default")]
    pub web_fetch: NetworkPolicyConfig,
    #[serde(default = "NetworkPolicyConfig::local_default")]
    pub upstream_models: NetworkPolicyConfig,
    #[serde(default = "default_webui_token_ttl_secs")]
    pub webui_token_ttl_secs: u64,
}

impl Default for NetworkSecurityConfig {
    fn default() -> Self {
        Self {
            web_fetch: NetworkPolicyConfig::strict_default(),
            upstream_models: NetworkPolicyConfig::local_default(),
            webui_token_ttl_secs: DEFAULT_WEBUI_TOKEN_TTL_SECS,
        }
    }
}

impl NetworkSecurityConfig {
    pub fn normalized(&self) -> Self {
        Self {
            web_fetch: self.web_fetch.normalized(),
            upstream_models: self.upstream_models.normalized(),
            webui_token_ttl_secs: self.webui_token_ttl_secs.min(MAX_WEBUI_TOKEN_TTL_SECS),
        }
    }
}

/// `[security]` root table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SecurityConfig {
    pub network: NetworkSecurityConfig,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_scenario_contract() {
        let cfg = SecurityConfig::default();
        assert_eq!(cfg.network.web_fetch.mode, NetworkSecurityMode::Strict);
        assert_eq!(
            cfg.network.web_fetch.effective(),
            EffectiveNetworkPolicy {
                allow_loopback: false,
                allow_private: false,
                allow_link_local: false,
                allow_cgnat: false,
                allow_whitelist: false,
                whitelist: Vec::new(),
                require_intranet_https: false,
                allow_intranet_self_signed: false,
                require_public_https: false,
            }
        );
        assert_eq!(cfg.network.upstream_models.mode, NetworkSecurityMode::Local);
        assert_eq!(
            cfg.network.upstream_models.effective(),
            EffectiveNetworkPolicy {
                allow_loopback: true,
                allow_private: true,
                allow_link_local: false,
                allow_cgnat: true,
                allow_whitelist: false,
                whitelist: Vec::new(),
                require_intranet_https: false,
                allow_intranet_self_signed: false,
                require_public_https: false,
            }
        );
    }

    #[test]
    fn partial_toml_preserves_scenario_defaults_and_mode_semantics() {
        let raw = r#"
[security.network.web_fetch]
mode = "local"
"#;
        #[derive(Deserialize)]
        struct Wrapper {
            security: SecurityConfig,
        }
        let parsed: Wrapper = toml::from_str(raw).expect("parse partial security toml");
        assert_eq!(
            parsed.security.network.web_fetch.effective(),
            EffectiveNetworkPolicy {
                allow_loopback: true,
                allow_private: true,
                allow_link_local: false,
                allow_cgnat: true,
                allow_whitelist: false,
                whitelist: Vec::new(),
                require_intranet_https: false,
                allow_intranet_self_signed: false,
                require_public_https: false,
            }
        );
        assert_eq!(
            parsed.security.network.upstream_models.mode,
            NetworkSecurityMode::Local
        );
        assert!(
            parsed
                .security
                .network
                .upstream_models
                .effective()
                .allow_private
        );
    }

    #[test]
    fn whitelist_normalization_adds_host_masks_and_validates_cidrs() {
        assert_eq!(
            normalize_whitelist_entry(" 192.168.1.5 "),
            Some("192.168.1.5/32".into())
        );
        assert_eq!(
            normalize_whitelist_entry("10.0.0.0/8"),
            Some("10.0.0.0/8".into())
        );
        assert_eq!(
            normalize_whitelist_entry("172.16.0.0/16"),
            Some("172.16.0.0/16".into())
        );
        assert_eq!(normalize_whitelist_entry("::1"), Some("::1/128".into()));
        assert_eq!(
            normalize_whitelist_entry("fd00::/8"),
            Some("fd00::/8".into())
        );
        assert_eq!(normalize_whitelist_entry("192.168.1.1/33"), None);
        assert_eq!(normalize_whitelist_entry("not-an-ip"), None);
        assert_eq!(
            normalize_whitelist(&[
                "192.168.1.5".into(),
                "192.168.1.5/32".into(),
                "bad".into(),
                "10.0.0.0/8".into(),
            ]),
            vec!["192.168.1.5/32", "10.0.0.0/8"]
        );
    }

    #[test]
    fn switching_out_of_custom_disables_effective_whitelist_but_preserves_saved_entries() {
        let mut policy = NetworkPolicyConfig {
            mode: NetworkSecurityMode::Custom,
            allow_loopback: false,
            allow_private: false,
            allow_link_local: false,
            allow_cgnat: false,
            allow_whitelist: true,
            whitelist: vec!["192.168.1.10".into(), "10.0.0.0/8".into()],
            require_intranet_https: true,
            require_public_https: true,
        };
        assert_eq!(
            policy.effective().whitelist,
            vec!["192.168.1.10/32", "10.0.0.0/8"]
        );
        assert!(policy.effective().require_intranet_https);
        assert!(policy.effective().allow_intranet_self_signed);
        assert!(policy.effective().require_public_https);
        policy.mode = NetworkSecurityMode::Strict;
        let norm = policy.normalized();
        assert!(!norm.effective().allow_whitelist);
        assert!(!norm.effective().require_intranet_https);
        assert!(!norm.effective().require_public_https);
        assert!(norm.effective().whitelist.is_empty());
        assert_eq!(norm.whitelist, vec!["192.168.1.10/32", "10.0.0.0/8"]);
    }

    #[test]
    fn intranet_https_mode_serializes_as_snake_case_and_enforces_https_flags() {
        let raw = r#"
[security.network.web_fetch]
mode = "intranet_https"
"#;
        #[derive(Deserialize)]
        struct Wrapper {
            security: SecurityConfig,
        }
        let parsed: Wrapper = toml::from_str(raw).expect("parse intranet_https security toml");
        assert_eq!(
            parsed.security.network.web_fetch.mode,
            NetworkSecurityMode::IntranetHttps
        );
        assert_eq!(
            parsed.security.network.web_fetch.mode.label(),
            "intranet_https"
        );
        assert_eq!(
            parsed.security.network.web_fetch.effective(),
            EffectiveNetworkPolicy {
                allow_loopback: true,
                allow_private: true,
                allow_link_local: false,
                allow_cgnat: true,
                allow_whitelist: false,
                whitelist: Vec::new(),
                require_intranet_https: true,
                allow_intranet_self_signed: true,
                require_public_https: false,
            }
        );
        let serialized = toml::to_string(&parsed.security.network.web_fetch).expect("serialize");
        assert!(serialized.contains("mode = \"intranet_https\""));
    }
}
