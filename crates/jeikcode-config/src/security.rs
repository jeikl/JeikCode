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
    /// Allow local/intranet targets (loopback, private, non-metadata CGNAT) while
    /// keeping link-local and cloud metadata blocked.
    Local,
    /// Apply explicit per-range allowances (`allow_loopback`, `allow_private`,
    /// `allow_link_local`, `allow_cgnat`). Metadata endpoints remain blocked.
    Custom,
}

impl NetworkSecurityMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Local => "local",
            Self::Custom => "custom",
        }
    }
}

/// Resolved boolean allowances consumed by `jeikcode-capabilities::security::network`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveNetworkPolicy {
    pub allow_loopback: bool,
    pub allow_private: bool,
    pub allow_link_local: bool,
    pub allow_cgnat: bool,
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
        }
    }

    /// Local preset: permits loopback, private RFC1918/ULA, and non-metadata CGNAT
    /// for local/intranet LLM gateways while still blocking link-local and cloud metadata.
    pub fn local_default() -> Self {
        Self {
            mode: NetworkSecurityMode::Local,
            allow_loopback: true,
            allow_private: true,
            allow_link_local: false,
            allow_cgnat: true,
        }
    }

    /// Compute the effective enforcement booleans for this policy.
    pub fn effective(&self) -> EffectiveNetworkPolicy {
        match self.mode {
            NetworkSecurityMode::Strict => EffectiveNetworkPolicy {
                allow_loopback: false,
                allow_private: false,
                allow_link_local: false,
                allow_cgnat: false,
            },
            NetworkSecurityMode::Local => EffectiveNetworkPolicy {
                allow_loopback: true,
                allow_private: true,
                allow_link_local: false,
                allow_cgnat: true,
            },
            NetworkSecurityMode::Custom => EffectiveNetworkPolicy {
                allow_loopback: self.allow_loopback,
                allow_private: self.allow_private,
                allow_link_local: self.allow_link_local,
                allow_cgnat: self.allow_cgnat,
            },
        }
    }

    /// Canonicalize stored flags to match preset modes (`Strict` / `Local`).
    pub fn normalized(&self) -> Self {
        let eff = self.effective();
        Self {
            mode: self.mode,
            allow_loopback: eff.allow_loopback,
            allow_private: eff.allow_private,
            allow_link_local: eff.allow_link_local,
            allow_cgnat: eff.allow_cgnat,
        }
    }
}

/// `[security.network]` policy table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkSecurityConfig {
    #[serde(default = "NetworkPolicyConfig::strict_default")]
    pub web_fetch: NetworkPolicyConfig,
    #[serde(default = "NetworkPolicyConfig::local_default")]
    pub upstream_models: NetworkPolicyConfig,
}

impl Default for NetworkSecurityConfig {
    fn default() -> Self {
        Self {
            web_fetch: NetworkPolicyConfig::strict_default(),
            upstream_models: NetworkPolicyConfig::local_default(),
        }
    }
}

impl NetworkSecurityConfig {
    pub fn normalized(&self) -> Self {
        Self {
            web_fetch: self.web_fetch.normalized(),
            upstream_models: self.upstream_models.normalized(),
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
}
