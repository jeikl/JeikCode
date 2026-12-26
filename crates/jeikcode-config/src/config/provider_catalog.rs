//! User-visible provider and protocol catalog.
//!
//! Provider definitions are compiled into the binary and describe stable vendor
//! metadata. They never own user credentials or model selections. The catalog is
//! intentionally small: integrations are added explicitly by registering a
//! provider module in the coding runtime.

use super::provider_preset::{AuthKind, ModelSource, ProviderType};
use std::sync::{OnceLock, RwLock};

/// Compiled default endpoint definition for a built-in provider integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct ProviderDefaultEndpoint {
    #[serde(serialize_with = "serialize_default_protocol")]
    pub protocol: ProviderType,
    pub base_url: &'static str,
}

/// Compiled metadata for one provider integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct ProviderDescriptor {
    pub id: &'static str,
    pub display_name: &'static str,
    #[serde(serialize_with = "serialize_default_protocol")]
    pub default_protocol: ProviderType,
    pub default_base_url: Option<&'static str>,
    #[serde(skip_serializing_if = "is_empty_endpoints")]
    pub default_endpoints: &'static [ProviderDefaultEndpoint],
    pub auth_kind: AuthKind,
    pub api_key_env: Option<&'static str>,
    pub model_source: ModelSource,
}

fn is_empty_endpoints(endpoints: &[ProviderDefaultEndpoint]) -> bool {
    endpoints.is_empty()
}

fn serialize_default_protocol<S>(protocol: &ProviderType, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(protocol.config_protocol())
}

/// One supported wire protocol. Protocol selection is independent from the
/// provider identity and may be overridden per account or endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct ProtocolDescriptor {
    pub id: &'static str,
    pub display_name: &'static str,
    pub provider_type: ProviderType,
}

pub const CUSTOM_PROVIDER: ProviderDescriptor = ProviderDescriptor {
    id: "custom",
    display_name: "Custom provider",
    default_protocol: ProviderType::OpenAi,
    default_base_url: None,
    default_endpoints: &[],
    auth_kind: AuthKind::ApiKey,
    api_key_env: None,
    model_source: ModelSource::Manual,
};

/// The only built-in provider. Vendor integrations are added explicitly as
/// provider modules; user-defined endpoints remain available through `custom`.
pub const PROVIDERS: &[ProviderDescriptor] = &[CUSTOM_PROVIDER];

pub const PROTOCOLS: &[ProtocolDescriptor] = &[
    ProtocolDescriptor {
        id: "chat-completions",
        display_name: "OpenAI Chat Completions",
        provider_type: ProviderType::OpenAi,
    },
    ProtocolDescriptor {
        id: "responses",
        display_name: "OpenAI Responses",
        provider_type: ProviderType::Responses,
    },
    ProtocolDescriptor {
        id: "anthropic",
        display_name: "Anthropic Messages",
        provider_type: ProviderType::Anthropic,
    },
    ProtocolDescriptor {
        id: "gemini",
        display_name: "Gemini generateContent",
        provider_type: ProviderType::Gemini,
    },
];

fn registered_providers() -> &'static RwLock<Vec<ProviderDescriptor>> {
    static REGISTERED: OnceLock<RwLock<Vec<ProviderDescriptor>>> = OnceLock::new();
    REGISTERED.get_or_init(|| RwLock::new(Vec::new()))
}

/// Register compiled provider metadata for configuration resolution and setup.
/// The coding runtime calls this when a `ProviderModule` is registered, so a
/// new integration never needs a parallel hardcoded catalog entry.
pub fn register_provider(descriptor: ProviderDescriptor) -> Result<(), String> {
    let mut providers = registered_providers()
        .write()
        .map_err(|_| "provider catalog lock poisoned".to_string())?;
    if providers
        .iter()
        .any(|provider| provider.id == descriptor.id)
        || PROVIDERS
            .iter()
            .any(|provider| provider.id == descriptor.id)
    {
        return Err(format!(
            "provider `{}` is already registered",
            descriptor.id
        ));
    }
    providers.push(descriptor);
    Ok(())
}

pub fn provider(id: &str) -> Option<ProviderDescriptor> {
    if let Some(provider) = PROVIDERS.iter().find(|provider| provider.id == id) {
        return Some(*provider);
    }
    registered_providers()
        .read()
        .ok()?
        .iter()
        .find(|provider| provider.id == id)
        .copied()
}

/// All compiled provider descriptors, including explicitly registered modules.
pub fn all_providers() -> Vec<ProviderDescriptor> {
    let mut providers = PROVIDERS.to_vec();
    if let Ok(registered) = registered_providers().read() {
        providers.extend(registered.iter().copied());
    }
    providers.sort_by(|a, b| a.display_name.cmp(b.display_name));
    providers
}

pub fn protocol(id: &str) -> Option<&'static ProtocolDescriptor> {
    PROTOCOLS.iter().find(|protocol| protocol.id == id)
}

/// Resolve a provider id for newly written configuration. Unknown ids are
/// rejected here; legacy configuration resolution has a separate compatibility
/// path and never uses this function.
pub fn require_provider(id: &str) -> Option<ProviderDescriptor> {
    provider(id.trim())
}

/// Resolve a protocol id or historical wire alias for newly written
/// configuration.
pub fn resolve_protocol(id: &str) -> Option<&'static ProtocolDescriptor> {
    let provider_type = ProviderType::from_alias(id)?;
    PROTOCOLS
        .iter()
        .find(|protocol| protocol.provider_type == provider_type)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_serializes_standard_protocol_ids() {
        let value = serde_json::to_value(CUSTOM_PROVIDER).unwrap();
        assert_eq!(value["default_protocol"], "chat-completions");
        assert!(value.get("default_endpoints").is_none());

        for protocol in PROTOCOLS {
            assert_eq!(resolve_protocol(protocol.id), Some(protocol));
            assert_eq!(protocol.provider_type.config_protocol(), protocol.id);
        }
    }

    #[test]
    fn catalog_serializes_multi_endpoint_defaults() {
        const ENDPOINTS: &[ProviderDefaultEndpoint] = &[
            ProviderDefaultEndpoint {
                protocol: ProviderType::OpenAi,
                base_url: "https://api.example.com/v1",
            },
            ProviderDefaultEndpoint {
                protocol: ProviderType::Responses,
                base_url: "https://api.example.com/v1",
            },
        ];
        let descriptor = ProviderDescriptor {
            id: "multi-test",
            display_name: "Multi Test",
            default_protocol: ProviderType::OpenAi,
            default_base_url: Some("https://api.example.com/v1"),
            default_endpoints: ENDPOINTS,
            auth_kind: AuthKind::ApiKey,
            api_key_env: None,
            model_source: ModelSource::Manual,
        };
        let value = serde_json::to_value(descriptor).unwrap();
        assert_eq!(
            value["default_endpoints"],
            serde_json::json!([
                { "protocol": "chat-completions", "base_url": "https://api.example.com/v1" },
                { "protocol": "responses", "base_url": "https://api.example.com/v1" },
            ])
        );
    }
}
