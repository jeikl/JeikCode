//! Shared provider/account/endpoint/model setup service.
//!
//! TUI and daemon call the same validation and persistence pipeline. Only the
//! transport differs: the TUI supplies its already-loaded config, while the
//! daemon uses the cross-process `ConfigStore` transaction boundary.

use jeikcode_config::config::provider::{
    ModelProfileConfig, ProviderAccountConfig, ProviderEndpointConfig,
};
use jeikcode_config::config::provider_catalog::{require_provider, resolve_protocol};
use jeikcode_config::config::Config;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderSetupAccount {
    pub id: String,
    /// Required for a new account. When adding to an existing account this may
    /// be omitted; the stored provider identity is retained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_tls_verify: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderSetupEndpoint {
    pub id: String,
    pub account: String,
    pub protocol: String,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full_url: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderSetupModel {
    pub name: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_history: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_levels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_model: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_vision: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_video: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_audio: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_rich_media: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderSetupRequest {
    pub account: ProviderSetupAccount,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub endpoints: Vec<ProviderSetupEndpoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ProviderSetupModel>,
    #[serde(default)]
    pub set_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderSetupResult {
    pub account_id: String,
    pub endpoint_ids: Vec<String>,
    pub model_ids: Vec<String>,
    pub default_model: Option<String>,
}

/// Apply one setup request without mutating the caller's config. The result can
/// be committed by TUI or daemon through their normal persistence boundary.
pub fn apply_provider_setup(
    config: &Config,
    request: &ProviderSetupRequest,
) -> Result<(Config, ProviderSetupResult), String> {
    let requested_account_id = request.account.id.trim();
    if requested_account_id.is_empty() {
        return Err("account id is required".into());
    }

    let mut next = config.clone();
    let existing_account = next.logical_accounts().get(requested_account_id).cloned();
    if existing_account.is_some()
        && !next.provider_accounts.contains_key(requested_account_id)
        && next.providers.contains_key(requested_account_id)
    {
        // Setup is an explicit user edit, unlike read-time legacy projection.
        next.upgrade_legacy_provider(requested_account_id)
            .map_err(|error| error.to_string())?;
    }
    if let Some(account) = &existing_account {
        if let Some(provider) = request.account.provider.as_deref() {
            if provider != account.provider {
                return Err(format!(
                    "cannot change provider identity of account `{requested_account_id}` from `{}` to `{provider}`",
                    account.provider
                ));
            }
        }
        if let Some(protocol) = request.account.protocol.as_deref() {
            let protocol = resolve_protocol(protocol)
                .ok_or_else(|| format!("unknown protocol `{protocol}`"))?;
            next.set_account_default_protocol(requested_account_id, protocol.id);
        }
        if let Some(api_key) = &request.account.api_key {
            if let Some(account) = next.provider_accounts.get_mut(requested_account_id) {
                account.api_key = Some(api_key.clone());
            }
        }
        if let Some(skip_tls_verify) = request.account.skip_tls_verify {
            if let Some(account) = next.provider_accounts.get_mut(requested_account_id) {
                account.skip_tls_verify = skip_tls_verify;
            }
        }
    }
    let account_id = if existing_account.is_some() {
        requested_account_id.to_string()
    } else {
        let descriptor = request
            .account
            .provider
            .as_deref()
            .and_then(require_provider)
            .ok_or_else(|| {
                format!(
                    "unknown provider `{}`",
                    request.account.provider.as_deref().unwrap_or_default()
                )
            })?;
        let protocol = request
            .account
            .protocol
            .as_deref()
            .map(|protocol| {
                resolve_protocol(protocol)
                    .map(|descriptor| descriptor.id.to_string())
                    .ok_or_else(|| format!("unknown protocol `{protocol}`"))
            })
            .transpose()?
            .unwrap_or_else(|| descriptor.default_protocol.config_protocol().to_string());
        let account = ProviderAccountConfig {
            provider: descriptor.id.to_string(),
            protocol: Some(protocol),
            default_endpoint: None,
            display_name: None,
            api_key: request.account.api_key.clone(),
            base_url: request.account.base_url.clone(),
            user_agent: None,
            skip_tls_verify: request.account.skip_tls_verify.unwrap_or(false),
            enterprise_url: None,
            ephemeral: false,
            compat: Default::default(),
            ..Default::default()
        };
        let account_id = next.unique_account_id(requested_account_id, None);
        next.provider_accounts.insert(account_id.clone(), account);
        account_id
    };

    let account_matches = |id: &str| id == requested_account_id || id == account_id;
    let mut endpoint_ids = Vec::new();
    let mut endpoint_id_map = std::collections::HashMap::new();

    for endpoint in &request.endpoints {
        if !account_matches(&endpoint.account) {
            return Err(format!(
                "endpoint `{}` references unknown account `{}`",
                endpoint.id, endpoint.account
            ));
        }
        let protocol = resolve_protocol(&endpoint.protocol)
            .ok_or_else(|| format!("unknown protocol `{}`", endpoint.protocol))?;
        if endpoint.base_url.trim().is_empty() {
            return Err(format!("endpoint `{}` is missing base_url", endpoint.id));
        }
        let endpoint_id = next.unique_endpoint_id(&endpoint.id, None);
        let value = ProviderEndpointConfig {
            account: account_id.clone(),
            protocol: protocol.id.to_string(),
            base_url: endpoint.base_url.trim().to_string(),
            display_name: endpoint.display_name.clone(),
            user_agent: None,
            skip_tls_verify: false,
            compat: jeikcode_config::config::provider::ProviderCompatOptions {
                full_url: endpoint.full_url.then_some(true),
                ..Default::default()
            },
        };
        endpoint_id_map.insert(endpoint.id.clone(), endpoint_id.clone());
        endpoint_ids.push(endpoint_id.clone());
        next.provider_endpoints.insert(endpoint_id, value);
    }
    if let Some(account) = next.provider_accounts.get_mut(&account_id) {
        if account.default_endpoint.is_none() {
            account.default_endpoint = endpoint_ids.first().cloned();
            if let Some(endpoint_id) = endpoint_ids.first() {
                if let Some(endpoint) = next.provider_endpoints.get(endpoint_id) {
                    let protocol = endpoint.protocol.clone();
                    let base_url = endpoint.base_url.clone();
                    next.set_account_default_protocol(&account_id, &protocol);
                    next.set_account_default_base_url(&account_id, Some(base_url));
                }
            }
        }
    }

    let mut model_ids = Vec::new();
    let mut default_model = None;
    let mut new_models = Vec::new();
    for model in &request.models {
        let model_account = model.account.as_deref().unwrap_or(requested_account_id);
        if !account_matches(model_account) {
            return Err(format!(
                "model `{}` references unknown account `{model_account}`",
                model.name
            ));
        }
        if model.model.trim().is_empty() {
            return Err(format!("model `{}` is missing model id", model.name));
        }
        if model.context_window == Some(0) {
            return Err(format!("model `{}` has context_window = 0", model.name));
        }
        let endpoint_id = match model.endpoint.as_deref() {
            Some(requested_id) => {
                let resolved = endpoint_id_map
                    .get(requested_id)
                    .cloned()
                    .or_else(|| {
                        next.provider_endpoints
                            .get(requested_id)
                            .filter(|endpoint| endpoint.account == account_id)
                            .map(|_| requested_id.to_string())
                    })
                    .ok_or_else(|| format!("model references unknown endpoint `{requested_id}`"))?;
                Some(resolved)
            }
            None => None,
        };
        let model_id = next.unique_selection_id(&model.name, None);
        let value = ModelProfileConfig {
            account: account_id.clone(),
            endpoint: endpoint_id,
            model: model.model.trim().to_string(),
            display_name: model.display_name.clone(),
            system_prompt: None,
            context_window: model.context_window,
            max_tokens: model.max_tokens,
            capable_model: None,
            thinking_type: None,
            thinking_keep: None,
            reasoning_history: model.reasoning_history.clone(),
            reasoning_effort: model.reasoning_effort.clone(),
            reasoning_levels: model.reasoning_levels.clone(),
            thinking_enabled: model.thinking_enabled,
            thinking_budget: model.thinking_budget,
            supports_vision: model.supports_vision,
            supports_video: model.supports_video,
            supports_audio: model.supports_audio,
            supports_rich_media: model.supports_rich_media,
            reasoning_model: model.reasoning_model,
            compat: Default::default(),
            pricing: None,
        };
        if request.set_default && default_model.is_none() {
            default_model = Some(model_id.clone());
        }
        model_ids.push(model_id.clone());
        new_models.push((model_id, value));
    }
    for (model_id, model) in new_models {
        next.models.insert(model_id, model);
    }

    if let Some(default_model) = &default_model {
        next.default_model = Some(default_model.clone());
        next.default_provider = default_model.clone();
    }
    if let Some(error) = next.validate_provider_accounts_and_models().first() {
        return Err(error.clone());
    }

    Ok((
        next,
        ProviderSetupResult {
            account_id,
            endpoint_ids,
            model_ids,
            default_model,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(name: &str, endpoint: &str, context_window: Option<usize>) -> ProviderSetupModel {
        ProviderSetupModel {
            name: name.into(),
            model: name.into(),
            endpoint: Some(endpoint.into()),
            account: None,
            display_name: None,
            context_window,
            max_tokens: None,
            reasoning_effort: None,
            reasoning_history: None,
            reasoning_levels: None,
            reasoning_model: None,
            supports_vision: None,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            thinking_enabled: None,
            thinking_budget: None,
        }
    }

    #[test]
    fn setup_creates_shared_key_multi_protocol_endpoints_and_sparse_models() {
        let request = ProviderSetupRequest {
            account: ProviderSetupAccount {
                id: "gateway".into(),
                provider: Some("custom".into()),
                protocol: Some("chat-completions".into()),
                api_key: Some("sk-shared".into()),
                base_url: None,
                skip_tls_verify: None,
            },
            endpoints: vec![
                ProviderSetupEndpoint {
                    id: "gateway-chat".into(),
                    account: "gateway".into(),
                    protocol: "chat-completions".into(),
                    base_url: "https://gateway.example/v1".into(),
                    display_name: None,
                    full_url: false,
                },
                ProviderSetupEndpoint {
                    id: "gateway-responses".into(),
                    account: "gateway".into(),
                    protocol: "responses".into(),
                    base_url: "https://gateway.example/v1".into(),
                    display_name: None,
                    full_url: false,
                },
            ],
            models: vec![
                model("gateway/chat", "gateway-chat", None),
                model("gateway/responses", "gateway-responses", Some(64000)),
            ],
            set_default: true,
        };
        let (config, result) = apply_provider_setup(&Config::default(), &request).unwrap();
        assert_eq!(result.account_id, "gateway");
        assert_eq!(result.endpoint_ids.len(), 2);
        assert_eq!(
            config.provider_accounts["gateway"].api_key.as_deref(),
            Some("sk-shared")
        );
        let chat = config.resolve_model(Some("gateway/chat")).unwrap();
        let responses = config.resolve_model(Some("gateway/responses")).unwrap();
        assert_eq!(chat.provider_type, "chat-completions");
        assert_eq!(responses.provider_type, "responses");
        assert_eq!(chat.api_key, responses.api_key);
        assert_eq!(chat.context_window_override, None);
        assert_eq!(responses.context_window_override, Some(64000));
    }

    #[test]
    fn builtin_provider_setup_persists_every_default_endpoint() {
        use jeikcode_config::config::provider_catalog::CATALOG_PROVIDERS;

        for descriptor in CATALOG_PROVIDERS {
            if descriptor.default_endpoints.is_empty() {
                continue;
            }
            let request = ProviderSetupRequest {
                account: ProviderSetupAccount {
                    id: descriptor.id.into(),
                    provider: Some(descriptor.id.into()),
                    protocol: Some(descriptor.default_protocol.config_protocol().into()),
                    api_key: Some("sk-provider".into()),
                    base_url: None,
                    skip_tls_verify: None,
                },
                endpoints: descriptor
                    .default_endpoints
                    .iter()
                    .map(|endpoint| ProviderSetupEndpoint {
                        id: format!("{}-{}", descriptor.id, endpoint.protocol.config_protocol()),
                        account: descriptor.id.into(),
                        protocol: endpoint.protocol.config_protocol().into(),
                        base_url: endpoint.base_url.into(),
                        display_name: None,
                        full_url: false,
                    })
                    .collect(),
                models: Vec::new(),
                set_default: false,
            };
            let (config, result) = apply_provider_setup(&Config::default(), &request).unwrap();
            assert_eq!(
                result.endpoint_ids.len(),
                descriptor.default_endpoints.len()
            );
            assert_eq!(
                config.provider_accounts[descriptor.id].provider,
                descriptor.id
            );
            for (endpoint_id, expected) in
                result.endpoint_ids.iter().zip(descriptor.default_endpoints)
            {
                let endpoint = &config.provider_endpoints[endpoint_id];
                assert_eq!(endpoint.account, descriptor.id);
                assert_eq!(endpoint.protocol, expected.protocol.config_protocol());
                assert_eq!(endpoint.base_url, expected.base_url);
            }
        }
    }

    #[test]
    fn setup_rejects_unknown_provider_without_mutating_input() {
        let original = Config::default();
        let request = ProviderSetupRequest {
            account: ProviderSetupAccount {
                id: "bad".into(),
                provider: Some("does-not-exist".into()),
                protocol: None,
                api_key: None,
                base_url: None,
                skip_tls_verify: None,
            },
            endpoints: Vec::new(),
            models: Vec::new(),
            set_default: false,
        };
        assert!(apply_provider_setup(&original, &request).is_err());
        assert!(original.provider_accounts.is_empty());
    }

    #[test]
    fn setup_materializes_a_legacy_account_only_on_explicit_edit() {
        let config: Config = serde_json::from_value(serde_json::json!({
            "default_provider": "legacy",
            "providers": {
                "legacy": {
                    "type": "openai",
                    "model": "old-model",
                    "api_key": "sk-old",
                    "base_url": "https://old.example/v1",
                    "context_window": 128000
                }
            }
        }))
        .unwrap();
        assert!(config.provider_accounts.is_empty());
        assert_eq!(
            config.resolve_model(Some("legacy")).unwrap().provider_type,
            "openai"
        );

        let request = ProviderSetupRequest {
            account: ProviderSetupAccount {
                id: "legacy".into(),
                provider: None,
                protocol: Some("responses".into()),
                api_key: None,
                base_url: None,
                skip_tls_verify: None,
            },
            endpoints: vec![ProviderSetupEndpoint {
                id: "legacy-responses".into(),
                account: "legacy".into(),
                protocol: "responses".into(),
                base_url: "https://old.example/v1".into(),
                display_name: None,
                full_url: false,
            }],
            models: Vec::new(),
            set_default: false,
        };
        let (next, result) = apply_provider_setup(&config, &request).unwrap();
        assert_eq!(result.account_id, "legacy");
        assert!(config.provider_accounts.is_empty());
        assert!(next.providers.is_empty());
        assert!(next.provider_accounts.contains_key("legacy"));
        assert_eq!(
            next.resolve_model(Some("legacy")).unwrap().provider_type,
            "responses"
        );
    }
}
