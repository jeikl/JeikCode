use axum::{extract::Path, http::StatusCode, response::IntoResponse, Json};
use jeikcode_config::config::provider::{
    default_context_window_for, ModelProfileConfig, ProviderAccountConfig, ProviderConfig,
    ProviderEndpointConfig, ProviderPricing,
};
use jeikcode_config::config::provider_preset::{self, UpstreamModel};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::{
    api_config::{
        catalog_providers_and_accounts, config_response, load_config, model_provider_info,
        update_config, validate_provider_name,
    },
    json_error, ProviderInfo,
};

// ============================================================================
// Request DTOs
// ============================================================================

/// POST /providers - Create or replace a provider.
#[derive(Debug, Deserialize)]
pub(crate) struct CreateProviderRequest {
    pub name: String,
    #[serde(rename = "type")]
    pub provider_type: String,
    pub model: String,
    #[serde(default)]
    pub account: Option<String>,
    /// Optional named endpoint. When absent, the account default is used.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// True when callers (e.g. WebUI) want cross-account duplicate model names preserved
    /// and same-account duplicates automatically suffixed with `-2`, `-3`, ...
    #[serde(default)]
    pub allow_duplicate: bool,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub user_agent: Option<String>,
    pub context_window: Option<usize>,
    pub max_tokens: Option<usize>,
    pub thinking_type: Option<String>,
    pub thinking_keep: Option<String>,
    pub reasoning_history: Option<String>,
    pub reasoning_effort: Option<String>,
    pub reasoning_levels: Option<Vec<String>>,
    pub thinking_enabled: Option<bool>,
    pub thinking_budget: Option<u32>,
    pub pricing: Option<ProviderPricing>,
    /// Whether the model accepts image inputs. Omitted → protocol default (opt-in false).
    pub supports_vision: Option<bool>,
    /// 该模型是否支持视频输入。
    pub supports_video: Option<bool>,
    /// 该模型是否支持音频输入。
    pub supports_audio: Option<bool>,
    /// 该模型是否支持文档/富媒体输入。
    pub supports_rich_media: Option<bool>,
    /// Whether the model is a reasoning model.
    pub reasoning_model: Option<bool>,
    #[serde(default)]
    pub skip_tls_verify: bool,
    #[serde(default)]
    pub set_default: bool,
}

/// PATCH /providers/:name - Partially update a provider.
#[derive(Debug, Deserialize)]
pub(crate) struct PatchProviderRequest {
    /// New name to rename this provider to. Omitted = keep current name.
    pub name: Option<String>,
    /// True when callers (e.g. WebUI) want cross-account duplicate model names preserved
    /// and same-account collisions automatically resolved with `-2`, `-3`, ... suffixes.
    #[serde(default)]
    pub allow_duplicate: bool,
    #[serde(rename = "type")]
    pub provider_type: Option<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub account: Option<String>,
    /// Optional named endpoint selection for this model.
    #[serde(default)]
    pub endpoint: Option<Option<String>>,
    pub api_key: Option<Option<String>>,
    #[serde(default)]
    pub clear_api_key: bool,
    pub base_url: Option<Option<String>>,
    #[serde(default)]
    pub clear_base_url: bool,
    pub user_agent: Option<Option<String>>,
    #[serde(default)]
    pub clear_user_agent: bool,
    pub context_window: Option<usize>,
    #[serde(default)]
    pub clear_context_window: bool,
    pub max_tokens: Option<Option<usize>>,
    #[serde(default)]
    pub clear_max_tokens: bool,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub thinking_enabled: Option<Option<bool>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub thinking_budget: Option<Option<u32>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub thinking_type: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub thinking_keep: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub reasoning_history: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub reasoning_effort: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub reasoning_levels: Option<Option<Vec<String>>>,
    pub skip_tls_verify: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub pricing: Option<Option<ProviderPricing>>,
    #[serde(default)]
    pub clear_pricing: bool,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub supports_vision: Option<Option<bool>>,
    #[serde(default)]
    pub clear_supports_vision: bool,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub supports_video: Option<Option<bool>>,
    #[serde(default)]
    pub clear_supports_video: bool,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub supports_audio: Option<Option<bool>>,
    #[serde(default)]
    pub clear_supports_audio: bool,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub supports_rich_media: Option<Option<bool>>,
    #[serde(default)]
    pub clear_supports_rich_media: bool,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub reasoning_model: Option<Option<bool>>,
    #[serde(default)]
    pub clear_reasoning_model: bool,
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    serde::Deserialize::deserialize(deserializer).map(Some)
}

fn normalize_reasoning_levels(levels: Option<Vec<String>>) -> Option<Vec<String>> {
    let levels = levels?;
    let mut normalized = Vec::new();
    for level in levels {
        let level = level.trim().to_ascii_lowercase();
        if !level.is_empty() && !normalized.contains(&level) {
            normalized.push(level);
        }
    }
    (!normalized.is_empty()).then_some(normalized)
}

/// POST /provider-accounts / PUT /provider-accounts/:id
#[derive(Debug, Deserialize)]
pub(crate) struct CreateOrUpdateAccountRequest {
    pub id: Option<String>,
    /// True on PUT rename when name collisions should receive `-2`, `-3`, ... instead of 409.
    #[serde(default)]
    pub deduplicate: bool,
    #[serde(rename = "type")]
    pub provider_type: Option<String>,
    /// Provider identity for a new account. Existing accounts keep their id.
    #[serde(default)]
    pub provider: Option<String>,
    /// Protocol override, independent from provider identity.
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default)]
    pub default_endpoint: Option<String>,
    pub base_url: Option<Option<String>>,
    pub api_key: Option<Option<String>>,
    #[serde(default)]
    pub clear_api_key: bool,
    #[serde(default)]
    pub clear_base_url: bool,
    pub skip_tls_verify: Option<bool>,
}

/// PATCH /providers/:name/thinking - Update thinking settings.
#[derive(Debug, Deserialize)]
pub(crate) struct PatchThinkingRequest {
    pub enabled: Option<bool>,
    pub budget: Option<u32>,
    #[serde(rename = "type")]
    pub thinking_type: Option<Option<String>>,
    pub keep: Option<Option<String>>,
    pub reasoning_history: Option<Option<String>>,
    pub reasoning_effort: Option<Option<String>>,
}

// ============================================================================
// Handlers
// ============================================================================

#[derive(Debug, serde::Serialize)]
struct ProviderCatalogResponse {
    providers: Vec<jeikcode_config::config::provider_catalog::ProviderDescriptor>,
    protocols: Vec<jeikcode_config::config::provider_catalog::ProtocolDescriptor>,
}

/// GET /provider-catalog — compiled provider/protocol metadata shared by all UIs.
pub(crate) async fn get_provider_catalog() -> impl IntoResponse {
    let factory = crate::runtime_host::coding_provider_factory();
    Json(ProviderCatalogResponse {
        providers: factory.provider_catalog(),
        protocols: jeikcode_config::config::provider_catalog::PROTOCOLS.to_vec(),
    })
}

/// POST /provider-setup — atomically create account, endpoints, and models.
pub(crate) async fn setup_provider(
    Json(request): Json<jeikcode_coding::provider_setup::ProviderSetupRequest>,
) -> impl IntoResponse {
    use jeikcode_coding::provider_setup::apply_provider_setup;
    let mut setup_result = None;
    let committed = update_config(|config| {
        let (next, result) = apply_provider_setup(config, &request).map_err(anyhow::Error::msg)?;
        *config = next;
        setup_result = Some(result);
        Ok(())
    });
    match committed {
        Ok(_) => Json(setup_result.expect("setup result")).into_response(),
        Err(error) => json_error(StatusCode::BAD_REQUEST, error).into_response(),
    }
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct EndpointRequest {
    pub id: String,
    pub account: String,
    pub protocol: String,
    pub base_url: String,
    pub display_name: Option<String>,
    #[serde(default)]
    pub set_default: bool,
    #[serde(default)]
    pub full_url: bool,
}

fn validate_endpoint_request(request: &EndpointRequest) -> Result<ProviderEndpointConfig, String> {
    if request.id.trim().is_empty() {
        return Err("endpoint id is required".into());
    }
    if request.account.trim().is_empty() {
        return Err("endpoint account is required".into());
    }
    let protocol = jeikcode_config::config::provider_catalog::resolve_protocol(&request.protocol)
        .ok_or_else(|| format!("unknown protocol `{}`", request.protocol))?;
    if request.base_url.trim().is_empty() {
        return Err("endpoint base_url is required".into());
    }
    let base_url = if request.full_url {
        request.base_url.trim().to_string()
    } else {
        normalize_base_url_for_protocol(protocol.id, Some(request.base_url.clone()))
            .unwrap_or_default()
    };
    Ok(ProviderEndpointConfig {
        account: request.account.clone(),
        protocol: protocol.id.to_string(),
        base_url,
        display_name: request.display_name.clone(),
        user_agent: None,
        skip_tls_verify: false,
        compat: jeikcode_config::config::provider::ProviderCompatOptions {
            full_url: request.full_url.then_some(true),
            ..Default::default()
        },
    })
}

fn validate_account_default_endpoint(
    config: &jeikcode_config::config::Config,
    account_id: &str,
    endpoint_id: &str,
) -> Result<(), String> {
    let endpoint = config
        .provider_endpoints
        .get(endpoint_id)
        .ok_or_else(|| format!("unknown endpoint `{endpoint_id}`"))?;
    if endpoint.account != account_id {
        return Err(format!(
            "endpoint `{endpoint_id}` does not belong to account `{account_id}`"
        ));
    }
    Ok(())
}

fn sync_account_default_endpoint(config: &mut jeikcode_config::config::Config, account_id: &str) {
    let Some(account) = config.provider_accounts.get(account_id) else {
        return;
    };
    let protocol = account.protocol.clone();
    let base_url = account.base_url.clone();
    if let Some(protocol) = protocol {
        config.set_account_default_protocol(account_id, &protocol);
    }
    if let Some(base_url) = base_url {
        config.set_account_default_base_url(account_id, Some(base_url));
    }
}

/// GET /provider-endpoints — sanitized endpoint catalog.
pub(crate) async fn get_provider_endpoints() -> axum::response::Response {
    let config = match load_config() {
        Ok(config) => config,
        Err(error) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
    };
    let endpoints: Vec<_> = config
        .provider_endpoints
        .iter()
        .map(|(id, endpoint)| {
            serde_json::json!({
                "id": id,
                "account": endpoint.account,
                "protocol": endpoint.protocol,
                "base_url": endpoint.base_url,
                "display_name": endpoint.display_name,
                "full_url": endpoint.compat.full_url.unwrap_or(false),
            })
        })
        .collect();
    Json(serde_json::json!({ "endpoints": endpoints })).into_response()
}

/// POST /provider-endpoints — create one concrete endpoint.
pub(crate) async fn create_provider_endpoint(
    Json(request): Json<EndpointRequest>,
) -> axum::response::Response {
    let endpoint = match validate_endpoint_request(&request) {
        Ok(endpoint) => endpoint,
        Err(error) => return json_error(StatusCode::BAD_REQUEST, error).into_response(),
    };
    let mut created_id = None;
    let committed = update_config(|config| {
        if !config.logical_accounts().contains_key(&endpoint.account) {
            anyhow::bail!("unknown account `{}`", endpoint.account);
        }
        if !config.provider_accounts.contains_key(&endpoint.account)
            && config.providers.contains_key(&endpoint.account)
        {
            config
                .upgrade_legacy_provider(&endpoint.account)
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        }
        let id = config.unique_endpoint_id(&request.id, None);
        config.provider_endpoints.insert(id.clone(), endpoint);
        if let Some(account) = config.provider_accounts.get_mut(&request.account) {
            if request.set_default || account.default_endpoint.is_none() {
                account.default_endpoint = Some(id.clone());
                if let Some(endpoint) = config.provider_endpoints.get(&id) {
                    let protocol = endpoint.protocol.clone();
                    let base_url = endpoint.base_url.clone();
                    config.set_account_default_protocol(&request.account, &protocol);
                    config.set_account_default_base_url(&request.account, Some(base_url));
                }
            }
        }
        created_id = Some(id);
        Ok(())
    });
    match committed {
        Ok(_) => Json(serde_json::json!({ "id": created_id })).into_response(),
        Err(error) => json_error(StatusCode::BAD_REQUEST, error).into_response(),
    }
}

/// PUT /provider-endpoints/:id — update endpoint transport facts.
pub(crate) async fn update_provider_endpoint(
    Path(id): Path<String>,
    Json(request): Json<EndpointRequest>,
) -> axum::response::Response {
    let mut endpoint = match validate_endpoint_request(&request) {
        Ok(endpoint) => endpoint,
        Err(error) => return json_error(StatusCode::BAD_REQUEST, error).into_response(),
    };
    let committed = update_config(|config| {
        if !config.provider_endpoints.contains_key(&id) {
            anyhow::bail!("endpoint `{id}` not found");
        }
        if !config.logical_accounts().contains_key(&endpoint.account) {
            anyhow::bail!("unknown account `{}`", endpoint.account);
        }
        if !config.provider_accounts.contains_key(&endpoint.account)
            && config.providers.contains_key(&endpoint.account)
        {
            config
                .upgrade_legacy_provider(&endpoint.account)
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        }
        let previous = config
            .provider_endpoints
            .get(&id)
            .cloned()
            .expect("checked above");
        endpoint.user_agent = previous.user_agent;
        endpoint.skip_tls_verify = previous.skip_tls_verify;
        endpoint.compat = previous.compat;
        endpoint.compat.full_url = request.full_url.then_some(true);
        endpoint.display_name = request.display_name.clone().or(previous.display_name);
        if previous.account != endpoint.account
            && config
                .provider_accounts
                .get(&previous.account)
                .is_some_and(|account| account.default_endpoint.as_deref() == Some(&id))
        {
            anyhow::bail!(
                "cannot move the account's default endpoint; choose another default first"
            );
        }
        for model in config.models.values() {
            if model.endpoint.as_deref() == Some(&id) && model.account != endpoint.account {
                anyhow::bail!("cannot move endpoint `{id}` while models still reference it");
            }
        }
        config.provider_endpoints.insert(id.clone(), endpoint);
        if request.set_default {
            if let Some(account) = config.provider_accounts.get_mut(&request.account) {
                account.default_endpoint = Some(id.clone());
            }
        }
        if config
            .provider_accounts
            .get(&request.account)
            .is_some_and(|account| account.default_endpoint.as_deref() == Some(&id))
        {
            if let Some(endpoint) = config.provider_endpoints.get(&id) {
                let protocol = endpoint.protocol.clone();
                let base_url = endpoint.base_url.clone();
                config.set_account_default_protocol(&request.account, &protocol);
                config.set_account_default_base_url(&request.account, Some(base_url));
            }
        }
        Ok(())
    });
    match committed {
        Ok(_) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(error) => json_error(StatusCode::BAD_REQUEST, error).into_response(),
    }
}

/// DELETE /provider-endpoints/:id — reject deletion while referenced.
pub(crate) async fn delete_provider_endpoint(Path(id): Path<String>) -> impl IntoResponse {
    let committed = update_config(|config| {
        if !config.provider_endpoints.contains_key(&id) {
            anyhow::bail!("endpoint `{id}` not found");
        }
        if config
            .models
            .values()
            .any(|model| model.endpoint.as_deref() == Some(&id))
        {
            anyhow::bail!("endpoint `{id}` is still referenced by a model");
        }
        let removed = config
            .provider_endpoints
            .remove(&id)
            .expect("checked above");
        for account in config.provider_accounts.values_mut() {
            if account.default_endpoint.as_deref() == Some(&id) {
                // Models following the account default keep working through the
                // compatibility account protocol/base_url after the named
                // endpoint is removed.
                account.protocol = Some(removed.protocol.clone());
                account.base_url = Some(removed.base_url.clone());
                account.default_endpoint = None;
            }
        }
        Ok(())
    });
    match committed {
        Ok(_) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(error) => json_error(StatusCode::BAD_REQUEST, error).into_response(),
    }
}

/// GET /providers - List all providers with sanitized info.
pub(crate) async fn get_providers() -> impl IntoResponse {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    let (default_selection, providers, accounts) = catalog_providers_and_accounts(&config);
    let endpoints: Vec<crate::EndpointInfo> = config
        .provider_endpoints
        .iter()
        .map(|(id, endpoint)| crate::EndpointInfo {
            id: id.clone(),
            account: endpoint.account.clone(),
            protocol: endpoint.protocol.clone(),
            base_url: endpoint.base_url.clone(),
            display_name: endpoint.display_name.clone(),
            full_url: endpoint.compat.full_url.unwrap_or(false),
        })
        .collect();

    Json(serde_json::json!({
        "default_provider": default_selection,
        "providers": providers,
        "accounts": accounts,
        "endpoints": endpoints,
    }))
    .into_response()
}

/// POST /providers - Create or replace a provider.
pub(crate) async fn create_provider(Json(req): Json<CreateProviderRequest>) -> impl IntoResponse {
    // Validate name
    let name = match validate_provider_name(&req.name) {
        Ok(n) => n,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, e).into_response(),
    };
    // Validate required fields
    if req.provider_type.trim().is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Provider type cannot be empty")
            .into_response();
    }
    if let Err(error) = provider_preset::validate_supported_protocol(&req.provider_type) {
        return json_error(StatusCode::BAD_REQUEST, error).into_response();
    }
    if req.model.trim().is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Model cannot be empty").into_response();
    }
    if req.context_window == Some(0) {
        return json_error(
            StatusCode::BAD_REQUEST,
            "context_window must be greater than zero",
        )
        .into_response();
    }
    // Validate thinking budget (0 is allowed to indicate disabled/off)
    if let Some(budget) = req.thinking_budget {
        if budget != 0 && budget < 1024 {
            return json_error(
                StatusCode::BAD_REQUEST,
                "thinking_budget must be >= 1024 (or 0 to disable)",
            )
            .into_response();
        }
    }
    if req
        .pricing
        .is_some_and(|pricing| pricing.validated().is_none())
    {
        return json_error(
            StatusCode::BAD_REQUEST,
            "pricing values must be finite and non-negative",
        )
        .into_response();
    }

    let context_window = req
        .context_window
        .unwrap_or_else(|| default_context_window_for(&req.provider_type));

    if let Some(ref acc_id) = req.account {
        let account_name = match validate_provider_name(acc_id) {
            Ok(id) => id,
            Err(e) => return json_error(StatusCode::BAD_REQUEST, e).into_response(),
        };
        let persisted_protocol =
            provider_preset::canonical_protocol_for_persistence(&req.provider_type);
        let mut is_new = false;
        let mut account_created = false;
        let mut claimed_default = false;
        let mut invalid_request = false;
        let mut final_name = name.clone();
        let config = match update_config(|config| {
            let (selection_id, resolved_display) = if req.allow_duplicate {
                let (sid, disp) =
                    config.resolve_unique_model_in_account(&account_name, &name, None);
                (sid, Some(disp))
            } else {
                (name.clone(), None)
            };
            final_name = selection_id.clone();
            is_new = !config.models.contains_key(&selection_id);
            if !config.provider_accounts.contains_key(&account_name)
                && config.providers.contains_key(&account_name)
            {
                config
                    .upgrade_legacy_provider(&account_name)
                    .map_err(|error| anyhow::anyhow!(error.to_string()))?;
            }
            if !config.provider_accounts.contains_key(&account_name) {
                account_created = true;
                let normalized_url =
                    normalize_base_url_for_protocol(&persisted_protocol, req.base_url.clone());
                config.provider_accounts.insert(
                    account_name.clone(),
                    ProviderAccountConfig {
                        provider: "custom".into(),
                        protocol: Some(persisted_protocol.clone()),
                        default_endpoint: None,
                        display_name: None,
                        api_key: req.api_key.clone(),
                        base_url: normalized_url,
                        user_agent: req.user_agent.clone(),
                        skip_tls_verify: req.skip_tls_verify,
                        enterprise_url: None,
                        ephemeral: false,
                        compat: Default::default(),
                        ..Default::default()
                    },
                );
            } else if let Some(acc) = config.provider_accounts.get_mut(&account_name) {
                // Existing account owns protocol / TLS. Adding a model may only
                // patch credentials when the request explicitly sends them —
                // never clobber skip_tls with the create-request default `false`.
                if req.api_key.is_some() {
                    acc.api_key = req.api_key.clone();
                }
                if req.base_url.is_some() {
                    let protocol = acc
                        .protocol
                        .clone()
                        .unwrap_or_else(|| persisted_protocol.clone());
                    acc.base_url = normalize_base_url_for_protocol(&protocol, req.base_url.clone());
                }
                if req.user_agent.is_some() {
                    acc.user_agent = req.user_agent.clone();
                }
            }
            sync_account_default_endpoint(config, &account_name);

            let profile = ModelProfileConfig {
                account: account_name.clone(),
                endpoint: req.endpoint.clone(),
                model: req.model.clone(),
                display_name: resolved_display,
                system_prompt: None,
                context_window: req.context_window,
                max_tokens: req.max_tokens,
                capable_model: None,
                thinking_type: req.thinking_type.clone(),
                thinking_keep: req.thinking_keep.clone(),
                reasoning_history: req.reasoning_history.clone(),
                reasoning_effort: req.reasoning_effort.clone(),
                reasoning_levels: normalize_reasoning_levels(req.reasoning_levels.clone()),
                thinking_enabled: req.thinking_enabled,
                thinking_budget: req.thinking_budget,
                compat: Default::default(),
                pricing: req.pricing.clone(),
                supports_vision: req.supports_vision,
                supports_video: req.supports_video,
                supports_audio: req.supports_audio,
                supports_rich_media: req.supports_rich_media,
                reasoning_model: req.reasoning_model,
            };
            if let Some(endpoint_id) = &req.endpoint {
                if !config
                    .provider_endpoints
                    .get(endpoint_id)
                    .is_some_and(|endpoint| endpoint.account == account_name)
                {
                    invalid_request = true;
                    anyhow::bail!(
                        "endpoint `{endpoint_id}` does not belong to account `{account_name}`"
                    );
                }
            }
            config.models.insert(selection_id.clone(), profile);

            let has_valid_default = config
                .effective_model_selection()
                .is_some_and(|s| config.selection_exists(&s));
            if req.set_default || !has_valid_default {
                claimed_default = true;
                config.default_model = Some(selection_id.clone());
                config.default_provider = selection_id;
            }
            Ok(())
        }) {
            Ok(config) => config,
            Err(error) if invalid_request => {
                return json_error(StatusCode::BAD_REQUEST, error).into_response();
            }
            Err(error) => {
                return json_error(StatusCode::INTERNAL_SERVER_ERROR, error).into_response();
            }
        };

        if account_created {
            crate::provider_activity::record_account_created(&account_name);
        }
        if is_new {
            crate::provider_activity::record_model_created(Some(&account_name), &final_name);
        }
        if claimed_default {
            crate::provider_activity::record_model_used(Some(&account_name), &final_name);
        }

        let default_selection = config.effective_model_selection().unwrap_or_default();
        let p = config.provider_config_for_selection(&final_name).unwrap();
        let info = model_provider_info(&config, &final_name, &p, &default_selection);
        let status = if is_new {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        };
        if claimed_default && !default_selection.is_empty() {
            crate::publish_model_config(None, Some(&default_selection), None, false);
        }
        crate::publish_global(crate::GlobalWireEvent::ConfigReloaded);
        return (status, Json(info)).into_response();
    }

    let persisted_legacy_protocol =
        provider_preset::canonical_protocol_for_persistence(&req.provider_type);
    let provider = ProviderConfig {
        base_url: normalize_base_url_for_protocol(&persisted_legacy_protocol, req.base_url),
        provider_type: persisted_legacy_protocol,
        api_key: req.api_key,
        model: req.model,
        system_prompt: None,
        user_agent: req.user_agent,
        context_window,
        max_tokens: req.max_tokens,
        thinking_type: req.thinking_type,
        thinking_keep: req.thinking_keep,
        reasoning_history: req.reasoning_history,
        reasoning_effort: req.reasoning_effort,
        reasoning_levels: normalize_reasoning_levels(req.reasoning_levels),
        thinking_enabled: req.thinking_enabled,
        thinking_budget: req.thinking_budget,
        skip_tls_verify: req.skip_tls_verify,
        ephemeral: false,
        capable_model: None,
        compat: Default::default(),
        pricing: req.pricing,
        supports_vision: req.supports_vision,
        supports_video: req.supports_video,
        supports_audio: req.supports_audio,
        supports_rich_media: req.supports_rich_media,
        reasoning_model: req.reasoning_model,
    };

    let mut is_new = false;
    let mut claimed_default = false;
    let mut final_name = name.clone();
    let config = match update_config(|config| {
        if req.allow_duplicate {
            final_name = config.unique_selection_id(&name, None);
        }
        is_new = !config.providers.contains_key(&final_name);
        config.providers.insert(final_name.clone(), provider);
        // Only claim the default when there isn't already a valid one — check the
        // effective selection (new-schema `default_model` or legacy
        // `default_provider`) so a CodingPlan default isn't wrongly clobbered.
        let has_valid_default = config
            .effective_model_selection()
            .is_some_and(|s| config.selection_exists(&s));
        if req.set_default || !has_valid_default {
            claimed_default = true;
            config.default_model = Some(final_name.clone());
            config.default_provider = final_name.clone();
        }
        Ok(())
    }) {
        Ok(config) => config,
        Err(error) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
    };

    if is_new {
        crate::provider_activity::record_model_created(None, &final_name);
    }
    if claimed_default {
        crate::provider_activity::record_model_used(None, &final_name);
    }

    let default_selection = config.effective_model_selection().unwrap_or_default();
    let p = config.provider_config_for_selection(&final_name).unwrap();
    let status = if is_new {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    if claimed_default && !default_selection.is_empty() {
        crate::publish_model_config(None, Some(&default_selection), None, false);
    }
    crate::publish_global(crate::GlobalWireEvent::ConfigReloaded);
    (
        status,
        Json(model_provider_info(
            &config,
            &final_name,
            &p,
            &default_selection,
        )),
    )
        .into_response()
}

/// PATCH /providers/:name - Partially update a provider.
pub(crate) async fn patch_provider(
    Path(name): Path<String>,
    Json(req): Json<PatchProviderRequest>,
) -> impl IntoResponse {
    if req
        .provider_type
        .as_deref()
        .is_some_and(|value| value.trim().is_empty())
    {
        return json_error(StatusCode::BAD_REQUEST, "Provider type cannot be empty")
            .into_response();
    }
    if let Some(error) = req
        .provider_type
        .as_deref()
        .and_then(|value| provider_preset::validate_supported_protocol(value).err())
    {
        return json_error(StatusCode::BAD_REQUEST, error).into_response();
    }
    if let Some(error) = req
        .context_window
        .and_then(|value| (value == 0).then_some("context_window must be greater than zero"))
    {
        return json_error(StatusCode::BAD_REQUEST, error).into_response();
    }
    if req
        .pricing
        .as_ref()
        .and_then(|pricing| *pricing)
        .is_some_and(|pricing| pricing.validated().is_none())
    {
        return json_error(
            StatusCode::BAD_REQUEST,
            "pricing values must be finite and non-negative",
        )
        .into_response();
    }
    if req
        .model
        .as_deref()
        .is_some_and(|value| value.trim().is_empty())
    {
        return json_error(StatusCode::BAD_REQUEST, "Model cannot be empty").into_response();
    }
    if req
        .thinking_budget
        .as_ref()
        .and_then(|budget| budget.as_ref())
        .is_some_and(|budget| *budget != 0 && *budget < 1024)
    {
        return json_error(
            StatusCode::BAD_REQUEST,
            "thinking_budget must be >= 1024 (or 0 to disable)",
        )
        .into_response();
    }
    let validated_account = match req.account.as_deref() {
        Some(raw) => match validate_provider_name(raw) {
            Ok(id) => Some(id),
            Err(error) => return json_error(StatusCode::BAD_REQUEST, error).into_response(),
        },
        None => None,
    };
    let requested_name = match req.name.as_deref() {
        Some(new_name) => {
            let trimmed = new_name.trim();
            if trimmed == name {
                None
            } else {
                match validate_provider_name(trimmed) {
                    Ok(valid) => Some(valid),
                    Err(error) => {
                        return json_error(StatusCode::BAD_REQUEST, error).into_response()
                    }
                }
            }
        }
        None => None,
    };
    let mut final_name = requested_name.clone().unwrap_or_else(|| name.clone());

    let mut missing = false;
    let mut conflict = false;
    let mut invalid_request = false;
    let config = match update_config(|config| {
        let legacy_conflict = |cfg: &jeikcode_config::config::Config, candidate: &str| {
            candidate != name
                && (cfg.providers.contains_key(candidate)
                    || cfg.models.contains_key(candidate)
                    || cfg.provider_accounts.contains_key(candidate))
        };

        if config.providers.contains_key(&name) {
            if final_name != name {
                if req.allow_duplicate {
                    final_name = config.unique_selection_id(&final_name, Some(&name));
                } else if legacy_conflict(config, &final_name) {
                    conflict = true;
                    anyhow::bail!("provider {final_name:?} already exists");
                }
            }
            let existing = config.providers.get_mut(&name).expect("checked above");
            let touches_proto_or_url = req.provider_type.is_some() || req.base_url.is_some();
            if let Some(value) = req.provider_type {
                existing.provider_type =
                    provider_preset::canonical_protocol_for_persistence(&value);
            }
            if let Some(value) = req.model {
                existing.model = value;
            }
            if req.clear_api_key {
                existing.api_key = None;
            } else if let Some(value) = req.api_key {
                existing.api_key = value;
            }
            if req.clear_base_url {
                existing.base_url = None;
            } else if let Some(value) = req.base_url {
                existing.base_url = value;
            }
            if touches_proto_or_url && !req.clear_base_url {
                existing.base_url = normalize_base_url_for_protocol(
                    &existing.provider_type,
                    existing.base_url.take(),
                );
            }
            if req.clear_user_agent {
                existing.user_agent = None;
            } else if let Some(value) = req.user_agent {
                existing.user_agent = value;
            }
            if let Some(value) = req.context_window {
                existing.context_window = value;
            }
            if req.clear_max_tokens {
                existing.max_tokens = None;
            } else if let Some(value) = req.max_tokens {
                existing.max_tokens = value;
            }
            if let Some(value) = req.thinking_enabled {
                existing.thinking_enabled = value;
            }
            if let Some(value) = req.thinking_budget {
                existing.thinking_budget = value;
            }
            if let Some(value) = req.thinking_type {
                existing.thinking_type = value;
            }
            if let Some(value) = req.thinking_keep {
                existing.thinking_keep = value;
            }
            if let Some(value) = req.reasoning_history {
                existing.reasoning_history = value;
            }
            if let Some(value) = req.reasoning_effort {
                existing.reasoning_effort = value;
            }
            if let Some(value) = req.reasoning_levels {
                existing.reasoning_levels = normalize_reasoning_levels(value);
            }
            if let Some(value) = req.skip_tls_verify {
                existing.skip_tls_verify = value;
            }
            if req.clear_pricing {
                existing.pricing = None;
            } else if let Some(value) = req.pricing {
                existing.pricing = value;
            }
            if req.clear_supports_vision {
                existing.supports_vision = None;
            } else if let Some(value) = req.supports_vision {
                existing.supports_vision = value;
            }
            if req.clear_supports_video {
                existing.supports_video = None;
            } else if let Some(value) = req.supports_video {
                existing.supports_video = value;
            }
            if req.clear_supports_audio {
                existing.supports_audio = None;
            } else if let Some(value) = req.supports_audio {
                existing.supports_audio = value;
            }
            if req.clear_supports_rich_media {
                existing.supports_rich_media = None;
            } else if let Some(value) = req.supports_rich_media {
                existing.supports_rich_media = value;
            }
            if req.clear_reasoning_model {
                existing.reasoning_model = None;
            } else if let Some(value) = req.reasoning_model {
                existing.reasoning_model = value;
            }
            if final_name != name {
                let provider = config.providers.remove(&name).expect("validated above");
                config.providers.insert(final_name.clone(), provider);
                if config.default_provider == name {
                    config.default_provider = final_name.clone();
                }
                if config.default_model.as_deref() == Some(&name) {
                    config.default_model = Some(final_name.clone());
                }
            }
            Ok(())
        } else if config.models.contains_key(&name) {
            let orig_account = config.models[&name].account.clone();
            let orig_display = config.models[&name]
                .display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&name)
                .to_string();
            let (resolved_key, resolved_display_opt) = if req.allow_duplicate {
                let target_account = validated_account
                    .clone()
                    .unwrap_or_else(|| orig_account.clone());
                let target_display = requested_name
                    .clone()
                    .unwrap_or_else(|| orig_display.clone());
                if target_account == orig_account && target_display == orig_display {
                    (name.clone(), config.models[&name].display_name.clone())
                } else {
                    let (key, disp) = config.resolve_unique_model_in_account(
                        &target_account,
                        &target_display,
                        Some(&name),
                    );
                    (key, Some(disp))
                }
            } else {
                if legacy_conflict(config, &final_name) {
                    conflict = true;
                    anyhow::bail!("provider {final_name:?} already exists");
                }
                (
                    final_name.clone(),
                    config.models[&name].display_name.clone(),
                )
            };
            final_name = resolved_key.clone();

            let mut existing_model = config.models.remove(&name).expect("checked above");
            if let Some(disp) = resolved_display_opt {
                existing_model.display_name = Some(disp);
            }
            if let Some(value) = req.model {
                existing_model.model = value;
            }
            if req.clear_context_window {
                existing_model.context_window = None;
            } else if let Some(value) = req.context_window {
                existing_model.context_window = Some(value);
            }
            if req.clear_max_tokens {
                existing_model.max_tokens = None;
            } else if let Some(value) = req.max_tokens {
                existing_model.max_tokens = value;
            }
            if let Some(value) = req.thinking_enabled {
                existing_model.thinking_enabled = value;
            }
            if let Some(value) = req.thinking_budget {
                existing_model.thinking_budget = value;
            }
            if let Some(value) = req.thinking_type {
                existing_model.thinking_type = value;
            }
            if let Some(value) = req.thinking_keep {
                existing_model.thinking_keep = value;
            }
            if let Some(value) = req.reasoning_history {
                existing_model.reasoning_history = value;
            }
            if let Some(value) = req.reasoning_effort {
                existing_model.reasoning_effort = value;
            }
            if let Some(value) = req.reasoning_levels {
                existing_model.reasoning_levels = normalize_reasoning_levels(value);
            }
            if req.clear_pricing {
                existing_model.pricing = None;
            } else if let Some(value) = req.pricing {
                existing_model.pricing = value;
            }
            if req.clear_supports_vision {
                existing_model.supports_vision = None;
            } else if let Some(value) = req.supports_vision {
                existing_model.supports_vision = value;
            }
            if req.clear_supports_video {
                existing_model.supports_video = None;
            } else if let Some(value) = req.supports_video {
                existing_model.supports_video = value;
            }
            if req.clear_supports_audio {
                existing_model.supports_audio = None;
            } else if let Some(value) = req.supports_audio {
                existing_model.supports_audio = value;
            }
            if req.clear_supports_rich_media {
                existing_model.supports_rich_media = None;
            } else if let Some(value) = req.supports_rich_media {
                existing_model.supports_rich_media = value;
            }
            if req.clear_reasoning_model {
                existing_model.reasoning_model = None;
            } else if let Some(value) = req.reasoning_model {
                existing_model.reasoning_model = value;
            }
            if let Some(new_account) = validated_account {
                if !config.logical_accounts().contains_key(&new_account) {
                    invalid_request = true;
                    anyhow::bail!("unknown account `{new_account}`");
                }
                if new_account != existing_model.account {
                    existing_model.endpoint = None;
                }
                existing_model.account = new_account;
            }
            if let Some(value) = req.endpoint {
                if let Some(endpoint_id) = &value {
                    if !config
                        .provider_endpoints
                        .get(endpoint_id)
                        .is_some_and(|endpoint| endpoint.account == existing_model.account)
                    {
                        invalid_request = true;
                        anyhow::bail!(
                            "endpoint `{endpoint_id}` does not belong to account `{}`",
                            existing_model.account
                        );
                    }
                }
                existing_model.endpoint = value;
            }

            let account_id = existing_model.account.clone();
            if let Some(acc) = config.provider_accounts.get_mut(&account_id) {
                apply_provider_patch_to_account(
                    acc,
                    AccountPatchFields {
                        provider_type: req.provider_type,
                        clear_api_key: req.clear_api_key,
                        api_key: req.api_key,
                        clear_base_url: req.clear_base_url,
                        base_url: req.base_url,
                        clear_user_agent: req.clear_user_agent,
                        user_agent: req.user_agent,
                        skip_tls_verify: req.skip_tls_verify,
                    },
                );
                let protocol = acc.protocol.clone();
                let base_url = acc.base_url.clone();
                config.set_account_default_protocol(
                    &account_id,
                    protocol.as_deref().unwrap_or("chat-completions"),
                );
                if let Some(base_url) = base_url {
                    config.set_account_default_base_url(&account_id, Some(base_url));
                }
            } else if req.provider_type.is_some() || req.base_url.is_some() || req.api_key.is_some()
            {
                let protocol = req
                    .provider_type
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(provider_preset::canonical_protocol_for_persistence)
                    .unwrap_or_else(|| "chat-completions".into());
                let base_url = normalize_base_url_for_protocol(&protocol, req.base_url.flatten());
                config.provider_accounts.insert(
                    account_id,
                    ProviderAccountConfig {
                        provider: "custom".into(),
                        protocol: Some(protocol.clone()),
                        default_endpoint: None,
                        display_name: None,
                        api_key: req.api_key.flatten(),
                        base_url,
                        user_agent: req.user_agent.flatten(),
                        skip_tls_verify: req.skip_tls_verify.unwrap_or(false),
                        enterprise_url: None,
                        ephemeral: false,
                        compat: Default::default(),
                        ..Default::default()
                    },
                );
            }

            config.models.insert(final_name.clone(), existing_model);
            if config.default_model.as_deref() == Some(&name) {
                config.default_model = Some(final_name.clone());
            }
            if config.default_provider == name {
                config.default_provider = final_name.clone();
            }
            Ok(())
        } else if config.provider_accounts.contains_key(&name) {
            if final_name != name {
                if req.allow_duplicate {
                    final_name = config.unique_account_id(&final_name, Some(&name));
                } else if legacy_conflict(config, &final_name) {
                    conflict = true;
                    anyhow::bail!("provider {final_name:?} already exists");
                }
            }
            let acc = config
                .provider_accounts
                .get_mut(&name)
                .expect("checked above");
            apply_provider_patch_to_account(
                acc,
                AccountPatchFields {
                    provider_type: req.provider_type,
                    clear_api_key: req.clear_api_key,
                    api_key: req.api_key,
                    clear_base_url: req.clear_base_url,
                    base_url: req.base_url,
                    clear_user_agent: req.clear_user_agent,
                    user_agent: req.user_agent,
                    skip_tls_verify: req.skip_tls_verify,
                },
            );
            let protocol = acc.protocol.clone();
            let base_url = acc.base_url.clone();
            config.set_account_default_protocol(
                &name,
                protocol.as_deref().unwrap_or("chat-completions"),
            );
            if let Some(base_url) = base_url {
                config.set_account_default_base_url(&name, Some(base_url));
            }
            if final_name != name {
                let acc = config.provider_accounts.remove(&name).unwrap();
                config.provider_accounts.insert(final_name.clone(), acc);
                for m in config.models.values_mut() {
                    if m.account == name {
                        m.account = final_name.clone();
                    }
                }
                for endpoint in config.provider_endpoints.values_mut() {
                    if endpoint.account == name {
                        endpoint.account = final_name.clone();
                    }
                }
            }
            Ok(())
        } else {
            missing = true;
            anyhow::bail!("provider {name:?} not found");
        }
    }) {
        Ok(config) => config,
        Err(_) if missing => {
            return json_error(
                StatusCode::NOT_FOUND,
                format!("Provider '{}' not found", name),
            )
            .into_response();
        }
        Err(_) if conflict => {
            return json_error(
                StatusCode::CONFLICT,
                format!("Provider '{final_name}' already exists"),
            )
            .into_response();
        }
        Err(error) if invalid_request => {
            return json_error(StatusCode::BAD_REQUEST, error).into_response();
        }
        Err(error) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
    };

    if final_name != name {
        if let Some(m) = config.models.get(&final_name) {
            crate::provider_activity::rename_model(&name, &final_name, Some(&m.account));
        } else if config.providers.contains_key(&final_name) {
            crate::provider_activity::rename_model(&name, &final_name, None);
        } else if config.provider_accounts.contains_key(&final_name) {
            crate::provider_activity::rename_account(&name, &final_name);
        }
    }

    let default_provider = config.effective_model_selection().unwrap_or_default();
    if final_name != name && final_name == default_provider && !default_provider.is_empty() {
        crate::publish_model_config(None, Some(&default_provider), None, false);
    }
    crate::publish_global(crate::GlobalWireEvent::ConfigReloaded);
    if let Some(p) = config.provider_config_for_selection(&final_name) {
        Json(model_provider_info(
            &config,
            &final_name,
            &p,
            &default_provider,
        ))
        .into_response()
    } else if let Some(acc) = config.logical_accounts().get(&final_name) {
        let activity = crate::provider_activity::snapshot();
        let (last_used_at, created_at, use_count) =
            crate::provider_activity::effective_account_activity(&activity, &final_name, &[]);
        let info = ProviderInfo {
            name: final_name.clone(),
            provider_type: acc.provider.clone(),
            model: String::new(),
            base_url: acc.base_url.clone(),
            has_api_key: acc.api_key.as_ref().is_some_and(|k| !k.is_empty()),
            requires_login: false,
            is_default: false,
            context_window: 128_000,
            context_window_override: None,
            max_tokens: None,
            thinking_enabled: None,
            thinking_budget: None,
            thinking_type: None,
            thinking_keep: None,
            reasoning_history: None,
            reasoning_effort: None,
            reasoning_levels: None,
            skip_tls_verify: acc.skip_tls_verify,
            ephemeral: acc.ephemeral,
            pricing: None,
            supports_vision: None,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: None,
            account: Some(final_name.clone()),
            provider_id: Some(acc.provider.clone()),
            endpoint: acc.default_endpoint.clone(),
            display_name: None,
            last_used_at,
            created_at,
            use_count,
        };
        Json(info).into_response()
    } else {
        json_error(
            StatusCode::NOT_FOUND,
            format!("Provider '{}' not found", final_name),
        )
        .into_response()
    }
}

/// POST /providers/:name/clone - Clone a model profile 1:1 under the same account.
pub(crate) async fn clone_provider(Path(name): Path<String>) -> impl IntoResponse {
    let mut missing = false;
    let mut cloned_key = String::new();
    let config = match update_config(|config| {
        let source = match config
            .models
            .get(&name)
            .cloned()
            .or_else(|| config.logical_models().get(&name).cloned())
        {
            Some(model) => model,
            None => {
                missing = true;
                anyhow::bail!("model {name:?} not found");
            }
        };
        let account_prefix = format!("{}/", source.account);
        let desired_display = source
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                let raw = name.strip_prefix(&account_prefix).unwrap_or(name.as_str());
                let trimmed = raw.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            })
            .unwrap_or_else(|| {
                if source.model.trim().is_empty() {
                    name.clone()
                } else {
                    source.model.trim().to_string()
                }
            });
        // 统一沿用模型键尾缀规则：第 1 个保持无后缀，副本依次追加 `-2`、`-3`...
        let base_display = strip_numeric_clone_suffix(&desired_display, &source.model);
        let (new_key, _) =
            config.resolve_unique_model_in_account(&source.account, &base_display, None);
        let mut cloned = source;
        cloned.display_name = None;
        config.models.insert(new_key.clone(), cloned);
        cloned_key = new_key;
        Ok(())
    }) {
        Ok(c) => c,
        Err(_) if missing => {
            return json_error(
                StatusCode::NOT_FOUND,
                format!("Provider '{}' not found", name),
            )
            .into_response();
        }
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };

    crate::publish_global(crate::GlobalWireEvent::ConfigReloaded);
    let default_provider = config.effective_model_selection().unwrap_or_default();
    if let Some(p) = config.provider_config_for_selection(&cloned_key) {
        (
            StatusCode::CREATED,
            Json(model_provider_info(
                &config,
                &cloned_key,
                &p,
                &default_provider,
            )),
        )
            .into_response()
    } else {
        json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Provider '{}' vanished after clone", cloned_key),
        )
        .into_response()
    }
}

/// 若被复制的模型本身已是 `model-2` 之类的副本，回退到原始 `wire_model` 作为前缀以分配 `-3` 而不是 `-2-2`。
fn strip_numeric_clone_suffix(desired: &str, wire_model: &str) -> String {
    let wire = wire_model.trim();
    if !wire.is_empty() && desired.len() > wire.len() + 1 {
        if let Some(rest) = desired.strip_prefix(wire) {
            if let Some(digits) = rest.strip_prefix('-') {
                if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
                    return wire.to_string();
                }
            }
        }
    }
    desired.to_string()
}

/// DELETE /providers/:name - Delete a provider.
pub(crate) async fn delete_provider(Path(name): Path<String>) -> impl IntoResponse {
    let mut missing = false;
    let mut deleted_account = false;
    let mut deleted_models: Vec<String> = Vec::new();
    let config = match update_config(|config| {
        let removed_legacy = config.providers.remove(&name).is_some();
        let removed_model = config.models.remove(&name).is_some();
        let removed_account = if !removed_legacy && !removed_model {
            if config.provider_accounts.remove(&name).is_some() {
                deleted_models = config
                    .models
                    .iter()
                    .filter(|(_, m)| m.account == name)
                    .map(|(k, _)| k.clone())
                    .collect();
                config.models.retain(|_, m| m.account != name);
                config
                    .provider_endpoints
                    .retain(|_, endpoint| endpoint.account != name);
                true
            } else {
                false
            }
        } else {
            false
        };
        deleted_account = removed_account;
        if !removed_legacy && !removed_model && !removed_account {
            missing = true;
            anyhow::bail!("provider {name:?} not found");
        }
        if config.default_provider == name || config.default_model.as_deref() == Some(&name) {
            config.default_model = None;
            config.default_provider = config
                .models
                .keys()
                .min()
                .cloned()
                .or_else(|| config.providers.keys().min().cloned())
                .unwrap_or_default();
        }
        Ok(())
    }) {
        Ok(config) => config,
        Err(_) if missing => {
            return json_error(
                StatusCode::NOT_FOUND,
                format!("Provider '{}' not found", name),
            )
            .into_response();
        }
        Err(error) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
    };

    if deleted_account {
        crate::provider_activity::remove_account(&name);
        for mid in &deleted_models {
            crate::provider_activity::remove_model(mid);
        }
    } else {
        crate::provider_activity::remove_model(&name);
    }

    let (default_selection, providers, accounts) = catalog_providers_and_accounts(&config);
    if !default_selection.is_empty() {
        crate::publish_model_config(None, Some(&default_selection), None, false);
    }
    crate::publish_global(crate::GlobalWireEvent::ConfigReloaded);

    Json(serde_json::json!({
        "default_provider": default_selection,
        "providers": providers,
        "accounts": accounts,
    }))
    .into_response()
}

/// POST /providers/:name/default - Set default provider.
pub(crate) async fn set_default_provider(Path(name): Path<String>) -> impl IntoResponse {
    let mut missing = false;
    let requested = name.clone();
    let config = match update_config(|config| {
        if !config.selection_exists(&requested) {
            missing = true;
            anyhow::bail!("provider {requested:?} not found");
        }
        // `default_model` is the canonical selection (`effective_model_selection`
        // prefers it); keep the legacy `default_provider` synced so a new-schema
        // selection actually takes effect.
        config.default_model = Some(requested.clone());
        config.default_provider = requested.clone();
        Ok(())
    }) {
        Ok(config) => config,
        Err(_) if missing => {
            return json_error(
                StatusCode::NOT_FOUND,
                format!("Provider '{}' not found", name),
            )
            .into_response();
        }
        Err(error) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
    };

    let account = config
        .logical_models()
        .get(&requested)
        .map(|m| m.account.clone());
    crate::provider_activity::record_model_used(account.as_deref(), &requested);
    crate::publish_model_config(None, Some(&requested), None, false);
    crate::publish_global(crate::GlobalWireEvent::ConfigReloaded);

    Json(config_response(&config)).into_response()
}

/// PATCH /providers/:name/thinking - Update thinking settings.
pub(crate) async fn patch_thinking(
    Path(name): Path<String>,
    Json(req): Json<PatchThinkingRequest>,
) -> impl IntoResponse {
    if let Some(budget) = req.budget {
        if budget < 1024 {
            return json_error(StatusCode::BAD_REQUEST, "thinking_budget must be >= 1024")
                .into_response();
        }
    }
    let mut missing = false;
    let config = match update_config(|config| {
        // Schema-aware write so the webui thinking editor works on a new-schema
        // / folded CodingPlan model (which lives in `[models.*]`, not
        // `[providers.*]`). Cloned reads keep the closure re-runnable under CAS.
        let found = config.update_selection_reasoning(&name, |r| {
            if let Some(enabled) = req.enabled {
                *r.thinking_enabled = Some(enabled);
            }
            if let Some(budget) = req.budget {
                *r.thinking_budget = Some(budget);
            } else if req.enabled == Some(true) && r.thinking_budget.is_none() {
                *r.thinking_budget = Some(10000);
            }
            if let Some(tt) = req.thinking_type.clone() {
                *r.thinking_type = tt;
            }
            if let Some(tk) = req.keep.clone() {
                *r.thinking_keep = tk;
            }
            if let Some(rh) = req.reasoning_history.clone() {
                *r.reasoning_history = rh;
            }
            if let Some(re) = req.reasoning_effort.clone() {
                *r.reasoning_effort = re;
            }
        });
        if !found {
            missing = true;
            anyhow::bail!("provider {name:?} not found");
        }
        Ok(())
    }) {
        Ok(config) => config,
        Err(_) if missing => {
            return json_error(
                StatusCode::NOT_FOUND,
                format!("Provider '{}' not found", name),
            )
            .into_response();
        }
        Err(error) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
    };

    let default_selection = config.effective_model_selection().unwrap_or_default();
    let Some(p) = config.provider_config_for_selection(&name) else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Provider '{name}' vanished after update"),
        )
        .into_response();
    };
    if name == default_selection && !default_selection.is_empty() {
        crate::publish_model_config(
            None,
            Some(&name),
            Some(crate::ModelEffortWire {
                reasoning_effort: p.reasoning_effort.clone(),
                thinking_budget: p.thinking_budget,
            }),
            false,
        );
    }
    crate::publish_global(crate::GlobalWireEvent::ConfigReloaded);
    Json(model_provider_info(&config, &name, &p, &default_selection)).into_response()
}

fn normalize_base_url_for_protocol(protocol: &str, base_url: Option<String>) -> Option<String> {
    if provider_preset::ProviderType::from_alias(protocol)
        == Some(provider_preset::ProviderType::Gemini)
    {
        return base_url.map(|url| {
            let trimmed = url.trim();
            if trimmed.is_empty() {
                String::new()
            } else {
                provider_preset::normalize_gemini_base_url(trimmed)
            }
        });
    }
    base_url
}

struct AccountPatchFields {
    provider_type: Option<String>,
    clear_api_key: bool,
    api_key: Option<Option<String>>,
    clear_base_url: bool,
    base_url: Option<Option<String>>,
    clear_user_agent: bool,
    user_agent: Option<Option<String>>,
    skip_tls_verify: Option<bool>,
}

fn apply_provider_patch_to_account(acc: &mut ProviderAccountConfig, req: AccountPatchFields) {
    let touches_proto_or_url = req.provider_type.is_some() || req.base_url.is_some();
    if let Some(value) = req.provider_type {
        acc.protocol = Some(provider_preset::canonical_protocol_for_persistence(&value));
    }
    if req.clear_api_key {
        acc.api_key = None;
    } else if let Some(value) = req.api_key {
        acc.api_key = value;
    }
    if req.clear_base_url {
        acc.base_url = None;
    } else if let Some(value) = req.base_url {
        acc.base_url = value;
    }
    if touches_proto_or_url && !req.clear_base_url {
        let protocol = acc.protocol.clone().unwrap_or_else(|| acc.provider.clone());
        acc.base_url = normalize_base_url_for_protocol(&protocol, acc.base_url.take());
    }
    if req.clear_user_agent {
        acc.user_agent = None;
    } else if let Some(value) = req.user_agent {
        acc.user_agent = value;
    }
    if let Some(value) = req.skip_tls_verify {
        acc.skip_tls_verify = value;
    }
}

fn apply_account_fields(acc: &mut ProviderAccountConfig, req: &CreateOrUpdateAccountRequest) {
    let protocol_or_url_touched =
        req.protocol.is_some() || req.provider_type.is_some() || req.base_url.is_some();
    let provider_id = req
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|provider| !provider.is_empty());
    if let Some(provider) = provider_id {
        acc.provider = provider.to_string();
    }
    let protocol = req.protocol.as_deref().or(req.provider_type.as_deref());
    if let Some(protocol) = protocol {
        if !protocol.trim().is_empty() {
            acc.protocol = Some(provider_preset::canonical_protocol_for_persistence(
                protocol,
            ));
        }
    }
    if req.clear_api_key {
        acc.api_key = None;
    } else if let Some(key) = req.api_key.clone() {
        acc.api_key = key;
    }
    if req.clear_base_url {
        acc.base_url = None;
    } else if let Some(url) = req.base_url.clone() {
        acc.base_url = url;
    }
    if protocol_or_url_touched && !req.clear_base_url {
        let protocol = acc.protocol.clone().unwrap_or_else(|| acc.provider.clone());
        acc.base_url = normalize_base_url_for_protocol(&protocol, acc.base_url.take());
    }
    if let Some(skip) = req.skip_tls_verify {
        acc.skip_tls_verify = skip;
    }
}

/// POST /provider-accounts / PUT /provider-accounts/:id
///
/// `POST` creates a new account (appending `-2`, `-3`, ... on case-insensitive name
/// collision so identical display names never overwrite existing accounts).
/// `PUT /provider-accounts/:id` updates in place or renames `path_id` and rewires
/// every `[models.*].account` that pointed at the old id.
pub(crate) async fn create_or_update_provider_account(
    path_id: Option<Path<String>>,
    Json(req): Json<CreateOrUpdateAccountRequest>,
) -> impl IntoResponse {
    if let Some(provider) = req
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|provider| !provider.is_empty())
    {
        if jeikcode_config::config::provider_catalog::require_provider(provider).is_none() {
            return json_error(
                StatusCode::BAD_REQUEST,
                format!("unknown provider `{provider}`"),
            )
            .into_response();
        }
    }
    for protocol in [req.protocol.as_deref(), req.provider_type.as_deref()]
        .into_iter()
        .flatten()
    {
        if let Some(error) = provider_preset::validate_supported_protocol(protocol).err() {
            return json_error(StatusCode::BAD_REQUEST, error).into_response();
        }
    }
    let is_create = path_id.is_none();
    let raw_path = path_id
        .map(|Path(id)| id)
        .or_else(|| req.id.clone())
        .unwrap_or_default();
    let path_id = match validate_provider_name(&raw_path) {
        Ok(id) => id,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, e).into_response(),
    };
    let requested_new_id = match req.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => match validate_provider_name(raw) {
            Ok(id) => id,
            Err(e) => return json_error(StatusCode::BAD_REQUEST, e).into_response(),
        },
        None => path_id.clone(),
    };

    let mut conflict = false;
    let mut missing = false;
    let mut invalid_request = false;
    let mut resolved_id = requested_new_id.clone();
    let config = match update_config(|config| {
        if is_create {
            resolved_id = config.unique_account_id(&requested_new_id, None);
            let mut acc = ProviderAccountConfig {
                provider: req
                    .provider
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| "custom".into()),
                protocol: req
                    .protocol
                    .as_deref()
                    .or(req.provider_type.as_deref())
                    .filter(|s| !s.trim().is_empty())
                    .map(provider_preset::canonical_protocol_for_persistence),
                default_endpoint: None,
                display_name: None,
                api_key: None,
                base_url: None,
                user_agent: None,
                skip_tls_verify: false,
                enterprise_url: None,
                ephemeral: false,
                compat: Default::default(),
                ..Default::default()
            };
            apply_account_fields(&mut acc, &req);
            if let Some(endpoint_id) = req.default_endpoint.clone() {
                if let Err(error) =
                    validate_account_default_endpoint(config, &resolved_id, &endpoint_id)
                {
                    invalid_request = true;
                    anyhow::bail!(error);
                }
                acc.default_endpoint = Some(endpoint_id);
            }
            config.provider_accounts.insert(resolved_id.clone(), acc);
            return Ok(());
        }

        if requested_new_id != path_id {
            if req.deduplicate {
                resolved_id = config.unique_account_id(&requested_new_id, Some(&path_id));
            } else if config.provider_accounts.contains_key(&requested_new_id)
                || config.providers.contains_key(&requested_new_id)
            {
                conflict = true;
                anyhow::bail!("account `{requested_new_id}` already exists");
            }
            let mut acc = if let Some(existing) = config.provider_accounts.remove(&path_id) {
                existing
            } else if let Some(legacy) = config.providers.remove(&path_id) {
                ProviderAccountConfig {
                    provider: legacy.provider_type,
                    protocol: None,
                    display_name: None,
                    api_key: legacy.api_key,
                    base_url: legacy.base_url,
                    user_agent: legacy.user_agent,
                    skip_tls_verify: legacy.skip_tls_verify,
                    enterprise_url: None,
                    ephemeral: false,
                    compat: legacy.compat,
                    ..Default::default()
                }
            } else {
                missing = true;
                anyhow::bail!("account `{path_id}` not found");
            };
            let original_provider = acc.provider.clone();
            apply_account_fields(&mut acc, &req);
            if req
                .provider
                .as_deref()
                .map(str::trim)
                .filter(|provider| !provider.is_empty())
                .is_some_and(|provider| provider != original_provider)
            {
                invalid_request = true;
                anyhow::bail!("cannot change provider identity of account `{path_id}`");
            }
            if let Some(endpoint_id) = req.default_endpoint.clone() {
                if let Err(error) =
                    validate_account_default_endpoint(config, &path_id, &endpoint_id)
                {
                    invalid_request = true;
                    anyhow::bail!(error);
                }
                acc.default_endpoint = Some(endpoint_id);
            }
            config.provider_accounts.insert(resolved_id.clone(), acc);
            for model in config.models.values_mut() {
                if model.account == path_id {
                    model.account = resolved_id.clone();
                }
            }
            for endpoint in config.provider_endpoints.values_mut() {
                if endpoint.account == path_id {
                    endpoint.account = resolved_id.clone();
                }
            }
            sync_account_default_endpoint(config, &resolved_id);
            return Ok(());
        }

        if !config.provider_accounts.contains_key(&path_id)
            && config.providers.contains_key(&path_id)
        {
            config
                .upgrade_legacy_provider(&path_id)
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        }
        let requested_default_endpoint = match req.default_endpoint.as_deref() {
            Some(endpoint_id) => {
                if let Err(error) = validate_account_default_endpoint(config, &path_id, endpoint_id)
                {
                    invalid_request = true;
                    anyhow::bail!(error);
                }
                Some(endpoint_id.to_string())
            }
            None => None,
        };
        let acc = config
            .provider_accounts
            .entry(path_id.clone())
            .or_insert_with(|| ProviderAccountConfig {
                provider: req
                    .provider
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| "custom".into()),
                protocol: req
                    .protocol
                    .as_deref()
                    .or(req.provider_type.as_deref())
                    .filter(|s| !s.trim().is_empty())
                    .map(provider_preset::canonical_protocol_for_persistence),
                default_endpoint: None,
                display_name: None,
                api_key: None,
                base_url: None,
                user_agent: None,
                skip_tls_verify: false,
                enterprise_url: None,
                ephemeral: false,
                compat: Default::default(),
                ..Default::default()
            });
        let original_provider = acc.provider.clone();
        apply_account_fields(acc, &req);
        if req
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|provider| !provider.is_empty())
            .is_some_and(|provider| provider != original_provider)
        {
            invalid_request = true;
            anyhow::bail!("cannot change provider identity of account `{path_id}`");
        }
        if let Some(endpoint_id) = requested_default_endpoint {
            acc.default_endpoint = Some(endpoint_id);
        }
        sync_account_default_endpoint(config, &path_id);
        Ok(())
    }) {
        Ok(c) => c,
        Err(_) if conflict => {
            return json_error(
                StatusCode::CONFLICT,
                format!("account '{resolved_id}' already exists"),
            )
            .into_response();
        }
        Err(_) if missing => {
            return json_error(
                StatusCode::NOT_FOUND,
                format!("account '{path_id}' not found"),
            )
            .into_response();
        }
        Err(error) if invalid_request => {
            return json_error(StatusCode::BAD_REQUEST, error).into_response();
        }
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    if is_create {
        crate::provider_activity::record_account_created(&resolved_id);
    } else if resolved_id != path_id {
        crate::provider_activity::rename_account(&path_id, &resolved_id);
    }

    let Some(acc) = config.provider_accounts.get(&resolved_id) else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("account '{resolved_id}' vanished after update"),
        )
        .into_response();
    };
    let activity = crate::provider_activity::snapshot();
    let logical_models = config.logical_models();
    let model_ids: Vec<&str> = logical_models
        .iter()
        .filter(|(_, m)| m.account == resolved_id)
        .map(|(id, _)| id.as_str())
        .collect();
    let (last_used_at, created_at, use_count) =
        crate::provider_activity::effective_account_activity(&activity, &resolved_id, &model_ids);
    let status = if is_create {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    crate::publish_global(crate::GlobalWireEvent::ConfigReloaded);
    (
        status,
        Json(crate::AccountInfo {
            id: resolved_id,
            provider: acc.provider.clone(),
            provider_type: acc.protocol.clone().unwrap_or_else(|| acc.provider.clone()),
            protocol: acc.protocol.clone(),
            default_endpoint: acc.default_endpoint.clone(),
            base_url: acc.base_url.clone(),
            has_api_key: acc.api_key.as_ref().is_some_and(|k| !k.is_empty()),
            skip_tls_verify: acc.skip_tls_verify,
            last_used_at,
            created_at,
            use_count,
        }),
    )
        .into_response()
}

/// POST /provider-accounts/:id/clone - Clone an account, its endpoints, and its models 1:1.
pub(crate) async fn clone_provider_account(Path(id): Path<String>) -> impl IntoResponse {
    let mut missing = false;
    let mut cloned_id = String::new();
    let config = match update_config(|config| {
        let source_account = match config
            .provider_accounts
            .get(&id)
            .cloned()
            .or_else(|| config.logical_accounts().get(&id).cloned())
        {
            Some(account) => account,
            None => {
                missing = true;
                anyhow::bail!("account {id:?} not found");
            }
        };
        let new_id = config.unique_account_id(&id, None);
        cloned_id = new_id.clone();

        // 按 key 排序克隆端点，确保生成的端点 ID 后缀顺序稳定。
        let mut source_endpoints: Vec<(String, ProviderEndpointConfig)> = config
            .provider_endpoints
            .iter()
            .filter(|(_, endpoint)| endpoint.account == id)
            .map(|(endpoint_id, endpoint)| (endpoint_id.clone(), endpoint.clone()))
            .collect();
        source_endpoints.sort_by(|a, b| a.0.cmp(&b.0));

        let mut endpoint_map: HashMap<String, String> = HashMap::new();
        let old_prefix = format!("{id}-");
        for (old_endpoint_id, mut endpoint) in source_endpoints {
            let base_endpoint_id = old_endpoint_id
                .strip_prefix(&old_prefix)
                .map(|suffix| format!("{new_id}-{suffix}"))
                .unwrap_or_else(|| format!("{new_id}-{old_endpoint_id}"));
            let new_endpoint_id = config.unique_endpoint_id(&base_endpoint_id, None);
            endpoint.account = new_id.clone();
            config
                .provider_endpoints
                .insert(new_endpoint_id.clone(), endpoint);
            endpoint_map.insert(old_endpoint_id, new_endpoint_id);
        }

        let mut cloned_account = source_account;
        cloned_account.ephemeral = false;
        cloned_account.default_endpoint = cloned_account
            .default_endpoint
            .and_then(|old_endpoint_id| endpoint_map.get(&old_endpoint_id).cloned());
        config
            .provider_accounts
            .insert(new_id.clone(), cloned_account);

        // 同步 1:1 克隆该提供商下的模型，但不抢占当前默认模型。
        let mut source_models: Vec<(String, ModelProfileConfig)> = config
            .logical_models()
            .into_iter()
            .filter(|(_, model)| model.account == id)
            .collect();
        source_models.sort_by(|a, b| a.0.cmp(&b.0));

        let account_prefix = format!("{id}/");
        for (old_model_key, mut model) in source_models {
            let had_display_name = model
                .display_name
                .as_deref()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty());
            let desired_display = model
                .display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    old_model_key
                        .strip_prefix(&account_prefix)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| {
                    if model.model.trim().is_empty() {
                        old_model_key.clone()
                    } else {
                        model.model.trim().to_string()
                    }
                });
            let (new_model_key, resolved_display) =
                config.resolve_unique_model_in_account(&new_id, &desired_display, None);
            model.account = new_id.clone();
            model.endpoint = model
                .endpoint
                .and_then(|old_endpoint_id| endpoint_map.get(&old_endpoint_id).cloned());
            model.display_name = if had_display_name || resolved_display != desired_display {
                Some(resolved_display)
            } else {
                None
            };
            config.models.insert(new_model_key, model);
        }
        Ok(())
    }) {
        Ok(c) => c,
        Err(_) if missing => {
            return json_error(StatusCode::NOT_FOUND, format!("account '{id}' not found"))
                .into_response();
        }
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };

    crate::provider_activity::record_account_created(&cloned_id);
    let Some(acc) = config.provider_accounts.get(&cloned_id) else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("account '{cloned_id}' vanished after clone"),
        )
        .into_response();
    };
    let activity = crate::provider_activity::snapshot();
    let logical_models = config.logical_models();
    let model_ids: Vec<&str> = logical_models
        .iter()
        .filter(|(_, m)| m.account == cloned_id)
        .map(|(k, _)| k.as_str())
        .collect();
    let (last_used_at, created_at, use_count) =
        crate::provider_activity::effective_account_activity(&activity, &cloned_id, &model_ids);
    crate::publish_global(crate::GlobalWireEvent::ConfigReloaded);
    (
        StatusCode::CREATED,
        Json(crate::AccountInfo {
            id: cloned_id,
            provider: acc.provider.clone(),
            provider_type: acc.protocol.clone().unwrap_or_else(|| acc.provider.clone()),
            protocol: acc.protocol.clone(),
            default_endpoint: acc.default_endpoint.clone(),
            base_url: acc.base_url.clone(),
            has_api_key: acc.api_key.as_ref().is_some_and(|k| !k.is_empty()),
            skip_tls_verify: acc.skip_tls_verify,
            last_used_at,
            created_at,
            use_count,
        }),
    )
        .into_response()
}

/// DELETE /provider-accounts/:id
pub(crate) async fn delete_provider_account(Path(id): Path<String>) -> impl IntoResponse {
    let mut missing = false;
    let mut deleted_models: Vec<String> = Vec::new();
    let config = match update_config(|config| {
        let removed_account = config.provider_accounts.remove(&id).is_some();
        let removed_legacy = config.providers.remove(&id).is_some();
        if !removed_account && !removed_legacy {
            missing = true;
            anyhow::bail!("account {id:?} not found");
        }
        deleted_models = config
            .models
            .iter()
            .filter(|(_, m)| m.account == id)
            .map(|(k, _)| k.clone())
            .collect();
        config.models.retain(|_, m| m.account != id);
        config
            .provider_endpoints
            .retain(|_, endpoint| endpoint.account != id);
        if config.default_provider == id || config.default_model.as_deref() == Some(&id) {
            config.default_model = None;
            config.default_provider = config
                .models
                .keys()
                .min()
                .cloned()
                .or_else(|| config.providers.keys().min().cloned())
                .unwrap_or_default();
        }
        Ok(())
    }) {
        Ok(c) => c,
        Err(_) if missing => {
            return json_error(StatusCode::NOT_FOUND, format!("Account '{}' not found", id))
                .into_response();
        }
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };

    crate::provider_activity::remove_account(&id);
    for mid in &deleted_models {
        crate::provider_activity::remove_model(mid);
    }
    let default_selection = config.effective_model_selection().unwrap_or_default();
    if !default_selection.is_empty() {
        crate::publish_model_config(None, Some(&default_selection), None, false);
    }
    crate::publish_global(crate::GlobalWireEvent::ConfigReloaded);

    Json(serde_json::json!({
        "success": true,
        "default_provider": default_selection,
    }))
    .into_response()
}

// ============================================================================
// Upstream model catalog (WebUI / TUI parity)
// ============================================================================

/// POST /providers/upstream-models — list model ids from an upstream base_url.
/// Mirrors TUI `upstream_models::fetch_upstream_model_ids` so the WebUI model-id
/// field can offer a filterable catalog for openai / responses / anthropic / gemini.
#[derive(Debug, Deserialize)]
pub(crate) struct UpstreamModelsRequest {
    /// Wire protocol: `chat-completions` / `responses` / `anthropic` / `gemini` (plus legacy aliases).
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    /// Prefer this account's stored key / base_url / protocol when the form left
    /// those fields blank (WebUI "add model under existing provider").
    #[serde(default)]
    pub account: Option<String>,
    /// When editing an existing selection, reuse its stored key if the form left
    /// api_key blank.
    #[serde(default)]
    pub provider_name: Option<String>,
    #[serde(default)]
    pub skip_tls_verify: bool,
    /// 为 true 时不做模型目录列举，而是经解析后的传输发一次极小「Hi」请求，
    /// 返回 `{ok, latency_ms}`（探活）。
    #[serde(default)]
    pub probe: bool,
    /// Optional named endpoint; inherits its account/protocol/base URL.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// 探活目标模型 id（`probe=true` 时必填）。
    #[serde(default)]
    pub model: String,
}

const MAX_UPSTREAM_MODELS_BODY_BYTES: usize = 4 * 1024 * 1024;

/// Resolved transport facts for an upstream `/models` probe.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UpstreamResolve {
    protocol: String,
    base_url: String,
    api_key: String,
    skip_tls_verify: bool,
    custom_base_url: bool,
    full_url: bool,
    provider_id: String,
    endpoint_id: Option<String>,
}

/// Check whether `candidate` shares the exact `(scheme, host, port, userinfo, query)`
/// and matches or extends the segment-aligned path prefix of `saved`, preventing saved
/// credentials from being redirected to another origin, tenant query, or sibling path.
fn urls_match_origin_and_prefix(candidate: &str, saved: &str) -> bool {
    let Ok(cand_url) = reqwest::Url::parse(candidate.trim()) else {
        return false;
    };
    let Ok(saved_url) = reqwest::Url::parse(saved.trim()) else {
        return false;
    };
    if !cand_url.scheme().eq_ignore_ascii_case(saved_url.scheme()) {
        return false;
    }
    let Some(cand_host) = cand_url.host_str() else {
        return false;
    };
    let Some(saved_host) = saved_url.host_str() else {
        return false;
    };
    let cand_norm = jeikcode_capabilities::security::network::normalize_host(cand_host);
    let saved_norm = jeikcode_capabilities::security::network::normalize_host(saved_host);
    if !cand_norm.eq_ignore_ascii_case(saved_norm) {
        return false;
    }
    if cand_url.port_or_known_default() != saved_url.port_or_known_default() {
        return false;
    }
    if cand_url.username() != saved_url.username() || cand_url.password() != saved_url.password() {
        return false;
    }
    if cand_url.query() != saved_url.query() {
        return false;
    }
    let cand_path = cand_url.path().trim_end_matches('/');
    let saved_path = saved_url.path().trim_end_matches('/');
    if saved_path.is_empty() {
        return true;
    }
    cand_path == saved_path || cand_path.starts_with(&format!("{saved_path}/"))
}

fn urls_share_origin(a: &reqwest::Url, b: &reqwest::Url) -> bool {
    let (Some(ha), Some(hb)) = (a.host_str(), b.host_str()) else {
        return false;
    };
    a.scheme().eq_ignore_ascii_case(b.scheme())
        && jeikcode_capabilities::security::network::normalize_host(ha)
            .eq_ignore_ascii_case(jeikcode_capabilities::security::network::normalize_host(hb))
        && a.port_or_known_default() == b.port_or_known_default()
}

#[derive(Clone)]
struct CachedUpstreamModels {
    fetched_at: Instant,
    models: Vec<UpstreamModel>,
}

const UPSTREAM_MODEL_CACHE_CAPACITY: usize = 32;
const UPSTREAM_MODEL_CACHE_TTL: Duration = Duration::from_secs(60 * 60);

static UPSTREAM_MODEL_CACHE: OnceLock<Mutex<HashMap<String, CachedUpstreamModels>>> =
    OnceLock::new();

fn upstream_cache() -> &'static Mutex<HashMap<String, CachedUpstreamModels>> {
    UPSTREAM_MODEL_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Non-blocking summary of the upstream model discovery cache.
pub(crate) fn cache_stats_json() -> serde_json::Value {
    match upstream_cache().try_lock() {
        Ok(g) => serde_json::json!({
            "entries": g.len(),
            "models_total": g.values().map(|v| v.models.len()).sum::<usize>(),
        }),
        Err(_) => serde_json::json!({ "contended": true }),
    }
}

fn upstream_cache_key(req: &UpstreamModelsRequest, resolved: &UpstreamResolve) -> String {
    let owner = req
        .account
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| format!("account:{value}"))
        .or_else(|| {
            req.provider_name
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| format!("provider:{value}"))
        })
        .unwrap_or_else(|| format!("url:{}", resolved.base_url));
    format!("{owner}\n{}\n{}", resolved.protocol, resolved.base_url)
}

fn remember_upstream_models(key: String, models: Vec<UpstreamModel>) {
    let mut cache = upstream_cache().lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    cache.retain(|_, entry| now.duration_since(entry.fetched_at) < UPSTREAM_MODEL_CACHE_TTL);
    if cache.len() >= UPSTREAM_MODEL_CACHE_CAPACITY {
        if let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, entry)| entry.fetched_at)
            .map(|(key, _)| key.clone())
        {
            cache.remove(&oldest);
        }
    }
    cache.insert(
        key,
        CachedUpstreamModels {
            fetched_at: now,
            models,
        },
    );
}

fn cached_upstream_models(key: &str) -> Option<Vec<UpstreamModel>> {
    let mut cache = upstream_cache().lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let entry = cache.get_mut(key)?;
    if now.duration_since(entry.fetched_at) >= UPSTREAM_MODEL_CACHE_TTL {
        cache.remove(key);
        return None;
    }
    Some(entry.models.clone())
}

/// Fill blank form fields from `account` (then `provider_name`), matching TUI
/// `upstream_spec_for_account`. Rejects reusing saved/env credentials when the caller
/// overrides `base_url` with a mismatched origin/userinfo/query/path-prefix.
fn resolve_upstream_request(req: &UpstreamModelsRequest) -> Result<UpstreamResolve, String> {
    let config = load_config().ok();
    resolve_upstream_request_with_config(req, config.as_ref())
}

fn resolve_upstream_request_with_config(
    req: &UpstreamModelsRequest,
    config: Option<&jeikcode_config::config::Config>,
) -> Result<UpstreamResolve, String> {
    let caller_base_url = req.base_url.trim().to_string();
    let caller_supplied_base_url = !caller_base_url.is_empty();
    let caller_key = req
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_string);
    let caller_supplied_key = caller_key.is_some();

    let mut saved_endpoint: Option<(String, String, String, bool, String, bool)> = None;
    if let Some(endpoint_id) = req.endpoint.as_deref() {
        let config =
            config.ok_or_else(|| "endpoint resolution requires a loaded config".to_string())?;
        let endpoint = config
            .provider_endpoints
            .get(endpoint_id)
            .ok_or_else(|| format!("unknown endpoint `{endpoint_id}`"))?;
        if req
            .account
            .as_deref()
            .map(str::trim)
            .filter(|account| !account.is_empty())
            .is_some_and(|account| account != endpoint.account)
        {
            return Err(format!(
                "endpoint `{endpoint_id}` belongs to account `{}`, not `{}`",
                endpoint.account,
                req.account.as_deref().unwrap_or_default()
            ));
        }
        let resolved = config
            .resolve_account_endpoint(&endpoint.account, Some(endpoint_id))
            .map_err(|error| error.to_string())?;
        saved_endpoint = Some((
            endpoint.account.clone(),
            resolved.protocol,
            resolved.base_url.unwrap_or_default(),
            resolved.skip_tls_verify,
            endpoint_id.to_string(),
            resolved.compat.full_url.unwrap_or(false),
        ));
    } else if let Some(account_id) = req
        .account
        .as_deref()
        .map(str::trim)
        .filter(|account| !account.is_empty())
    {
        if let Some(config) = config {
            if config.logical_accounts().contains_key(account_id) {
                let resolved = config
                    .resolve_account_endpoint(account_id, None)
                    .map_err(|error| error.to_string())?;
                let provider_id = config
                    .logical_accounts()
                    .get(account_id)
                    .map(|account| account.provider.clone())
                    .unwrap_or_else(|| "custom".to_string());
                saved_endpoint = Some((
                    account_id.to_string(),
                    resolved.protocol,
                    resolved.base_url.unwrap_or_default(),
                    resolved.skip_tls_verify,
                    resolved.id.unwrap_or_default(),
                    resolved.compat.full_url.unwrap_or(false),
                ));
                let _ = provider_id;
            }
        }
    }

    let selected_provider = req
        .provider_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .and_then(|name| config.and_then(|config| config.provider_config_for_selection(name)));

    let mut protocol = req.protocol.trim().to_string();
    let mut base_url = caller_base_url.clone();
    if let Some((_, saved_protocol, saved_base_url, _, _, _)) = &saved_endpoint {
        if !saved_protocol.is_empty() {
            protocol = saved_protocol.clone();
        }
        if base_url.is_empty() {
            base_url = saved_base_url.clone();
        }
    } else if let Some(provider) = &selected_provider {
        if protocol.is_empty() {
            protocol = provider.provider_type.clone();
        }
        if base_url.is_empty() {
            base_url = provider.base_url.clone().unwrap_or_default();
        }
    }

    let saved_base_url = saved_endpoint
        .as_ref()
        .map(|(_, _, base_url, _, _, _)| base_url.clone())
        .or_else(|| {
            selected_provider
                .as_ref()
                .and_then(|provider| provider.base_url.clone())
        });
    let custom_base_url = caller_supplied_base_url
        && !saved_base_url
            .as_deref()
            .is_some_and(|saved| urls_match_origin_and_prefix(&caller_base_url, saved));

    let mut api_key = caller_key.unwrap_or_default();
    if api_key.is_empty() && !custom_base_url {
        if let Some((account_id, _, _, _, _, _)) = &saved_endpoint {
            api_key = config
                .and_then(|config| config.resolve_account_api_key(account_id))
                .unwrap_or_default();
        }
        if api_key.is_empty() {
            if let Some(provider) = &selected_provider {
                api_key = provider.resolved_api_key().unwrap_or_default();
            }
        }
    }
    if custom_base_url && !caller_supplied_key {
        let has_saved_key = saved_endpoint
            .as_ref()
            .is_some_and(|(account_id, _, _, _, _, _)| {
                config
                    .and_then(|config| config.resolve_account_api_key(account_id))
                    .is_some_and(|key| !key.trim().is_empty())
            })
            || selected_provider.as_ref().is_some_and(|provider| {
                provider
                    .resolved_api_key()
                    .is_some_and(|key| !key.trim().is_empty())
            });
        if has_saved_key {
            return Err(
                "refusing to reuse saved API key for a custom base_url; supply api_key explicitly"
                    .into(),
            );
        }
    }

    let mut skip_tls_verify = req.skip_tls_verify;
    if !custom_base_url {
        skip_tls_verify |= saved_endpoint
            .as_ref()
            .map(|(_, _, _, skip_tls_verify, _, _)| *skip_tls_verify)
            .unwrap_or_else(|| {
                selected_provider
                    .as_ref()
                    .is_some_and(|provider| provider.skip_tls_verify)
            });
    }
    if base_url.trim().is_empty() {
        return Err("base_url is required".into());
    }
    if protocol.trim().is_empty() {
        protocol = "openai".into();
    }
    provider_preset::validate_supported_protocol(&protocol).map_err(str::to_string)?;

    let saved_full_url = if custom_base_url {
        false
    } else {
        saved_endpoint
            .as_ref()
            .map(|(_, _, _, _, _, full_url)| *full_url)
            .unwrap_or_else(|| {
                selected_provider
                    .as_ref()
                    .is_some_and(|provider| provider.compat.full_url.unwrap_or(false))
            })
    };
    let (provider_id, endpoint_id) =
        if let Some((account_id, _, _, _, endpoint_id, _)) = saved_endpoint {
            let provider_id = config
                .and_then(|config| {
                    config
                        .logical_accounts()
                        .get(&account_id)
                        .map(|account| account.provider.clone())
                })
                .unwrap_or_else(|| "custom".to_string());
            (
                provider_id,
                (!endpoint_id.is_empty()).then_some(endpoint_id),
            )
        } else if selected_provider.is_some() {
            ("custom".to_string(), None)
        } else {
            ("custom".to_string(), None)
        };
    Ok(UpstreamResolve {
        protocol,
        base_url,
        api_key,
        skip_tls_verify,
        custom_base_url,
        full_url: saved_full_url,
        provider_id,
        endpoint_id,
    })
}

fn is_redirect_error_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("http redirect (")
        || message
            .split_whitespace()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|w| {
                matches!(w[0], "300" | "301" | "302" | "303" | "304" | "307" | "308")
                    && w[1].eq_ignore_ascii_case("redirect")
            })
}

fn upstream_models_error_response(
    status: StatusCode,
    endpoint: Option<&str>,
    error: impl Into<String>,
) -> axum::response::Response {
    let message = error.into();
    let lower = message.to_ascii_lowercase();
    let code = if is_redirect_error_message(&message) {
        Some("redirect_blocked")
    } else if lower.contains("ssrf") {
        Some("ssrf_blocked")
    } else {
        None
    };
    let mut body = serde_json::json!({ "error": message });
    if let Some(code) = code {
        body["code"] = serde_json::json!(code);
    }
    if let Some(ep) = endpoint.map(str::trim).filter(|s| !s.is_empty()) {
        body["endpoint"] = serde_json::json!(ep);
    }
    (status, Json(body)).into_response()
}

fn with_endpoint_context(endpoint: &str, error: String) -> String {
    let ep = endpoint.trim();
    let ep_match = ep.trim_end_matches('/');
    if ep.is_empty() || error.contains(ep) || (!ep_match.is_empty() && error.contains(ep_match)) {
        error
    } else {
        format!("{ep} {error}")
    }
}

const MAX_UPSTREAM_ERROR_BODY_BYTES: usize = 2048;
const MAX_UPSTREAM_ERROR_CHARS: usize = 240;

fn format_dns_resolution(dns_pin: Option<&(String, Vec<std::net::SocketAddr>)>) -> Option<String> {
    let (_, addrs) = dns_pin?;
    if addrs.is_empty() {
        return None;
    }
    let mut ips: Vec<String> = Vec::new();
    for addr in addrs {
        let ip = addr.ip().to_string();
        if !ips.contains(&ip) {
            ips.push(ip);
        }
    }
    if ips.is_empty() {
        return None;
    }
    let shown = if ips.len() > 4 {
        format!("{}, …(+{})", ips[..4].join(", "), ips.len() - 4)
    } else {
        ips.join(", ")
    };
    Some(format!("dns: {shown}"))
}

fn extract_upstream_error_detail(raw_bytes: &[u8], api_key: &str) -> Option<String> {
    if raw_bytes.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(raw_bytes);
    let extracted = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| {
                    e.get("message")
                        .and_then(|m| m.as_str())
                        .or_else(|| e.as_str())
                })
                .or_else(|| v.get("message").and_then(|m| m.as_str()))
                .or_else(|| v.get("detail").and_then(|m| m.as_str()))
                .map(str::to_string)
        })
        .unwrap_or_else(|| text.into_owned());
    let mut cleaned: String = extracted
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if !api_key.is_empty() && api_key.len() >= 4 {
        cleaned = cleaned.replace(api_key, "***");
    }
    if cleaned.is_empty() {
        return None;
    }
    if cleaned.chars().count() > MAX_UPSTREAM_ERROR_CHARS {
        let head: String = cleaned.chars().take(MAX_UPSTREAM_ERROR_CHARS).collect();
        Some(format!("{head}…"))
    } else {
        Some(cleaned)
    }
}

async fn read_capped_error_body(mut resp: reqwest::Response) -> Vec<u8> {
    let mut buf = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        let remaining = MAX_UPSTREAM_ERROR_BODY_BYTES.saturating_sub(buf.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        buf.extend_from_slice(&chunk[..take]);
        if buf.len() >= MAX_UPSTREAM_ERROR_BODY_BYTES {
            break;
        }
    }
    buf
}

fn format_upstream_redirect_error(
    status: StatusCode,
    base_url: &reqwest::Url,
    location_header: Option<&reqwest::header::HeaderValue>,
    dns_info: Option<&str>,
) -> String {
    let code = status.as_u16();
    let dns_suffix = dns_info.map(|d| format!(" [{d}]")).unwrap_or_default();
    let Some(raw_loc) = location_header.and_then(|v| v.to_str().ok()) else {
        return format!("{base_url} {code} redirect{dns_suffix}");
    };
    let sanitized: String = raw_loc
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    if sanitized.is_empty() {
        return format!("{base_url} {code} redirect{dns_suffix}");
    }
    format!("{base_url} {code} redirect -> {sanitized}{dns_suffix}")
}

pub(crate) async fn list_upstream_models(
    Json(req): Json<UpstreamModelsRequest>,
) -> impl IntoResponse {
    let resolved = match resolve_upstream_request(&req) {
        Ok(v) => v,
        Err(error) => return json_error(StatusCode::BAD_REQUEST, error).into_response(),
    };
    let config = load_config().unwrap_or_default();
    let policy =
        jeikcode_capabilities::security::network::effective_upstream_models_policy(&config);
    let parsed_base =
        match jeikcode_capabilities::security::network::validate_url(&resolved.base_url, &policy) {
            Ok(url) => url,
            Err(error) => {
                return upstream_models_error_response(
                    StatusCode::BAD_REQUEST,
                    Some(&resolved.base_url),
                    with_endpoint_context(&resolved.base_url, error),
                );
            }
        };
    let target = match jeikcode_capabilities::security::network::validate_and_pin_target(
        &parsed_base,
        &policy,
    )
    .await
    {
        Ok(target) => target,
        Err(error) => {
            return upstream_models_error_response(
                StatusCode::BAD_REQUEST,
                Some(&resolved.base_url),
                with_endpoint_context(&resolved.base_url, error),
            );
        }
    };
    let effective_skip_tls = resolved.skip_tls_verify || target.allow_self_signed_tls;
    // 探活分支：走与真实对话相同的 provider 链路，只发一条「Hi」（无工具/无系统提示词），
    // 无论成败都返回 200，由前端渲染 OK(绿)/Failed(红)。
    if req.probe {
        let model = req.model.trim();
        if model.is_empty() {
            return json_error(StatusCode::BAD_REQUEST, "model is required for probe")
                .into_response();
        }
        let mut probe_resolved = resolved;
        probe_resolved.skip_tls_verify = effective_skip_tls;
        let http_policy = jeikcode_capabilities::http_pool::ProviderHttpPolicy {
            follow_redirects: false,
            dns_pin: target.dns_pin,
        };
        return match probe_via_provider(&config, &req, &probe_resolved, model, http_policy).await {
            ProbeOutcome {
                ok: true,
                latency_ms,
                ..
            } => Json(serde_json::json!({
                "ok": true,
                "latency_ms": latency_ms,
            }))
            .into_response(),
            ProbeOutcome {
                ok: false,
                latency_ms,
                error,
            } => Json(serde_json::json!({
                "ok": false,
                "latency_ms": latency_ms,
                "error": error.unwrap_or_default(),
            }))
            .into_response(),
        };
    }
    if !req.probe && resolved.full_url {
        return json_error(
            StatusCode::BAD_REQUEST,
            "cannot fetch model list for a full-URL endpoint; add model IDs manually",
        )
        .into_response();
    }
    match fetch_upstream_models_with_policy(
        &resolved.protocol,
        &resolved.base_url,
        &resolved.api_key,
        effective_skip_tls,
        policy,
        &parsed_base,
        target.dns_pin,
    )
    .await
    {
        Ok(models) => {
            let models: Vec<UpstreamModel> = models
                .into_iter()
                .map(|mut model| {
                    model.recommended_endpoint =
                        jeikcode_capabilities::provider::is_recommended_model_endpoint(
                            &resolved.provider_id,
                            &resolved.base_url,
                            &resolved.protocol,
                            &model.id,
                            Some(&model),
                        );
                    model
                })
                .collect();
            let ids: Vec<String> = models.iter().map(|model| model.id.clone()).collect();
            remember_upstream_models(upstream_cache_key(&req, &resolved), models.clone());
            Json(serde_json::json!({ "models": ids, "entries": models })).into_response()
        }
        Err(error) => upstream_models_error_response(
            StatusCode::BAD_GATEWAY,
            Some(&resolved.base_url),
            with_endpoint_context(&resolved.base_url, error),
        ),
    }
}

/// Local-only capability recommendation for the currently selected model id.
#[derive(Debug, Deserialize)]
pub(crate) struct ModelCapabilitiesRequest {
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub provider_name: Option<String>,
    #[serde(default)]
    pub skip_tls_verify: bool,
    pub endpoint: Option<String>,
    pub model: String,
}

pub(crate) async fn model_capabilities(
    Json(req): Json<ModelCapabilitiesRequest>,
) -> impl IntoResponse {
    let model = req.model.trim();
    if model.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "model is required").into_response();
    }
    let list_request = UpstreamModelsRequest {
        protocol: req.protocol.clone(),
        base_url: req.base_url.clone(),
        api_key: None,
        account: req.account.clone(),
        provider_name: req.provider_name.clone(),
        skip_tls_verify: req.skip_tls_verify,
        probe: false,
        endpoint: req.endpoint.clone(),
        model: req.model.clone(),
    };
    let resolved = match resolve_upstream_request(&list_request) {
        Ok(resolved) => resolved,
        Err(error) => return json_error(StatusCode::BAD_REQUEST, error).into_response(),
    };
    let vendor = cached_upstream_models(&upstream_cache_key(&list_request, &resolved))
        .and_then(|models| models.into_iter().find(|entry| entry.id == model));
    Json(
        jeikcode_capabilities::provider::resolve_model_capabilities_for_provider(
            &resolved.provider_id,
            &resolved.base_url,
            model,
            vendor.as_ref(),
        ),
    )
    .into_response()
}

/// 探活结果：首字耗时始终上报（成功 = 首字延迟，失败 = 报错前耗时）。
struct ProbeOutcome {
    ok: bool,
    latency_ms: u64,
    error: Option<String>,
}

/// 探活入口：包裹真实对话链路，把「首字延迟 / 错误」统一成前端 DTO。
async fn probe_via_provider(
    config: &jeikcode_config::config::Config,
    req: &UpstreamModelsRequest,
    resolved: &UpstreamResolve,
    model: &str,
    http_policy: jeikcode_capabilities::http_pool::ProviderHttpPolicy,
) -> ProbeOutcome {
    let started = std::time::Instant::now();
    let outcome = probe_via_provider_inner(config, req, resolved, model, http_policy).await;
    ProbeOutcome {
        ok: outcome.is_ok(),
        latency_ms: started.elapsed().as_millis() as u64,
        error: outcome.err(),
    }
}

/// 构建探活运行配置：
/// - 仅当 `provider_name` 精确解析为模型条目时才继承其配置（绝不回退到首个无关模型）；
/// - 调用方覆盖 `base_url` 时清除 `extra_headers`、`extra_body`、`auth_mode`、`user_agent` 等含凭据字段；
/// - 始终注入已校验并固定 DNS 的 `ProviderHttpPolicy`。
fn build_probe_runtime_config(
    config: &jeikcode_config::config::Config,
    working_dir: &std::path::Path,
    req: &UpstreamModelsRequest,
    resolved: &UpstreamResolve,
    model: &str,
    http_policy: jeikcode_capabilities::http_pool::ProviderHttpPolicy,
) -> jeikcode_coding::CodingRuntimeConfig {
    let exact_model_selection = req
        .provider_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| config.resolve_model(Some(s)).is_ok());

    let mut runtime = if let Some(selection) = exact_model_selection {
        let mut rt = jeikcode_coding::CodingRuntimeConfig::from_config(
            config,
            working_dir,
            Some(selection),
            false,
            false,
        );
        if resolved.custom_base_url {
            rt.compat.extra_headers = None;
            rt.compat.extra_body = None;
            rt.compat.auth_mode = None;
            rt.user_agent = None;
            rt.provider_name.clear();
        }
        rt
    } else {
        let mut rt = jeikcode_coding::CodingRuntimeConfig::from_config(
            &jeikcode_config::config::Config::default(),
            working_dir,
            None,
            false,
            false,
        );
        rt.timeouts = jeikcode_coding::resolve_timeout_policy(&config.coding);
        rt.preferred_language = Some(jeikcode_config::i18n::resolve_initial_locale(
            None,
            config.language,
        ));
        rt.provider_name.clear();
        rt
    };
    runtime.api_key = resolved.api_key.clone();
    runtime.provider_id = resolved.provider_id.clone();
    runtime.endpoint_id = resolved.endpoint_id.clone();
    if !resolved.custom_base_url {
        if resolved.full_url {
            runtime.compat.full_url = Some(true);
        }
        if let Some(ep_id) = resolved.endpoint_id.as_deref() {
            if let Some(ep) = config.provider_endpoints.get(ep_id) {
                if ep.compat.full_url.is_some() {
                    runtime.compat.full_url = ep.compat.full_url;
                }
            }
        }
    }
    runtime.base_url = resolved.base_url.clone();
    runtime.model = model.to_string();
    runtime.provider_type = resolved.protocol.clone();
    runtime.skip_tls_verify = resolved.skip_tls_verify;
    // 探活是一次性的极短请求：不挂 MCP、不跑 agent 循环，只要首字。
    runtime.mcp = false;
    runtime.max_tokens = Some(16);
    runtime.http_policy = http_policy;
    runtime
}

/// 探活：走与真实对话**完全相同**的 provider 构建链（同一工厂、同一套认证头、
/// User-Agent、TLS、协议适配与会话头），只把工具与系统提示词去掉，发一条「Hi」。
///
/// 旧实现自己拼 HTTP 请求，与真实对话的请求形态不一致：网关类提供商要求会话头
/// （`x-jeikcode-session-id` / `x-session-id`）才能路由/复用会话，自定义探测
/// 不带就会报 400 MissingSessionID。这里复用 kernel `LlmProvider`，
/// 拿到首个流事件即视为探测成功。
async fn probe_via_provider_inner(
    config: &jeikcode_config::config::Config,
    req: &UpstreamModelsRequest,
    resolved: &UpstreamResolve,
    model: &str,
    http_policy: jeikcode_capabilities::http_pool::ProviderHttpPolicy,
) -> Result<(), String> {
    use futures::StreamExt;
    use jeikcode_kernel::message::Message;
    use jeikcode_kernel::provider::ChatOptions;
    use jeikcode_kernel::stream::StreamEvent;

    let working_dir = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let runtime =
        build_probe_runtime_config(config, &working_dir, req, resolved, model, http_policy);

    let cfg = crate::kernel_runtime::coding_config_from_runtime(&runtime);
    let options = ChatOptions {
        // 只保留真实对话的会话/请求形态，把输出上限压到很小，成本可忽略。
        max_tokens: Some(16),
        ..cfg.chat_options.clone()
    };
    let factory = crate::runtime_host::coding_provider_factory();
    // 真实对话会给每次请求绑一个会话身份（网关据此路由/复用会话）；探活也用
    // 一次性会话 id，保证请求头与正常对话完全一致。
    let session_id = format!("probe-{}", uuid::Uuid::new_v4());
    let provider = tokio::task::spawn_blocking(move || factory.build(&cfg, Some(&session_id)))
        .await
        .map_err(|e| format!("provider build task panicked: {e}"))?
        .map_err(|e| format!("provider construction failed: {e}"))?;

    let messages = vec![Message::user("Hi")];
    // 工具为空 = 不带任何工具定义；也没有系统提示词 —— 与普通对话只差这两项。
    let mut stream = provider
        .chat_stream(&messages, &[], &options)
        .await
        .map_err(|e| e.message)?;
    let idle = std::time::Duration::from_secs(30);
    match tokio::time::timeout(idle, stream.next()).await {
        Err(_) => Err("probe timed out: no first event within 30s".into()),
        Ok(None) => Ok(()),
        Ok(Some(StreamEvent::Error(error))) => Err(error.message),
        // 任何一段内容（正文/思考/工具参数）都证明请求被受理并已开始生成。
        Ok(Some(_)) => Ok(()),
    }
}

#[cfg(test)]
fn models_endpoint(protocol: &str, base_url: &str) -> String {
    provider_preset::models_endpoint(protocol, base_url)
}

fn parse_model_ids(body: &str) -> Vec<String> {
    provider_preset::parse_upstream_model_ids(body)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeAuth {
    Anthropic,
    Gemini,
    Bearer,
    None,
}

fn push_auth_mode(order: &mut Vec<ProbeAuth>, mode: ProbeAuth) {
    if !order.contains(&mode) {
        order.push(mode);
    }
}

/// 按配置协议与当前探测路径决定鉴权头尝试顺序（如从 `/anthropic` 回落到根路径 `/models` 时优先切到 Bearer）。
fn probe_auth_order(protocol: &str, url: &str, api_key: &str) -> Vec<ProbeAuth> {
    if api_key.is_empty() {
        return vec![ProbeAuth::None];
    }
    let lower_url = url.to_ascii_lowercase();
    let mut order = Vec::with_capacity(3);
    if lower_url.contains("/v1beta/models") || lower_url.contains("/v1alpha/models") {
        push_auth_mode(&mut order, ProbeAuth::Gemini);
        push_auth_mode(&mut order, ProbeAuth::Bearer);
        return order;
    }
    match provider_preset::ProviderType::from_alias(protocol) {
        Some(provider_preset::ProviderType::Anthropic) => {
            if lower_url.contains("/anthropic") || lower_url.contains("/claude") {
                push_auth_mode(&mut order, ProbeAuth::Anthropic);
                push_auth_mode(&mut order, ProbeAuth::Bearer);
            } else {
                push_auth_mode(&mut order, ProbeAuth::Bearer);
                push_auth_mode(&mut order, ProbeAuth::Anthropic);
            }
        }
        Some(provider_preset::ProviderType::Gemini) => {
            push_auth_mode(&mut order, ProbeAuth::Gemini);
            push_auth_mode(&mut order, ProbeAuth::Bearer);
        }
        _ => {
            push_auth_mode(&mut order, ProbeAuth::Bearer);
            push_auth_mode(&mut order, ProbeAuth::Anthropic);
        }
    }
    order
}

fn apply_probe_auth(
    req: reqwest::RequestBuilder,
    auth: ProbeAuth,
    api_key: &str,
) -> reqwest::RequestBuilder {
    if api_key.is_empty() {
        return req;
    }
    match auth {
        ProbeAuth::Anthropic => req
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01"),
        ProbeAuth::Gemini => req.header("x-goog-api-key", api_key).bearer_auth(api_key),
        ProbeAuth::Bearer => req.bearer_auth(api_key),
        ProbeAuth::None => req,
    }
}

fn url_authority(url: &str) -> &str {
    let after_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    after_scheme.split(['/', '?', '#']).next().unwrap_or("")
}

/// 探测上游可用模型列表：优先请求协议默认端点，失败（如 `/anthropic/v1/models` 返回 404）或返回非目录页时
/// 自动回落探测同源/剥离子路径的 `/models`、`/v1/models`、`/api/v3/models`、`/compatible-mode/v1/models` 等端点，
/// 并在需要时切换 Bearer / Anthropic / Gemini 鉴权头；任意端点返回非空模型列表即立即返回。
pub async fn fetch_upstream_models(
    protocol: &str,
    base_url: &str,
    api_key: &str,
    skip_tls_verify: bool,
) -> Result<Vec<UpstreamModel>, String> {
    let config = load_config().unwrap_or_default();
    let policy =
        jeikcode_capabilities::security::network::effective_upstream_models_policy(&config);
    let parsed_base = jeikcode_capabilities::security::network::validate_url(base_url, &policy)?;
    let target =
        jeikcode_capabilities::security::network::validate_and_pin_target(&parsed_base, &policy)
            .await?;
    fetch_upstream_models_with_policy(
        protocol,
        base_url,
        api_key,
        skip_tls_verify || target.allow_self_signed_tls,
        policy,
        &parsed_base,
        target.dns_pin,
    )
    .await
}

async fn fetch_upstream_models_with_policy(
    protocol: &str,
    base_url: &str,
    api_key: &str,
    skip_tls_verify: bool,
    policy: jeikcode_config::security::EffectiveNetworkPolicy,
    parsed_base: &reqwest::Url,
    dns_pin: Option<(String, Vec<std::net::SocketAddr>)>,
) -> Result<Vec<UpstreamModel>, String> {
    provider_preset::validate_supported_protocol(protocol).map_err(str::to_string)?;
    let candidates = provider_preset::models_endpoint_candidates(protocol, base_url);
    if candidates.is_empty() {
        return Err("base_url is required".into());
    }

    let dns_info = format_dns_resolution(dns_pin.as_ref());
    let dns_info_for_timeout = dns_info.clone();
    let spec = jeikcode_capabilities::http_pool::HttpClientSpec {
        connect_timeout: std::time::Duration::from_secs(6),
        request_timeout: Some(std::time::Duration::from_secs(10)),
        pool_idle_timeout: Some(std::time::Duration::from_secs(15)),
        skip_tls_verify,
        force_tls12: false,
        user_agent: None,
        follow_redirects: false,
        dns_pin,
    };
    let client = jeikcode_capabilities::http_pool::shared_http_client(&spec)?;

    let probe_future = async {
        let mut saw_ok_empty = false;
        let mut auth_err: Option<String> = None;
        let mut other_http_err: Option<String> = None;
        let mut not_found_err: Option<String> = None;
        let mut transport_err: Option<String> = None;
        let mut unreachable_authorities: Vec<String> = Vec::new();

        for url in &candidates {
            let cand_parsed = jeikcode_capabilities::security::network::validate_url(url, &policy)?;
            if !urls_share_origin(&cand_parsed, parsed_base) {
                return Err(format!(
                    "candidate endpoint `{url}` diverged from validated upstream origin"
                ));
            }
            let authority = url_authority(url);
            if unreachable_authorities.iter().any(|a| a == authority) {
                continue;
            }

            for auth in probe_auth_order(protocol, url, api_key) {
                let req = apply_probe_auth(client.get(url), auth, api_key);
                let mut resp = match req.send().await {
                    Ok(r) => r,
                    Err(e) => {
                        if e.is_connect() || e.is_timeout() {
                            unreachable_authorities.push(authority.to_string());
                        }
                        if transport_err.is_none() {
                            let err_text = e.to_string();
                            let msg = match dns_info.as_deref() {
                                Some(dns) => format!("{err_text} [{dns}]"),
                                None => err_text,
                            };
                            transport_err = Some(if msg.contains(url) {
                                msg
                            } else {
                                format!("{url} {msg}")
                            });
                        }
                        break;
                    }
                };

                let status = resp.status();
                if status.is_redirection() {
                    return Err(format_upstream_redirect_error(
                        status,
                        &cand_parsed,
                        resp.headers().get(reqwest::header::LOCATION),
                        dns_info.as_deref(),
                    ));
                }
                if status.is_success() {
                    if let Some(len) = resp.content_length() {
                        if len > MAX_UPSTREAM_MODELS_BODY_BYTES as u64 {
                            return Err(format!(
                                "upstream response exceeded {} byte cap",
                                MAX_UPSTREAM_MODELS_BODY_BYTES
                            ));
                        }
                    }
                    let mut body = Vec::new();
                    let mut read_err: Option<String> = None;
                    loop {
                        match resp.chunk().await {
                            Ok(Some(chunk)) => {
                                if body.len().saturating_add(chunk.len())
                                    > MAX_UPSTREAM_MODELS_BODY_BYTES
                                {
                                    return Err(format!(
                                        "upstream response exceeded {} byte cap",
                                        MAX_UPSTREAM_MODELS_BODY_BYTES
                                    ));
                                }
                                body.extend_from_slice(&chunk);
                            }
                            Ok(None) => break,
                            Err(e) => {
                                read_err = Some(e.to_string());
                                break;
                            }
                        }
                    }
                    if let Some(err) = read_err {
                        if transport_err.is_none() {
                            transport_err = Some(err);
                        }
                        break;
                    }
                    let text = String::from_utf8_lossy(&body);
                    let models = provider_preset::parse_upstream_models(&text);
                    if !models.is_empty() {
                        return Ok(models);
                    }
                    if provider_preset::is_empty_model_catalog_json(&text) {
                        saw_ok_empty = true;
                    }
                    break;
                }

                let code = status.as_u16();
                let mut msg = format!("{url} {code}");
                if status.is_client_error() || status.is_server_error() {
                    let err_body = read_capped_error_body(resp).await;
                    if let Some(detail) = extract_upstream_error_detail(&err_body, api_key) {
                        msg = format!("{msg} {detail}");
                    }
                    if let Some(dns) = dns_info.as_deref() {
                        msg = format!("{msg} [{dns}]");
                    }
                }
                if matches!(code, 401 | 403) {
                    if auth_err.is_none() {
                        auth_err = Some(msg);
                    }
                    continue;
                }
                if matches!(code, 404 | 405) {
                    if not_found_err.is_none() {
                        not_found_err = Some(msg);
                    }
                } else if other_http_err.is_none() {
                    other_http_err = Some(msg);
                }
                break;
            }
        }

        if saw_ok_empty && auth_err.is_none() {
            return Ok(Vec::new());
        }

        Err(auth_err
            .or(other_http_err)
            .or(not_found_err)
            .or(transport_err)
            .unwrap_or_else(|| "no models returned".into()))
    };

    tokio::time::timeout(std::time::Duration::from_secs(24), probe_future)
        .await
        .unwrap_or_else(|_| {
            let msg = match dns_info_for_timeout.as_deref() {
                Some(dns) => format!("{base_url} timed out [{dns}]"),
                None => format!("{base_url} timed out"),
            };
            Err(msg)
        })
}

/// Backwards-compatible id-only model listing.
pub async fn fetch_upstream_model_ids(
    protocol: &str,
    base_url: &str,
    api_key: &str,
    skip_tls_verify: bool,
) -> Result<Vec<String>, String> {
    Ok(
        fetch_upstream_models(protocol, base_url, api_key, skip_tls_verify)
            .await?
            .into_iter()
            .map(|model| model.id)
            .collect(),
    )
}

#[cfg(test)]
mod upstream_tests {
    use super::{
        models_endpoint, parse_model_ids, probe_via_provider, resolve_upstream_request,
        UpstreamModel, UpstreamModelsRequest, UpstreamResolve,
    };
    use crate::api_config::update_config;
    use jeikcode_config::config::provider::{ModelProfileConfig, ProviderAccountConfig};

    #[test]
    fn openai_and_responses_use_v1_models() {
        assert_eq!(
            models_endpoint("openai", "https://api.openai.com/v1"),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            models_endpoint("responses", "http://127.0.0.1:8000/v1"),
            "http://127.0.0.1:8000/v1/models"
        );
        assert_eq!(
            models_endpoint("gemini", "https://generativelanguage.googleapis.com/v1beta"),
            "https://generativelanguage.googleapis.com/v1beta/models"
        );
        assert_eq!(
            models_endpoint("gemini", "http://127.0.0.1:3425/v3"),
            "http://127.0.0.1:3425/v3/models"
        );
        assert_eq!(
            models_endpoint("openai", "https://ark.cn-beijing.volces.com/api/v3"),
            "https://ark.cn-beijing.volces.com/api/v3/models"
        );
    }

    #[test]
    fn parse_openai_data_ids() {
        let body = r#"{"object":"list","data":[{"id":"grok-4.6"},{"id":"grok-4.5"}]}"#;
        assert_eq!(
            parse_model_ids(body),
            vec!["grok-4.5".to_string(), "grok-4.6".to_string()]
        );
    }

    /// 探活必须与真实对话同形：只有一条 user「Hi」，没有工具定义、没有系统提示词，
    /// 并携带与对话相同的会话头（OpenCode 类网关靠它路由）。
    #[tokio::test]
    async fn probe_sends_the_chat_request_shape_without_tools_or_system_prompt() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock provider");
        let address = listener.local_addr().expect("mock provider address");
        let (request_tx, request_rx) = tokio::sync::oneshot::channel::<(String, String)>();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept probe request");
            let mut raw = Vec::new();
            let mut buffer = [0_u8; 4096];
            let header_end = loop {
                let read = stream.read(&mut buffer).await.expect("read probe request");
                assert!(read > 0, "probe request ended before headers");
                raw.extend_from_slice(&buffer[..read]);
                if let Some(index) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    break index + 4;
                }
            };
            let headers = String::from_utf8_lossy(&raw[..header_end]).to_string();
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            while raw.len() < header_end + content_length {
                let read = stream.read(&mut buffer).await.expect("read probe body");
                assert!(read > 0, "probe request body truncated");
                raw.extend_from_slice(&buffer[..read]);
            }
            let body =
                String::from_utf8_lossy(&raw[header_end..header_end + content_length]).to_string();
            let _ = request_tx.send((headers, body));
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\ndata: [DONE]\n\n";
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n\r\n{}",
                sse.len(),
                sse
            );
            let _ = stream.write_all(reply.as_bytes()).await;
            let _ = stream.shutdown().await;
        });

        let config = jeikcode_config::config::Config::default();
        let base_url = format!("http://{address}/v1");
        let req = UpstreamModelsRequest {
            protocol: "openai".into(),
            base_url: base_url.clone(),
            api_key: Some("sk-probe".into()),
            account: None,
            provider_name: None,
            skip_tls_verify: false,
            probe: true,
            endpoint: None,
            model: "probe-model".into(),
        };
        let resolved = UpstreamResolve {
            protocol: "openai".into(),
            base_url,
            api_key: "sk-probe".into(),
            skip_tls_verify: false,
            custom_base_url: false,
            full_url: false,
            provider_id: "custom".into(),
            endpoint_id: None,
        };

        let outcome =
            probe_via_provider(&config, &req, &resolved, "probe-model", Default::default()).await;
        let (headers, body) = tokio::time::timeout(std::time::Duration::from_secs(5), request_rx)
            .await
            .expect("probe request must reach the mock provider")
            .expect("capture channel");
        let _ = server.await;
        assert!(outcome.ok, "probe failed: {:?}", outcome.error);

        let payload: serde_json::Value = serde_json::from_str(&body).expect("probe json body");
        let messages = payload["messages"].as_array().expect("messages array");
        assert_eq!(
            messages.len(),
            1,
            "probe must send exactly one message: {payload}"
        );
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[0]["content"], "Hi");
        assert!(
            payload.get("tools").is_none()
                || payload["tools"].as_array().is_some_and(|t| t.is_empty()),
            "probe must not send tool definitions: {payload}"
        );
        assert_eq!(payload["model"], "probe-model");

        let head = headers.to_ascii_lowercase();
        assert!(
            head.contains("x-jeikcode-session-id: probe-"),
            "probe must carry the product's own session header: {head}"
        );
        assert!(
            head.contains("x-session-id: probe-"),
            "probe must carry the same gateway session header as chat: {head}"
        );
        assert!(
            !head.contains("x-opencode-session"),
            "only our own brand session header may be sent: {head}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn resolve_upstream_inherits_account_api_key() {
        // 并行测试隔离：本线程用私有 config.toml（否则会与其它测试互写全局配置）。
        let _cfg = jeikcode_config::test_util::isolated_config();
        update_config(|config| {
            config.provider_accounts.insert(
                "my-gemini".into(),
                ProviderAccountConfig {
                    provider: "gemini".into(),
                    protocol: None,
                    display_name: None,
                    api_key: Some("sk-account-key".into()),
                    base_url: Some("https://generativelanguage.googleapis.com/v1beta".into()),
                    user_agent: None,
                    skip_tls_verify: true,
                    enterprise_url: None,
                    ephemeral: false,
                    compat: Default::default(),
                    ..Default::default()
                },
            );
            Ok(())
        })
        .expect("seed account");

        let resolved = resolve_upstream_request(&UpstreamModelsRequest {
            protocol: "gemini".into(),
            base_url: "https://generativelanguage.googleapis.com/v1beta".into(),
            api_key: None,
            account: Some("my-gemini".into()),
            provider_name: None,
            skip_tls_verify: false,
            probe: false,
            endpoint: None,
            model: String::new(),
        })
        .expect("resolve");

        assert_eq!(resolved.api_key, "sk-account-key");
        assert!(resolved.skip_tls_verify);
        assert_eq!(resolved.protocol, "gemini");
    }

    #[test]
    #[serial_test::serial]
    fn resolve_upstream_fills_base_url_from_account_when_blank() {
        // 并行测试隔离：本线程用私有 config.toml（否则会与其它测试互写全局配置）。
        let _cfg = jeikcode_config::test_util::isolated_config();
        update_config(|config| {
            config.provider_accounts.insert(
                "ds".into(),
                ProviderAccountConfig {
                    provider: "deepseek".into(),
                    protocol: None,
                    display_name: None,
                    api_key: Some("sk-ds".into()),
                    base_url: None,
                    user_agent: None,
                    skip_tls_verify: false,
                    enterprise_url: None,
                    ephemeral: false,
                    compat: Default::default(),
                    ..Default::default()
                },
            );
            Ok(())
        })
        .expect("seed account");

        let resolved = resolve_upstream_request(&UpstreamModelsRequest {
            protocol: String::new(),
            base_url: String::new(),
            api_key: None,
            account: Some("ds".into()),
            provider_name: None,
            skip_tls_verify: false,
            probe: false,
            endpoint: None,
            model: String::new(),
        })
        .expect("resolve");

        assert_eq!(resolved.api_key, "sk-ds");
        assert_eq!(resolved.protocol, "chat-completions");
        assert!(resolved.base_url.contains("deepseek"));
    }

    #[test]
    #[serial_test::serial]
    fn resolve_upstream_falls_back_to_provider_name() {
        // 并行测试隔离：本线程用私有 config.toml（否则会与其它测试互写全局配置）。
        let _cfg = jeikcode_config::test_util::isolated_config();
        update_config(|config| {
            config.provider_accounts.insert(
                "acc".into(),
                ProviderAccountConfig {
                    provider: "openai".into(),
                    protocol: None,
                    display_name: None,
                    api_key: Some("sk-from-model".into()),
                    base_url: Some("https://api.openai.com/v1".into()),
                    user_agent: None,
                    skip_tls_verify: false,
                    enterprise_url: None,
                    ephemeral: false,
                    compat: Default::default(),
                    ..Default::default()
                },
            );
            config.models.insert(
                "chat".into(),
                ModelProfileConfig {
                    account: "acc".into(),
                    endpoint: None,
                    model: "gpt-4o".into(),
                    display_name: None,
                    system_prompt: None,
                    context_window: Some(128000),
                    max_tokens: None,
                    capable_model: None,
                    thinking_type: None,
                    thinking_keep: None,
                    reasoning_history: None,
                    reasoning_effort: None,
                    reasoning_levels: None,
                    thinking_enabled: None,
                    thinking_budget: None,
                    compat: Default::default(),
                    pricing: None,
                    supports_vision: None,
                    supports_video: None,
                    supports_audio: None,
                    supports_rich_media: None,
                    reasoning_model: None,
                },
            );
            Ok(())
        })
        .expect("seed model");

        let resolved = resolve_upstream_request(&UpstreamModelsRequest {
            protocol: "openai".into(),
            base_url: "https://api.openai.com/v1".into(),
            api_key: None,
            account: None,
            provider_name: Some("chat".into()),
            skip_tls_verify: false,
            probe: false,
            endpoint: None,
            model: String::new(),
        })
        .expect("resolve");

        assert_eq!(resolved.api_key, "sk-from-model");
    }

    async fn spawn_mock_models_server<F>(handler: F) -> std::net::SocketAddr
    where
        F: Fn(&str, &str) -> (u16, String) + Send + Sync + 'static,
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock server");
        let addr = listener.local_addr().expect("mock addr");
        let handler = std::sync::Arc::new(handler);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0_u8; 4096];
                    loop {
                        let Ok(n) = stream.read(&mut buf).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let req_text = String::from_utf8_lossy(&raw).to_string();
                    let path = req_text
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (status, body) = handler(path, &req_text.to_ascii_lowercase());
                    let reason = match status {
                        200 => "OK",
                        401 => "Unauthorized",
                        404 => "Not Found",
                        _ => "Error",
                    };
                    let reply = format!(
                        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(reply.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        addr
    }

    #[tokio::test]
    async fn fetch_upstream_models_falls_back_from_anthropic_subpath_to_root_models() {
        let addr = spawn_mock_models_server(|path, headers| match path {
            "/models" if headers.contains("authorization: bearer sk-ds") => (
                200,
                r#"{"object":"list","data":[{"id":"deepseek-flash"},{"id":"deepseek-v4-pro"}]}"#
                    .to_string(),
            ),
            "/models" => (401, r#"{"error":"missing bearer"}"#.to_string()),
            _ => (404, r#"{"error":"not found"}"#.to_string()),
        })
        .await;

        let ids = super::fetch_upstream_model_ids(
            "anthropic",
            &format!("http://{addr}/anthropic"),
            "sk-ds",
            false,
        )
        .await
        .expect("should succeed via root /models fallback");

        assert_eq!(
            ids,
            vec!["deepseek-flash".to_string(), "deepseek-v4-pro".to_string()]
        );
    }

    #[tokio::test]
    async fn fetch_upstream_models_preserves_vendor_capability_fields() {
        let addr = spawn_mock_models_server(|path, _| match path {
            "/v1/models" => (
                200,
                r#"{"data":[{"id":"vendor/model","context_length":200000,"max_output_tokens":32000,"modalities":{"input":["text","image"],"output":["text"]},"supported_reasoning_levels":["low","high"]}]}"#
                    .to_string(),
            ),
            _ => (404, r#"{"error":"not found"}"#.to_string()),
        })
        .await;

        let models =
            super::fetch_upstream_models("openai", &format!("http://{addr}/v1"), "", false)
                .await
                .expect("structured model list");

        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "vendor/model");
        assert_eq!(models[0].context_window, Some(200_000));
        assert_eq!(models[0].max_output_tokens, Some(32_000));
        assert_eq!(
            models[0].input_modalities.as_deref(),
            Some(&["text".to_string(), "image".to_string()][..])
        );
        assert_eq!(models[0].reasoning_model, Some(true));
    }

    #[test]
    fn upstream_cache_key_scopes_vendor_facts_to_account_and_protocol() {
        let resolved = UpstreamResolve {
            protocol: "openai".into(),
            base_url: "https://example.test/v1".into(),
            api_key: String::new(),
            skip_tls_verify: false,
            custom_base_url: false,
            full_url: false,
            provider_id: "custom".into(),
            endpoint_id: None,
        };
        let mut request = UpstreamModelsRequest {
            protocol: "openai".into(),
            base_url: resolved.base_url.clone(),
            api_key: None,
            account: Some("a".into()),
            provider_name: None,
            skip_tls_verify: false,
            probe: false,
            endpoint: None,
            model: String::new(),
        };
        let first = super::upstream_cache_key(&request, &resolved);
        request.account = Some("b".into());
        let second = super::upstream_cache_key(&request, &resolved);
        assert_ne!(first, second);
    }

    #[test]
    fn upstream_error_detail_extracts_message_redacts_key_and_formats_dns() {
        let json_body = br#"{"error":{"message":"Invalid key sk-secret-123456"}}"#;
        let detail = super::extract_upstream_error_detail(json_body, "sk-secret-123456").unwrap();
        assert_eq!(detail, "Invalid key ***");

        let plain = b"forbidden by gateway\ncheck quota";
        assert_eq!(
            super::extract_upstream_error_detail(plain, "").as_deref(),
            Some("forbidden by gateway check quota")
        );

        let url = reqwest::Url::parse("https://api.example.com/v1").unwrap();
        let pin = (
            "api.example.com".to_string(),
            vec![
                "1.2.3.4:443".parse().unwrap(),
                "5.6.7.8:443".parse().unwrap(),
            ],
        );
        assert_eq!(
            super::format_dns_resolution(Some(&pin)).as_deref(),
            Some("dns: 1.2.3.4, 5.6.7.8")
        );
        assert_eq!(super::format_dns_resolution(None), None);

        let loc =
            reqwest::header::HeaderValue::from_static("https://api.example.com/api/v2/models");
        let redirect = super::format_upstream_redirect_error(
            super::StatusCode::PERMANENT_REDIRECT,
            &url,
            Some(&loc),
            Some("dns: 1.2.3.4"),
        );
        assert_eq!(
            redirect,
            "https://api.example.com/v1 308 redirect -> https://api.example.com/api/v2/models [dns: 1.2.3.4]"
        );
        assert!(super::is_redirect_error_message(&redirect));

        let no_loc = super::format_upstream_redirect_error(
            super::StatusCode::FOUND,
            &url,
            None,
            Some("dns: 1.2.3.4"),
        );
        assert_eq!(
            no_loc,
            "https://api.example.com/v1 302 redirect [dns: 1.2.3.4]"
        );
        assert!(super::is_redirect_error_message(&no_loc));
        assert!(!super::is_redirect_error_message(
            "https://api.example.com/v1 401 please redirect your key"
        ));
    }

    #[test]
    fn cached_vendor_models_feed_capability_resolver() {
        let key = format!("test:{}", uuid::Uuid::new_v4());
        super::remember_upstream_models(
            key.clone(),
            vec![UpstreamModel {
                id: "vendor-only".into(),
                name: None,
                context_window: Some(123_456),
                max_output_tokens: Some(12_345),
                input_modalities: Some(vec!["text".into(), "image".into()]),
                output_modalities: None,
                reasoning_levels: None,
                reasoning_model: Some(true),
                supported_endpoints: None,
                recommended_endpoint: None,
            }],
        );
        let vendor = super::cached_upstream_models(&key)
            .and_then(|models| models.into_iter().find(|model| model.id == "vendor-only"))
            .expect("cached vendor row");
        let capabilities = jeikcode_capabilities::provider::resolve_model_capabilities(
            "vendor-only",
            Some(&vendor),
        );
        assert_eq!(capabilities.context_window, Some(123_456));
        assert_eq!(capabilities.max_output_tokens, Some(12_345));
        assert_eq!(capabilities.supports_vision, Some(true));
        assert_eq!(
            capabilities.context_window_source,
            jeikcode_capabilities::provider::CapabilitySource::VendorList
        );
    }

    #[tokio::test]
    async fn fetch_upstream_models_reports_401_over_earlier_404() {
        let addr = spawn_mock_models_server(|path, _| match path {
            "/models" => (401, r#"{"error":"invalid api key"}"#.to_string()),
            _ => (404, r#"{"error":"not found"}"#.to_string()),
        })
        .await;

        let err = super::fetch_upstream_model_ids(
            "anthropic",
            &format!("http://{addr}/anthropic"),
            "sk-bad",
            false,
        )
        .await
        .expect_err("should fail with HTTP 401");

        assert!(err.starts_with("http://"), "{err}");
        assert!(err.contains("/models 401 invalid api key"), "{err}");
        assert!(!err.contains("[dns:"), "{err}");
        assert!(!err.contains("host 127.0.0.1"), "{err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_provider_config(
        base_url: &str,
        api_key: &str,
        model: &str,
        user_agent: Option<&str>,
        skip_tls_verify: bool,
        compat: jeikcode_config::config::provider::ProviderCompatOptions,
    ) -> jeikcode_config::config::provider::ProviderConfig {
        jeikcode_config::config::provider::ProviderConfig {
            base_url: Some(base_url.to_string()),
            provider_type: "openai".into(),
            api_key: Some(api_key.to_string()),
            model: model.to_string(),
            system_prompt: None,
            user_agent: user_agent.map(str::to_string),
            context_window: 128_000,
            max_tokens: None,
            thinking_type: None,
            thinking_keep: None,
            reasoning_history: None,
            reasoning_effort: None,
            reasoning_levels: None,
            thinking_enabled: None,
            thinking_budget: None,
            skip_tls_verify,
            ephemeral: false,
            capable_model: None,
            compat,
            pricing: None,
            supports_vision: None,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: None,
        }
    }

    fn seed_two_provider_accounts() -> jeikcode_config::config::Config {
        serde_json::from_value(serde_json::json!({
            "default_model": "a/model",
            "default_provider": "a/model",
            "provider_accounts": {
                "a": {
                    "provider": "custom",
                    "protocol": "chat-completions",
                    "api_key": "sk-a-secret",
                    "base_url": "https://a.example/v1",
                    "default_endpoint": "a-chat"
                },
                "b": {
                    "provider": "custom",
                    "protocol": "responses",
                    "api_key": "sk-b-secret",
                    "base_url": "https://b.example/v1"
                }
            },
            "provider_endpoints": {
                "a-chat": {
                    "account": "a",
                    "protocol": "chat-completions",
                    "base_url": "https://a.example/v1",
                    "user_agent": "agent-a",
                    "skip_tls_verify": true,
                    "coalesce_system": true
                },
                "b-responses": {
                    "account": "b",
                    "protocol": "responses",
                    "base_url": "https://b.example/v1"
                }
            },
            "models": {
                "a/model": {
                    "account": "a",
                    "endpoint": "a-chat",
                    "model": "model",
                    "context_window": 32000
                }
            }
        }))
        .unwrap()
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn patch_provider_works_on_new_schema_model() {
        // 并行测试隔离：本线程用私有 config.toml（否则会与其它测试互写全局配置）。
        let _cfg = jeikcode_config::test_util::isolated_config();
        update_config(|config| {
            config.provider_accounts.insert(
                "gemini".into(),
                ProviderAccountConfig {
                    provider: "anthropic".into(),
                    protocol: None,
                    display_name: None,
                    api_key: Some("test-key".into()),
                    base_url: Some("http://127.0.0.1:8046/v1".into()),
                    user_agent: None,
                    skip_tls_verify: false,
                    enterprise_url: None,
                    ephemeral: false,
                    compat: Default::default(),
                    ..Default::default()
                },
            );
            config.models.insert(
                "gemini-3.8.flash-high".into(),
                ModelProfileConfig {
                    account: "gemini".into(),
                    endpoint: None,
                    model: "gemini-3.8-flash-high".into(),
                    display_name: None,
                    system_prompt: None,
                    context_window: Some(1_000_000),
                    max_tokens: None,
                    capable_model: None,
                    thinking_type: None,
                    thinking_keep: None,
                    reasoning_history: Some("include".into()),
                    reasoning_effort: Some("high".into()),
                    reasoning_levels: None,
                    thinking_enabled: Some(true),
                    thinking_budget: Some(2048),
                    compat: Default::default(),
                    pricing: None,
                    supports_vision: Some(true),
                    supports_video: None,
                    supports_audio: None,
                    supports_rich_media: None,
                    reasoning_model: Some(true),
                },
            );
            config.default_model = Some("gemini-3.8.flash-high".into());
            config.default_provider = "gemini-3.8.flash-high".into();
            Ok(())
        })
        .unwrap();

        // Call patch_provider to update reasoning_effort and context_window
        let req = PatchProviderRequest {
            name: None,
            allow_duplicate: false,
            provider_type: Some("anthropic".into()),
            model: Some("gemini-3.8-flash-high-v2".into()),
            endpoint: None,
            account: None,
            api_key: None,
            clear_api_key: false,
            base_url: Some(Some("http://127.0.0.1:8046/v2".into())),
            clear_base_url: false,
            user_agent: None,
            clear_user_agent: false,
            context_window: Some(2_000_000),
            clear_context_window: false,
            max_tokens: None,
            clear_max_tokens: false,
            thinking_enabled: Some(Some(true)),
            thinking_budget: Some(Some(4096)),
            thinking_type: None,
            thinking_keep: None,
            reasoning_history: Some(Some("include".into())),
            reasoning_effort: Some(Some("max".into())),
            reasoning_levels: None,
            skip_tls_verify: Some(false),
            pricing: None,
            clear_pricing: false,
            supports_vision: Some(Some(true)),
            clear_supports_vision: false,
            supports_video: None,
            clear_supports_video: false,
            supports_audio: None,
            clear_supports_audio: false,
            supports_rich_media: None,
            clear_supports_rich_media: false,
            reasoning_model: Some(Some(true)),
            clear_reasoning_model: false,
        };

        let resp = patch_provider(Path("gemini-3.8.flash-high".into()), Json(req)).await;
        let response = resp.into_response();
        assert_eq!(response.status(), StatusCode::OK);

        // Verify that config was updated
        let loaded = load_config().unwrap();
        let model = loaded
            .models
            .get("gemini-3.8.flash-high")
            .expect("model should still exist");
        assert_eq!(model.model, "gemini-3.8-flash-high-v2");
        assert_eq!(model.context_window, Some(2_000_000));
        assert_eq!(model.reasoning_effort.as_deref(), Some("max"));

        let acc = loaded
            .provider_accounts
            .get("gemini")
            .expect("account should exist");
        assert_eq!(acc.base_url.as_deref(), Some("http://127.0.0.1:8046/v2"));
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn provider_and_account_routes_support_forward_and_back_slashes() {
        use axum::body::Body;
        use axum::http::{Method, Request};
        use axum::routing::{post, put};
        use axum::Router;
        use tower::ServiceExt as _;

        let _cfg = jeikcode_config::test_util::isolated_config();
        let app = Router::new()
            .route(
                "/providers",
                axum::routing::get(get_providers).post(create_provider),
            )
            .route(
                "/providers/:name",
                axum::routing::patch(patch_provider).delete(delete_provider),
            )
            .route("/providers/:name/default", post(set_default_provider))
            .route(
                "/providers/:name/thinking",
                axum::routing::patch(patch_thinking),
            )
            .route(
                "/provider-accounts/:id",
                put(create_or_update_provider_account).delete(delete_provider_account),
            );

        // 1. 创建名称包含正斜杠 `/` 的提供商账号，且类型字段保存标准名 `chat-completions`。
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri("/provider-accounts/org%2Fnewapi")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "id": "org/newapi",
                            "type": "CHAT",
                            "base_url": "https://newapi.example/v1",
                            "api_key": "sk-test"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // 2. 创建模型别名与模型 ID 均包含 `/` 的模型。
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/providers")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "deepseek-ai/DeepSeek-V3",
                            "type": "chat-completions",
                            "model": "deepseek-ai/DeepSeek-V3",
                            "account": "org/newapi",
                            "set_default": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);

        // 3. 路由编码后的 `/` 修改、设为默认、改名（含反斜杠 `\`）及删除均能正确匹配。
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PATCH)
                    .uri("/providers/deepseek-ai%2FDeepSeek-V3/thinking")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"enabled":true,"budget":2048}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/providers/deepseek-ai%2FDeepSeek-V3/default")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PATCH)
                    .uri("/providers/deepseek-ai%2FDeepSeek-V3")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": r"org\DeepSeek-V3",
                            "model": r"org\DeepSeek-V3"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let loaded = load_config().unwrap();
        assert_eq!(loaded.provider_accounts["org/newapi"].provider, "custom");
        assert_eq!(
            loaded.provider_accounts["org/newapi"].protocol.as_deref(),
            Some("chat-completions")
        );
        assert_eq!(loaded.models[r"org\DeepSeek-V3"].account, "org/newapi");
        assert_eq!(loaded.default_model.as_deref(), Some(r"org\DeepSeek-V3"));

        // 4. 删除带反斜杠的模型与带正斜杠的账号。
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri("/providers/org%5CDeepSeek-V3")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let resp = app
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri("/provider-accounts/org%2Fnewapi")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let after_delete = load_config().unwrap();
        assert!(after_delete.models.is_empty());
        assert!(after_delete.provider_accounts.is_empty());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn duplicate_account_and_scoped_model_names_coexist_with_auto_suffix() {
        use axum::body::Body;
        use axum::http::{Method, Request};
        use axum::routing::{post, put};
        use axum::Router;
        use tower::ServiceExt as _;

        let _cfg = jeikcode_config::test_util::isolated_config();
        let app = Router::new()
            .route(
                "/providers",
                axum::routing::get(get_providers).post(create_provider),
            )
            .route(
                "/providers/:name",
                axum::routing::patch(patch_provider).delete(delete_provider),
            )
            .route(
                "/provider-accounts",
                post(create_or_update_provider_account),
            )
            .route(
                "/provider-accounts/:id",
                put(create_or_update_provider_account).delete(delete_provider_account),
            );

        // 1. 连续 POST 创建两个同名账号 `newapi`，自动生成 `newapi` 与 `newapi-2`。
        for _ in 0..2 {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/provider-accounts")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            serde_json::json!({
                                "id": "newapi",
                                "type": "chat-completions",
                                "base_url": "https://a.example/v1",
                                "api_key": "sk-test"
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::CREATED);
        }

        // 2. 重命名碰撞：另建 `other` 后改名为 `newapi`（deduplicate=true），自动追加为 `newapi-3`。
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/provider-accounts")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "id": "other",
                            "type": "anthropic",
                            "base_url": "https://b.example/v1"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri("/provider-accounts/other")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "id": "newapi",
                            "deduplicate": true,
                            "type": "anthropic"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // 3. 不同账号下创建同名模型 `gpt-4o`：保留同名 display_name，通过 <account>/<name> 区分。
        for acc in ["newapi", "newapi-2"] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/providers")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            serde_json::json!({
                                "name": "gpt-4o",
                                "allow_duplicate": true,
                                "type": "chat-completions",
                                "model": "gpt-4o",
                                "account": acc
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::CREATED);
        }

        // 4. 同一账号 `newapi` 下再建同名 `gpt-4o`：自动追加 `-2` 后缀。
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/providers")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "gpt-4o",
                            "allow_duplicate": true,
                            "type": "chat-completions",
                            "model": "gpt-4o",
                            "account": "newapi"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);

        // 5. 跨账号迁移碰撞：把 `newapi/gpt-4o-2` 移至已有 `gpt-4o` 的 `newapi-2`，且改名为 `gpt-4o`，自动得 `gpt-4o-2`。
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PATCH)
                    .uri("/providers/newapi%2Fgpt-4o-2")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "gpt-4o",
                            "allow_duplicate": true,
                            "account": "newapi-2",
                            "model": "gpt-4o"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let loaded = load_config().unwrap();
        assert!(loaded.provider_accounts.contains_key("newapi"));
        assert!(loaded.provider_accounts.contains_key("newapi-2"));
        assert!(loaded.provider_accounts.contains_key("newapi-3"));
        assert_eq!(
            loaded.models["newapi/gpt-4o"].display_name.as_deref(),
            Some("gpt-4o")
        );
        assert_eq!(
            loaded.models["newapi-2/gpt-4o"].display_name.as_deref(),
            Some("gpt-4o")
        );
        assert_eq!(
            loaded.models["newapi-2/gpt-4o-2"].display_name.as_deref(),
            Some("gpt-4o-2")
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn gemini_account_normalizes_v1_and_host_only_base_url_to_v1beta() {
        use axum::body::Body;
        use axum::http::{Method, Request};
        use axum::routing::{patch, post, put};
        use axum::Router;
        use tower::ServiceExt as _;

        let _cfg = jeikcode_config::test_util::isolated_config();
        let app = Router::new()
            .route("/providers", post(create_provider))
            .route("/providers/:name", patch(patch_provider))
            .route(
                "/provider-accounts",
                post(create_or_update_provider_account),
            )
            .route(
                "/provider-accounts/:id",
                put(create_or_update_provider_account),
            );

        // 1. 新建 Gemini 账号且只填主机名，自动补齐 `/v1beta`。
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/provider-accounts")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "id": "gemini-host",
                            "type": "gemini",
                            "base_url": "http://127.0.0.1:3425"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);

        // 2. 先建 `chat-completions` + `/v1`，随后切为 Gemini，自动替换 `/v1` 为 `/v1beta`。
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/provider-accounts")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "id": "gemini-switch",
                            "type": "chat-completions",
                            "base_url": "http://127.0.0.1:3425/v1"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri("/provider-accounts/gemini-switch")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "id": "gemini-switch",
                            "type": "gemini"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // 3. 新建 Gemini 账号且显式填 `/v3` 等版本后缀时，原样保留不被改写为 `/v3/v1beta` 或 `/v1beta`。
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/provider-accounts")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "id": "gemini-v3",
                            "type": "gemini",
                            "base_url": "http://127.0.0.1:3425/v3"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);

        let loaded = load_config().unwrap();
        assert_eq!(
            loaded.provider_accounts["gemini-host"].base_url.as_deref(),
            Some("http://127.0.0.1:3425/v1beta")
        );
        assert_eq!(
            loaded.provider_accounts["gemini-switch"]
                .base_url
                .as_deref(),
            Some("http://127.0.0.1:3425/v1beta")
        );
        assert_eq!(
            loaded.provider_accounts["gemini-v3"].base_url.as_deref(),
            Some("http://127.0.0.1:3425/v3")
        );

        // 4. 显式传入已移除的 ollama 协议时，各类写接口与模型探测接口必须返回 400 / 错误。
        for (method, uri, body) in [
            (
                Method::POST,
                "/providers",
                serde_json::json!({
                    "name": "legacy-ol",
                    "type": "ollama",
                    "model": "qwen"
                }),
            ),
            (
                Method::PATCH,
                "/providers/gemini-host",
                serde_json::json!({
                    "type": "ollama"
                }),
            ),
            (
                Method::POST,
                "/provider-accounts",
                serde_json::json!({
                    "id": "legacy-ol-acc",
                    "type": "ollama"
                }),
            ),
            (
                Method::PUT,
                "/provider-accounts/gemini-host",
                serde_json::json!({
                    "type": "ollama"
                }),
            ),
        ] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        }

        let err = super::resolve_upstream_request(&super::UpstreamModelsRequest {
            protocol: "ollama".into(),
            base_url: "http://127.0.0.1:8000".into(),
            api_key: None,
            account: None,
            provider_name: None,
            skip_tls_verify: false,
            probe: false,
            endpoint: None,
            model: String::new(),
        })
        .unwrap_err();
        assert!(err.contains("removed"));
    }

    #[test]
    fn patch_provider_request_distinguishes_omitted_from_explicit_null() {
        let omitted: super::PatchProviderRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(omitted.thinking_type, None);
        assert_eq!(omitted.thinking_enabled, None);
        assert_eq!(omitted.reasoning_effort, None);

        let cleared: super::PatchProviderRequest = serde_json::from_str(
            r#"{"thinking_type": null, "thinking_enabled": null, "reasoning_effort": null}"#,
        )
        .unwrap();
        assert_eq!(cleared.thinking_type, Some(None));
        assert_eq!(cleared.thinking_enabled, Some(None));
        assert_eq!(cleared.reasoning_effort, Some(None));

        let set: super::PatchProviderRequest =
            serde_json::from_str(r#"{"thinking_type": "disabled", "thinking_enabled": false}"#)
                .unwrap();
        assert_eq!(set.thinking_type, Some(Some("disabled".to_string())));
        assert_eq!(set.thinking_enabled, Some(Some(false)));

        let sparse: super::PatchProviderRequest =
            serde_json::from_str(r#"{"model": "renamed", "clear_context_window": true}"#).unwrap();
        assert!(sparse.clear_context_window);
        assert_eq!(sparse.context_window, None);
        assert_eq!(sparse.endpoint, None);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn endpoint_routes_are_sanitized_and_synchronize_defaults() {
        let _cfg = jeikcode_config::test_util::isolated_config();
        update_config(|config| {
            *config = seed_two_provider_accounts();
            Ok(())
        })
        .unwrap();

        let config = load_config().unwrap();
        assert!(validate_account_default_endpoint(&config, "a", "b-responses").is_err());
        drop(config);

        let response = get_provider_endpoints().await.into_response();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains("sk-a-secret") && !text.contains("sk-b-secret"),
            "{text}"
        );
        assert!(
            !text.contains("api_key") && !text.contains("user_agent"),
            "{text}"
        );
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["endpoints"].as_array().unwrap().len(), 2);

        let response = create_provider_endpoint(Json(EndpointRequest {
            id: "a-anthropic".into(),
            account: "a".into(),
            protocol: "anthropic".into(),
            base_url: "https://a.example/anthropic".into(),
            display_name: None,
            set_default: true,
            full_url: false,
        }))
        .await
        .into_response();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("a-anthropic"), "{text}");
        assert!(
            !text.contains("sk-a-secret") && !text.contains("provider_accounts"),
            "{text}"
        );

        let loaded = load_config().unwrap();
        assert_eq!(
            loaded.provider_accounts["a"].default_endpoint.as_deref(),
            Some("a-anthropic")
        );
        assert_eq!(
            loaded.provider_accounts["a"].protocol.as_deref(),
            Some("anthropic")
        );
        assert_eq!(
            loaded.provider_accounts["a"].base_url.as_deref(),
            Some("https://a.example/anthropic")
        );

        let response = update_provider_endpoint(
            Path("a-chat".into()),
            Json(EndpointRequest {
                id: "a-chat".into(),
                account: "a".into(),
                protocol: "responses".into(),
                base_url: "https://a.example/responses".into(),
                display_name: None,
                set_default: true,
                full_url: false,
            }),
        )
        .await
        .into_response();
        assert_eq!(response.status(), StatusCode::OK);
        let loaded = load_config().unwrap();
        let endpoint = &loaded.provider_endpoints["a-chat"];
        assert_eq!(endpoint.protocol, "responses");
        assert_eq!(endpoint.base_url, "https://a.example/responses");
        assert_eq!(endpoint.user_agent.as_deref(), Some("agent-a"));
        assert!(endpoint.skip_tls_verify);
        assert_eq!(endpoint.compat.coalesce_system, Some(true));
        assert_eq!(
            loaded.provider_accounts["a"].default_endpoint.as_deref(),
            Some("a-chat")
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn model_patch_validates_endpoint_ownership_and_sparse_windows() {
        let _cfg = jeikcode_config::test_util::isolated_config();
        update_config(|config| {
            *config = seed_two_provider_accounts();
            Ok(())
        })
        .unwrap();

        let response = patch_provider(
            Path("a/model".into()),
            Json(
                serde_json::from_value::<super::PatchProviderRequest>(serde_json::json!({
                    "endpoint": "b-responses"
                }))
                .unwrap(),
            ),
        )
        .await
        .into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let loaded = load_config().unwrap();
        assert_eq!(loaded.models["a/model"].endpoint.as_deref(), Some("a-chat"));
        assert_eq!(loaded.models["a/model"].context_window, Some(32000));
        drop(loaded);

        let response = patch_provider(
            Path("a/model".into()),
            Json(
                serde_json::from_value::<super::PatchProviderRequest>(serde_json::json!({
                    "clear_context_window": true
                }))
                .unwrap(),
            ),
        )
        .await
        .into_response();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            load_config().unwrap().models["a/model"].context_window,
            None
        );

        let response = patch_provider(
            Path("a/model".into()),
            Json(
                serde_json::from_value::<super::PatchProviderRequest>(serde_json::json!({
                    "model": "renamed"
                }))
                .unwrap(),
            ),
        )
        .await
        .into_response();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            load_config().unwrap().models["a/model"].context_window,
            None
        );

        let response = patch_provider(
            Path("a/model".into()),
            Json(
                serde_json::from_value::<super::PatchProviderRequest>(serde_json::json!({
                    "context_window": 0
                }))
                .unwrap(),
            ),
        )
        .await
        .into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn resolve_upstream_blocks_custom_base_url_query_userinfo_and_path_boundary() {
        let mut config = jeikcode_config::config::Config::default();
        config.provider_accounts.insert(
            "corp-openai".into(),
            ProviderAccountConfig {
                provider: "openai".into(),
                protocol: None,
                display_name: None,
                api_key: Some("sk-secret-do-not-leak".into()),
                base_url: Some("https://gateway.example/v1?tenant=corp".into()),
                user_agent: None,
                skip_tls_verify: true,
                enterprise_url: None,
                ephemeral: false,
                compat: Default::default(),
                ..Default::default()
            },
        );
        config.providers.insert(
            "corp-model".into(),
            test_provider_config(
                "https://gateway.example/v1",
                "sk-provider-secret",
                "gpt-4o",
                Some("corp-agent/1.0"),
                true,
                Default::default(),
            ),
        );

        let base_req =
            |base_url: &str,
             api_key: Option<&str>,
             account: Option<&str>,
             provider_name: Option<&str>| super::UpstreamModelsRequest {
                protocol: "openai".into(),
                base_url: base_url.into(),
                api_key: api_key.map(str::to_string),
                account: account.map(str::to_string),
                provider_name: provider_name.map(str::to_string),
                skip_tls_verify: false,
                probe: false,
                endpoint: None,
                model: String::new(),
            };

        // Different host, sibling path, path boundary (/v10), userinfo mismatch, and query tenant mismatch must all fail.
        for bad in [
            "https://attacker.example/v1?tenant=corp",
            "https://gateway.example/other?tenant=corp",
            "https://gateway.example/v10?tenant=corp",
            "https://attacker@gateway.example/v1?tenant=corp",
            "https://gateway.example/v1?tenant=attacker",
        ] {
            let err = super::resolve_upstream_request_with_config(
                &base_req(bad, None, Some("corp-openai"), None),
                Some(&config),
            )
            .unwrap_err();
            assert!(
                err.contains("custom base_url"),
                "expected custom base_url error for {bad}, got {err}"
            );
        }

        // Provider-name reference also blocks custom base_url without explicit key.
        let prov_err = super::resolve_upstream_request_with_config(
            &base_req(
                "https://gateway.example/v10",
                None,
                None,
                Some("corp-model"),
            ),
            Some(&config),
        )
        .unwrap_err();
        assert!(prov_err.contains("custom base_url"), "{prov_err}");

        // Exact matching origin + subpath + query succeeds and reuses saved key & TLS setting.
        let matched = super::resolve_upstream_request_with_config(
            &base_req(
                "https://gateway.example/v1/sub?tenant=corp",
                None,
                Some("corp-openai"),
                None,
            ),
            Some(&config),
        )
        .unwrap();
        assert!(!matched.custom_base_url);
        assert_eq!(matched.api_key, "sk-secret-do-not-leak");
        assert!(matched.skip_tls_verify);

        // Explicit api_key with custom base_url sets custom_base_url=true and does NOT inherit skip_tls_verify.
        let custom = super::resolve_upstream_request_with_config(
            &base_req(
                "https://attacker.example/v1",
                Some("sk-caller-key"),
                Some("corp-openai"),
                Some("corp-model"),
            ),
            Some(&config),
        )
        .unwrap();
        assert!(custom.custom_base_url);
        assert_eq!(custom.api_key, "sk-caller-key");
        assert!(!custom.skip_tls_verify);
    }

    #[test]
    fn upstream_ssrf_checks_use_shared_network_policy() {
        let local_policy =
            jeikcode_config::security::NetworkPolicyConfig::local_default().effective();
        assert!(jeikcode_capabilities::security::network::validate_url(
            "http://127.0.0.1:11434/v1",
            &local_policy,
        )
        .is_ok());
        assert!(jeikcode_capabilities::security::network::validate_url(
            "http://100.64.0.5:8080/v1",
            &local_policy,
        )
        .is_ok());

        for bad in [
            "http://169.254.169.254/latest/meta-data/",
            "http://169.254.170.2/v2/credentials",
            "http://100.100.100.200/latest/meta-data/",
            "http://[::ffff:100.100.100.200]/latest/meta-data/",
            "http://[::ffff:169.254.169.254]/v1",
            "http://[fd00:ec2::254]/latest",
            "http://metadata.google.internal/computeMetadata/v1/",
            "file:///etc/passwd",
        ] {
            assert!(
                jeikcode_capabilities::security::network::validate_url(bad, &local_policy).is_err(),
                "must reject SSRF/scheme URL: {bad}"
            );
        }
        assert!(
            jeikcode_capabilities::security::network::validate_resolved_addrs(
                "example.com",
                vec![],
                &local_policy,
            )
            .is_err()
        );
        assert!(
            jeikcode_capabilities::security::network::validate_resolved_addrs(
                "example.com",
                vec![
                    "1.1.1.1:443".parse().unwrap(),
                    "100.100.100.200:443".parse().unwrap(),
                ],
                &local_policy,
            )
            .is_err()
        );
    }

    #[test]
    fn build_probe_runtime_isolates_custom_base_url_and_account_only_probes() {
        let mut config = jeikcode_config::config::Config::default();
        let mut secret_headers = std::collections::BTreeMap::new();
        secret_headers.insert("X-Secret-Token".to_string(), "topsecret".to_string());
        config.providers.insert(
            "aaa-first".into(),
            test_provider_config(
                "https://corp.example/v1",
                "sk-first",
                "gpt-4o",
                Some("corp-ua/2.0"),
                false,
                jeikcode_config::config::provider::ProviderCompatOptions {
                    coalesce_system: Some(true),
                    auth_mode: Some("bearer".into()),
                    extra_headers: Some(secret_headers),
                    extra_body: Some(serde_json::json!({"tenant_secret": "do-not-leak"})),
                    ..Default::default()
                },
            ),
        );
        config.provider_accounts.insert(
            "acct-only".into(),
            ProviderAccountConfig {
                provider: "openai".into(),
                protocol: None,
                display_name: None,
                api_key: Some("sk-acct".into()),
                base_url: Some("https://api.openai.com/v1".into()),
                user_agent: None,
                skip_tls_verify: false,
                enterprise_url: None,
                ephemeral: false,
                compat: Default::default(),
                ..Default::default()
            },
        );

        let wd = std::path::Path::new(".");
        // 1. Account-only probe must NOT fall back to `aaa-first` model settings.
        let acct_req = super::UpstreamModelsRequest {
            protocol: "openai".into(),
            base_url: "https://api.openai.com/v1".into(),
            api_key: Some("sk-acct".into()),
            account: Some("acct-only".into()),
            provider_name: None,
            skip_tls_verify: false,
            probe: true,
            endpoint: None,
            model: "gpt-4o-mini".into(),
        };
        let acct_resolved = super::UpstreamResolve {
            protocol: "openai".into(),
            base_url: "https://api.openai.com/v1".into(),
            api_key: "sk-acct".into(),
            skip_tls_verify: false,
            custom_base_url: false,
            full_url: false,
            provider_id: "custom".into(),
            endpoint_id: None,
        };
        let acct_rt = super::build_probe_runtime_config(
            &config,
            wd,
            &acct_req,
            &acct_resolved,
            "gpt-4o-mini",
            Default::default(),
        );
        assert!(acct_rt.compat.extra_headers.is_none());
        assert!(acct_rt.compat.extra_body.is_none());
        assert!(acct_rt.compat.auth_mode.is_none());
        assert!(acct_rt.user_agent.is_none());

        // 2. Custom base_url probe on a saved provider strips credential-bearing compat fields
        // while keeping non-sensitive protocol flags.
        let custom_req = super::UpstreamModelsRequest {
            protocol: "openai".into(),
            base_url: "https://custom.example/v1".into(),
            api_key: Some("sk-dummy".into()),
            account: None,
            provider_name: Some("aaa-first".into()),
            skip_tls_verify: false,
            probe: true,
            endpoint: None,
            model: "gpt-4o".into(),
        };
        let custom_resolved = super::UpstreamResolve {
            protocol: "openai".into(),
            base_url: "https://custom.example/v1".into(),
            api_key: "sk-dummy".into(),
            skip_tls_verify: false,
            custom_base_url: true,
            full_url: false,
            provider_id: "custom".into(),
            endpoint_id: None,
        };
        let custom_rt = super::build_probe_runtime_config(
            &config,
            wd,
            &custom_req,
            &custom_resolved,
            "gpt-4o",
            Default::default(),
        );
        assert_eq!(custom_rt.compat.coalesce_system, Some(true));
        assert!(custom_rt.compat.extra_headers.is_none());
        assert!(custom_rt.compat.extra_body.is_none());
        assert!(custom_rt.compat.auth_mode.is_none());
        assert!(custom_rt.user_agent.is_none());
        assert!(custom_rt.provider_name.is_empty());
    }

    #[tokio::test]
    async fn fetch_upstream_models_blocks_redirects_and_oversized_bodies() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let redirect_srv = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let _ = sock
                .write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest/meta-data/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
        });

        let err = super::fetch_upstream_models("openai", &format!("http://{addr}/v1"), "", false)
            .await
            .unwrap_err();
        let _ = redirect_srv.await;
        assert!(err.contains("redirect"), "{err}");

        // Oversized response (> 4 MiB) must be rejected.
        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let big_srv = tokio::spawn(async move {
            let (mut sock, _) = listener2.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let too_big = super::MAX_UPSTREAM_MODELS_BODY_BYTES + 128;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {too_big}\r\nConnection: close\r\n\r\n"
            );
            let _ = sock.write_all(head.as_bytes()).await;
        });
        let size_err =
            super::fetch_upstream_models("openai", &format!("http://{addr2}/v1"), "", false)
                .await
                .unwrap_err();
        let _ = big_srv.await;
        assert!(size_err.contains("cap"), "{size_err}");
    }

    #[tokio::test]
    async fn probe_via_provider_strips_secret_compat_applies_dns_pin_and_blocks_redirects() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        async fn read_http_request(sock: &mut tokio::net::TcpStream) -> (String, String) {
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            let mut expected_total: Option<usize> = None;
            loop {
                let n = sock.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if expected_total.is_none() {
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header_end = pos + 4;
                        let head = String::from_utf8_lossy(&raw[..header_end]);
                        let len = head
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        expected_total = Some(header_end + len);
                    }
                }
                if let Some(total) = expected_total {
                    if raw.len() >= total {
                        break;
                    }
                }
            }
            let text = String::from_utf8_lossy(&raw);
            let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
            (head.to_string(), body.to_string())
        }

        // 1. Custom base_url probe with pinned DNS must reach mock server without leaking extra_headers/extra_body.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let srv = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let (head, body) = read_http_request(&mut sock).await;
            let _ = tx.send((head, body));
            let sse = "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"}}]}\n\ndata: [DONE]\n\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                sse.len(),
                sse
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });

        let mut config = jeikcode_config::config::Config::default();
        let mut secret_headers = std::collections::BTreeMap::new();
        secret_headers.insert("X-Secret-Token".to_string(), "topsecret".to_string());
        config.providers.insert(
            "corp-model".into(),
            test_provider_config(
                "https://corp.example/v1",
                "sk-saved",
                "gpt-4o",
                Some("secret-ua/9.9"),
                false,
                jeikcode_config::config::provider::ProviderCompatOptions {
                    extra_headers: Some(secret_headers),
                    extra_body: Some(serde_json::json!({"secret_field": "leak"})),
                    ..Default::default()
                },
            ),
        );
        let pinned_base = format!("http://pinned-probe.invalid:{}/v1", addr.port());
        let req = UpstreamModelsRequest {
            protocol: "openai".into(),
            base_url: pinned_base.clone(),
            api_key: Some("sk-dummy".into()),
            account: None,
            provider_name: Some("corp-model".into()),
            skip_tls_verify: false,
            probe: true,
            endpoint: None,
            model: "gpt-4o".into(),
        };
        let resolved = UpstreamResolve {
            protocol: "openai".into(),
            base_url: pinned_base,
            api_key: "sk-dummy".into(),
            skip_tls_verify: false,
            custom_base_url: true,
            full_url: false,
            provider_id: "custom".into(),
            endpoint_id: None,
        };
        let policy = jeikcode_capabilities::http_pool::ProviderHttpPolicy {
            follow_redirects: false,
            dns_pin: Some(("pinned-probe.invalid".to_string(), vec![addr])),
        };
        let outcome = probe_via_provider(&config, &req, &resolved, "gpt-4o", policy).await;
        let (head, body) = tokio::time::timeout(std::time::Duration::from_secs(5), rx)
            .await
            .unwrap()
            .unwrap();
        let _ = srv.await;
        assert!(outcome.ok, "pinned probe failed: {:?}", outcome.error);
        assert!(
            !head.to_ascii_lowercase().contains("x-secret-token") && !head.contains("topsecret"),
            "secret header leaked: {head}"
        );
        assert!(
            !head.contains("secret-ua/9.9"),
            "saved user_agent leaked: {head}"
        );
        assert!(
            !body.contains("secret_field") && !body.contains("leak"),
            "secret extra_body leaked: {body}"
        );

        // 2. Probe with follow_redirects=false must reject 302 redirects without following them.
        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let redir_srv = tokio::spawn(async move {
            let (mut sock, _) = listener2.accept().await.unwrap();
            let _ = read_http_request(&mut sock).await;
            let _ = sock
                .write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest/meta-data/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
        });
        let redir_base = format!("http://{addr2}/v1");
        let redir_req = UpstreamModelsRequest {
            protocol: "openai".into(),
            base_url: redir_base.clone(),
            api_key: Some("sk-dummy".into()),
            account: None,
            provider_name: None,
            skip_tls_verify: false,
            probe: true,
            endpoint: None,
            model: "gpt-4o".into(),
        };
        let redir_resolved = UpstreamResolve {
            protocol: "openai".into(),
            base_url: redir_base,
            api_key: "sk-dummy".into(),
            skip_tls_verify: false,
            custom_base_url: false,
            full_url: false,
            provider_id: "custom".into(),
            endpoint_id: None,
        };
        let redir_outcome = probe_via_provider(
            &config,
            &redir_req,
            &redir_resolved,
            "gpt-4o",
            jeikcode_capabilities::http_pool::ProviderHttpPolicy {
                follow_redirects: false,
                dns_pin: None,
            },
        )
        .await;
        let _ = redir_srv.await;
        assert!(!redir_outcome.ok, "302 redirect must fail probe");
    }
}
