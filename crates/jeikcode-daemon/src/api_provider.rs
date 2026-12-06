use axum::{extract::Path, http::StatusCode, response::IntoResponse, Json};
use jeikcode_config::config::provider::{
    default_context_window_for, ModelProfileConfig, ProviderAccountConfig, ProviderConfig,
    ProviderPricing,
};
use jeikcode_config::config::provider_preset;
use serde::Deserialize;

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
    pub thinking_enabled: Option<bool>,
    pub thinking_budget: Option<u32>,
    pub pricing: Option<ProviderPricing>,
    /// Whether the model accepts image inputs. Omitted → protocol default (opt-in false).
    pub supports_vision: Option<bool>,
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
    pub max_tokens: Option<Option<usize>>,
    #[serde(default)]
    pub clear_max_tokens: bool,
    pub thinking_enabled: Option<Option<bool>>,
    pub thinking_budget: Option<Option<u32>>,
    pub thinking_type: Option<Option<String>>,
    pub thinking_keep: Option<Option<String>>,
    pub reasoning_history: Option<Option<String>>,
    pub reasoning_effort: Option<Option<String>>,
    pub skip_tls_verify: Option<bool>,
    pub pricing: Option<Option<ProviderPricing>>,
    #[serde(default)]
    pub clear_pricing: bool,
    pub supports_vision: Option<Option<bool>>,
    #[serde(default)]
    pub clear_supports_vision: bool,
    pub reasoning_model: Option<Option<bool>>,
    #[serde(default)]
    pub clear_reasoning_model: bool,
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

/// GET /providers - List all providers with sanitized info.
pub(crate) async fn get_providers() -> impl IntoResponse {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    let (default_selection, providers, accounts) = catalog_providers_and_accounts(&config);

    Json(serde_json::json!({
        "default_provider": default_selection,
        "providers": providers,
        "accounts": accounts,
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
            if !config.provider_accounts.contains_key(&account_name) {
                account_created = true;
                let normalized_url =
                    normalize_base_url_for_protocol(&persisted_protocol, req.base_url.clone());
                config.provider_accounts.insert(
                    account_name.clone(),
                    ProviderAccountConfig {
                        provider: persisted_protocol.clone(),
                        display_name: None,
                        api_key: req.api_key.clone(),
                        base_url: normalized_url,
                        user_agent: req.user_agent.clone(),
                        skip_tls_verify: req.skip_tls_verify,
                        enterprise_url: None,
                        ephemeral: false,
                        compat: Default::default(),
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
                    acc.base_url =
                        normalize_base_url_for_protocol(&acc.provider, req.base_url.clone());
                }
                if req.user_agent.is_some() {
                    acc.user_agent = req.user_agent.clone();
                }
            }

            let profile = ModelProfileConfig {
                account: account_name.clone(),
                model: req.model.clone(),
                display_name: resolved_display,
                system_prompt: None,
                context_window,
                max_tokens: req.max_tokens,
                capable_model: None,
                thinking_type: req.thinking_type.clone(),
                thinking_keep: req.thinking_keep.clone(),
                reasoning_history: req.reasoning_history.clone(),
                reasoning_effort: req.reasoning_effort.clone(),
                reasoning_levels: None,
                thinking_enabled: req.thinking_enabled,
                thinking_budget: req.thinking_budget,
                compat: Default::default(),
                pricing: req.pricing.clone(),
                supports_vision: req.supports_vision,
                reasoning_model: req.reasoning_model,
            };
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
        reasoning_levels: None,
        thinking_enabled: req.thinking_enabled,
        thinking_budget: req.thinking_budget,
        skip_tls_verify: req.skip_tls_verify,
        ephemeral: false,
        capable_model: None,
        compat: Default::default(),
        pricing: req.pricing,
        supports_vision: req.supports_vision,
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
            if let Some(value) = req.context_window {
                existing_model.context_window = value;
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
            if req.clear_reasoning_model {
                existing_model.reasoning_model = None;
            } else if let Some(value) = req.reasoning_model {
                existing_model.reasoning_model = value;
            }
            if let Some(new_account) = validated_account {
                existing_model.account = new_account;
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
                        provider: protocol,
                        display_name: None,
                        api_key: req.api_key.flatten(),
                        base_url,
                        user_agent: req.user_agent.flatten(),
                        skip_tls_verify: req.skip_tls_verify.unwrap_or(false),
                        enterprise_url: None,
                        ephemeral: false,
                        compat: Default::default(),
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
            if final_name != name {
                let acc = config.provider_accounts.remove(&name).unwrap();
                config.provider_accounts.insert(final_name.clone(), acc);
                for m in config.models.values_mut() {
                    if m.account == name {
                        m.account = final_name.clone();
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
                format!("Provider '{}' already exists", final_name),
            )
            .into_response();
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
        let (last_used_at, created_at) =
            crate::provider_activity::effective_account_times(&activity, &final_name, &[]);
        let info = ProviderInfo {
            name: final_name.clone(),
            provider_type: acc.provider.clone(),
            model: String::new(),
            base_url: acc.base_url.clone(),
            has_api_key: acc.api_key.as_ref().is_some_and(|k| !k.is_empty()),
            requires_login: false,
            is_default: false,
            context_window: 128_000,
            max_tokens: None,
            thinking_enabled: None,
            thinking_budget: None,
            thinking_type: None,
            thinking_keep: None,
            reasoning_history: None,
            reasoning_effort: None,
            skip_tls_verify: acc.skip_tls_verify,
            ephemeral: acc.ephemeral,
            pricing: None,
            supports_vision: None,
            reasoning_model: None,
            account: Some(final_name.clone()),
            display_name: None,
            last_used_at,
            created_at,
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
            format!("Provider '{}' vanished after update", name),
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
        acc.provider = provider_preset::canonical_protocol_for_persistence(&value);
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
        acc.base_url = normalize_base_url_for_protocol(&acc.provider, acc.base_url.take());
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
    let protocol_or_url_touched = req.provider_type.is_some() || req.base_url.is_some();
    if let Some(provider_type) = req.provider_type.clone() {
        if !provider_type.trim().is_empty() {
            let next = provider_preset::canonical_protocol_for_persistence(&provider_type);
            // 从带有默认端点的内置预设（如 `openai`）切换为无默认端点的通用协议（如 `chat-completions`）时，
            // 若本次未显式清空或指定 base_url 且账号原先未覆盖 base_url，则保留原预设默认端点，防止旧配置失效。
            if !req.clear_base_url && req.base_url.is_none() && acc.base_url.is_none() {
                let old_preset = provider_preset::preset_or_compatible(&acc.provider);
                let new_preset = provider_preset::preset_or_compatible(&next);
                if old_preset.provider_type == new_preset.provider_type
                    && new_preset.default_base_url.is_none()
                {
                    if let Some(old_default) = old_preset.default_base_url {
                        acc.base_url = Some(old_default.to_string());
                    }
                }
            }
            acc.provider = next;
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
        acc.base_url = normalize_base_url_for_protocol(&acc.provider, acc.base_url.take());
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
    if let Some(error) = req
        .provider_type
        .as_deref()
        .and_then(|value| provider_preset::validate_supported_protocol(value).err())
    {
        return json_error(StatusCode::BAD_REQUEST, error).into_response();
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
    let mut resolved_id = requested_new_id.clone();
    let config = match update_config(|config| {
        if is_create {
            resolved_id = config.unique_account_id(&requested_new_id, None);
            let mut acc = ProviderAccountConfig {
                provider: req
                    .provider_type
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(provider_preset::canonical_protocol_for_persistence)
                    .unwrap_or_else(|| "chat-completions".into()),
                display_name: None,
                api_key: None,
                base_url: None,
                user_agent: None,
                skip_tls_verify: false,
                enterprise_url: None,
                ephemeral: false,
                compat: Default::default(),
            };
            apply_account_fields(&mut acc, &req);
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
                    display_name: None,
                    api_key: legacy.api_key,
                    base_url: legacy.base_url,
                    user_agent: legacy.user_agent,
                    skip_tls_verify: legacy.skip_tls_verify,
                    enterprise_url: None,
                    ephemeral: false,
                    compat: legacy.compat,
                }
            } else {
                missing = true;
                anyhow::bail!("account `{path_id}` not found");
            };
            apply_account_fields(&mut acc, &req);
            config.provider_accounts.insert(resolved_id.clone(), acc);
            for model in config.models.values_mut() {
                if model.account == path_id {
                    model.account = resolved_id.clone();
                }
            }
            return Ok(());
        }

        let acc = config
            .provider_accounts
            .entry(path_id.clone())
            .or_insert_with(|| ProviderAccountConfig {
                provider: req
                    .provider_type
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(provider_preset::canonical_protocol_for_persistence)
                    .unwrap_or_else(|| "chat-completions".into()),
                display_name: None,
                api_key: None,
                base_url: None,
                user_agent: None,
                skip_tls_verify: false,
                enterprise_url: None,
                ephemeral: false,
                compat: Default::default(),
            });
        apply_account_fields(acc, &req);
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
    let (last_used_at, created_at) =
        crate::provider_activity::effective_account_times(&activity, &resolved_id, &model_ids);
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
            provider_type: acc.provider.clone(),
            base_url: acc.base_url.clone(),
            has_api_key: acc.api_key.as_ref().is_some_and(|k| !k.is_empty()),
            skip_tls_verify: acc.skip_tls_verify,
            last_used_at,
            created_at,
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
    /// 探活目标模型 id（`probe=true` 时必填）。
    #[serde(default)]
    pub model: String,
}

/// Resolved transport facts for an upstream `/models` probe.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UpstreamResolve {
    protocol: String,
    base_url: String,
    api_key: String,
    skip_tls_verify: bool,
}

/// Check whether `candidate` URL shares the same `(scheme, host, effective_port)` and
/// equals or extends the path prefix of `saved` (so a caller cannot redirect a stored
/// credential to a different host or a sibling tenant path on a shared proxy).
fn urls_match_origin_and_prefix(candidate: &str, saved: &str) -> bool {
    let Ok(cand_url) = reqwest::Url::parse(candidate.trim()) else {
        return false;
    };
    let Ok(saved_url) = reqwest::Url::parse(saved.trim()) else {
        return false;
    };
    if cand_url.scheme() != saved_url.scheme() {
        return false;
    }
    let Some(cand_host) = cand_url.host_str() else {
        return false;
    };
    let Some(saved_host) = saved_url.host_str() else {
        return false;
    };
    if !cand_host.eq_ignore_ascii_case(saved_host) {
        return false;
    }
    if cand_url.port_or_known_default() != saved_url.port_or_known_default() {
        return false;
    }
    let cand_path = cand_url.path().trim_end_matches('/');
    let saved_path = saved_url.path().trim_end_matches('/');
    if saved_path.is_empty() {
        return true;
    }
    cand_path == saved_path || cand_path.starts_with(&format!("{saved_path}/"))
}

/// Validate an upstream URL for `POST /providers/upstream-models` (`probe=false` and
/// `probe=true`): allows http/https and local/private Ollama/vLLM hosts while blocking
/// dangerous URI schemes, cloud metadata hostnames, and link-local / metadata IP ranges
/// (including IPv4-mapped IPv6 addresses).
fn validate_upstream_url(raw: &str) -> Result<reqwest::Url, String> {
    let parsed = reqwest::Url::parse(raw.trim()).map_err(|e| format!("Invalid base_url: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "Unsupported base_url scheme `{}`; only http and https are allowed",
            parsed.scheme()
        ));
    }
    let Some(host) = parsed.host_str() else {
        return Err("base_url must include a host".into());
    };
    let clean_host = host.trim_start_matches('[').trim_end_matches(']');
    let lower_host = clean_host.to_ascii_lowercase();
    if matches!(
        lower_host.as_str(),
        "metadata.google.internal" | "metadata.goog" | "instance-data"
    ) {
        return Err(format!("Blocked metadata host `{clean_host}`"));
    }
    if let Ok(ip) = clean_host.parse::<std::net::IpAddr>() {
        check_upstream_ip_allowed(ip)?;
    }
    Ok(parsed)
}

fn check_upstream_ip_allowed(ip: std::net::IpAddr) -> Result<(), String> {
    match ip {
        std::net::IpAddr::V4(v4) => {
            if v4.is_link_local() || v4.is_multicast() {
                return Err(format!("Blocked upstream IP `{v4}`"));
            }
            Ok(())
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped().or_else(|| v6.to_ipv4()) {
                return check_upstream_ip_allowed(std::net::IpAddr::V4(mapped));
            }
            let segs = v6.segments();
            let is_link_local = (segs[0] & 0xffc0) == 0xfe80;
            let is_ec2_metadata = segs == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254];
            if is_link_local || is_ec2_metadata || v6.is_multicast() {
                return Err(format!("Blocked upstream IP `{v6}`"));
            }
            Ok(())
        }
    }
}

async fn validate_upstream_dns_and_pin(
    url: &reqwest::Url,
) -> Result<Vec<std::net::SocketAddr>, String> {
    let Some(host) = url.host_str() else {
        return Err("base_url must include a host".into());
    };
    let clean_host = host.trim_start_matches('[').trim_end_matches(']');
    if clean_host.parse::<std::net::IpAddr>().is_ok() {
        return Ok(Vec::new());
    }
    let port = url.port_or_known_default().unwrap_or(80);
    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((clean_host, port))
        .await
        .map_err(|e| format!("DNS resolution failed for `{clean_host}`: {e}"))?
        .collect();
    for addr in &addrs {
        check_upstream_ip_allowed(addr.ip())?;
    }
    Ok(addrs)
}

const MAX_UPSTREAM_MODELS_BODY_BYTES: usize = 4 * 1024 * 1024;

/// Fill blank form fields from `account` (then `provider_name`), matching TUI
/// `upstream_spec_for_account`. Never attaches a stored/env API key when the
/// caller overrides `base_url` with a non-matching origin/prefix.
fn resolve_upstream_request(req: &UpstreamModelsRequest) -> Result<UpstreamResolve, String> {
    let mut protocol = req.protocol.trim().to_string();
    if !protocol.is_empty() {
        provider_preset::validate_supported_protocol(&protocol).map_err(str::to_string)?;
    }
    let caller_base_url = req.base_url.trim().to_string();
    let mut base_url = caller_base_url.clone();
    let caller_supplied_key = req
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some();
    let mut api_key = req
        .api_key
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let mut skip_tls_verify = req.skip_tls_verify;

    let config = load_config().ok();

    if let Some(account_id) = req
        .account
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(config) = config.as_ref() {
            if let Some(acc) = config.logical_accounts().get(account_id) {
                if protocol.is_empty() {
                    provider_preset::validate_supported_protocol(&acc.provider)
                        .map_err(str::to_string)?;
                }
                let preset = provider_preset::preset_or_compatible(&acc.provider);
                let saved_base_url = acc
                    .base_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| preset.default_base_url.map(str::to_string));
                if base_url.is_empty() {
                    if let Some(saved) = &saved_base_url {
                        base_url = saved.clone();
                    }
                }
                // Account owns the wire protocol. Form may still send the preset
                // id (e.g. `deepseek`); always probe with the resolved wire type.
                protocol = preset.provider_type.wire().to_string();
                let mut account_key = acc
                    .api_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("")
                    .to_string();
                if account_key.is_empty() {
                    if let Some(env) = preset.api_key_env {
                        account_key = std::env::var(env).unwrap_or_default();
                    }
                }
                if !caller_supplied_key && !account_key.is_empty() {
                    if !caller_base_url.is_empty()
                        && !saved_base_url.as_deref().is_some_and(|saved| {
                            urls_match_origin_and_prefix(&caller_base_url, saved)
                        })
                    {
                        return Err(
                            "Cannot supply a custom base_url without an explicit api_key when referencing a saved account"
                                .into(),
                        );
                    }
                    api_key = account_key;
                }
                skip_tls_verify = skip_tls_verify || acc.skip_tls_verify;
            }
        }
    }

    if api_key.is_empty() {
        if let Some(name) = req
            .provider_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(config) = config.as_ref() {
                if let Some(p) = config.provider_config_for_selection(name) {
                    let saved_base_url = p
                        .base_url
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    if let Some(key) = p.resolved_api_key().filter(|k| !k.trim().is_empty()) {
                        if !caller_supplied_key {
                            if !caller_base_url.is_empty()
                                && !saved_base_url.as_deref().is_some_and(|saved| {
                                    urls_match_origin_and_prefix(&caller_base_url, saved)
                                })
                            {
                                return Err(
                                    "Cannot supply a custom base_url without an explicit api_key when referencing a saved provider"
                                        .into(),
                                );
                            }
                            api_key = key;
                        }
                    }
                    if base_url.is_empty() {
                        if let Some(url) = saved_base_url {
                            base_url = url;
                        }
                    }
                    if protocol.is_empty() {
                        protocol = p.provider_type.clone();
                    }
                    skip_tls_verify = skip_tls_verify || p.skip_tls_verify;
                }
            }
        }
    }

    if base_url.trim().is_empty() {
        return Err("base_url is required".into());
    }
    let _ = validate_upstream_url(&base_url)?;
    if protocol.trim().is_empty() {
        protocol = "openai".into();
    }
    provider_preset::validate_supported_protocol(&protocol).map_err(str::to_string)?;
    Ok(UpstreamResolve {
        protocol,
        base_url,
        api_key,
        skip_tls_verify,
    })
}

pub(crate) async fn list_upstream_models(
    Json(req): Json<UpstreamModelsRequest>,
) -> impl IntoResponse {
    let resolved = match resolve_upstream_request(&req) {
        Ok(v) => v,
        Err(error) => return json_error(StatusCode::BAD_REQUEST, error).into_response(),
    };
    let parsed_url = match validate_upstream_url(&resolved.base_url) {
        Ok(u) => u,
        Err(error) => return json_error(StatusCode::BAD_REQUEST, error).into_response(),
    };
    if let Err(error) = validate_upstream_dns_and_pin(&parsed_url).await {
        return json_error(StatusCode::BAD_REQUEST, error).into_response();
    }
    // 探活分支：走与真实对话相同的 provider 链路，只发一条「Hi」（无工具/无系统提示词），
    // 无论成败都返回 200，由前端渲染 OK(绿)/Failed(红)。
    if req.probe {
        let model = req.model.trim();
        if model.is_empty() {
            return json_error(StatusCode::BAD_REQUEST, "model is required for probe")
                .into_response();
        }
        // 读配置只为继承已保存提供商的可选设置；配置损坏时退回默认值，
        // 表单里的传输事实（base_url/key/协议/model）仍然可用。
        let config = load_config().unwrap_or_default();
        return match probe_via_provider(&config, &req, &resolved, model).await {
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
    match fetch_upstream_model_ids(
        &resolved.protocol,
        &resolved.base_url,
        &resolved.api_key,
        resolved.skip_tls_verify,
    )
    .await
    {
        Ok(models) => Json(serde_json::json!({ "models": models })).into_response(),
        Err(error) => json_error(StatusCode::BAD_GATEWAY, error).into_response(),
    }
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
) -> ProbeOutcome {
    let started = std::time::Instant::now();
    let outcome = probe_via_provider_inner(config, req, resolved, model).await;
    ProbeOutcome {
        ok: outcome.is_ok(),
        latency_ms: started.elapsed().as_millis() as u64,
        error: outcome.err(),
    }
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
) -> Result<(), String> {
    use futures::StreamExt;
    use jeikcode_kernel::message::Message;
    use jeikcode_kernel::provider::ChatOptions;
    use jeikcode_kernel::stream::StreamEvent;

    let working_dir = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    // 已有提供商（编辑中/账号）时继承它完整的运行时设置；表单里的传输事实优先。
    let selection = req
        .provider_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            req.account
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("");
    let mut runtime = jeikcode_coding::CodingRuntimeConfig::from_config(
        config,
        &working_dir,
        Some(selection),
        None,
        false,
        false,
    );
    runtime.api_key = resolved.api_key.clone();
    runtime.base_url = resolved.base_url.clone();
    runtime.model = model.to_string();
    runtime.provider_type = resolved.protocol.clone();
    runtime.skip_tls_verify = resolved.skip_tls_verify;
    // 探活是一次性的极短请求：不挂 MCP、不跑 agent 循环，只要首字。
    runtime.mcp = false;
    runtime.max_tokens = Some(16);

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
pub async fn fetch_upstream_model_ids(
    protocol: &str,
    base_url: &str,
    api_key: &str,
    skip_tls_verify: bool,
) -> Result<Vec<String>, String> {
    provider_preset::validate_supported_protocol(protocol).map_err(str::to_string)?;
    let candidates = provider_preset::models_endpoint_candidates(protocol, base_url);
    if candidates.is_empty() {
        return Err("base_url is required".into());
    }
    let base_parsed = validate_upstream_url(base_url)?;
    let base_pinned_addrs = validate_upstream_dns_and_pin(&base_parsed).await?;

    let mut builder = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .connect_timeout(std::time::Duration::from_secs(4))
        .redirect(reqwest::redirect::Policy::none());
    if !base_pinned_addrs.is_empty() {
        if let Some(host) = base_parsed.host_str() {
            let clean_host = host.trim_start_matches('[').trim_end_matches(']');
            builder = builder.resolve_to_addrs(clean_host, &base_pinned_addrs);
        }
    }
    if skip_tls_verify {
        builder = builder.danger_accept_invalid_certs(true);
    }
    let client = builder.build().map_err(|e| e.to_string())?;

    let probe_future = async {
        let mut saw_ok_empty = false;
        let mut auth_err: Option<String> = None;
        let mut other_http_err: Option<String> = None;
        let mut not_found_err: Option<String> = None;
        let mut transport_err: Option<String> = None;
        let mut unreachable_authorities: Vec<String> = Vec::new();

        for url in &candidates {
            validate_upstream_url(url)?;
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
                            transport_err = Some(e.to_string());
                        }
                        break;
                    }
                };

                let status = resp.status();
                if status.is_success() {
                    if let Some(len) = resp.content_length() {
                        if len > MAX_UPSTREAM_MODELS_BODY_BYTES as u64 {
                            return Err(format!(
                                "Upstream response exceeded {} byte cap",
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
                                        "Upstream response exceeded {} byte cap",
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
                    let ids = parse_model_ids(&text);
                    if !ids.is_empty() {
                        return Ok(ids);
                    }
                    if provider_preset::is_empty_model_catalog_json(&text) {
                        saw_ok_empty = true;
                    }
                    break;
                }

                let code = status.as_u16();
                let msg = format!("HTTP {code}");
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

    tokio::time::timeout(std::time::Duration::from_secs(16), probe_future)
        .await
        .unwrap_or_else(|_| Err("upstream models probe timed out".into()))
}

#[cfg(test)]
mod upstream_tests {
    use super::{
        models_endpoint, parse_model_ids, probe_via_provider, resolve_upstream_request,
        UpstreamModelsRequest, UpstreamResolve,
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
            model: "probe-model".into(),
        };
        let resolved = UpstreamResolve {
            protocol: "openai".into(),
            base_url,
            api_key: "sk-probe".into(),
            skip_tls_verify: false,
        };

        let outcome = probe_via_provider(&config, &req, &resolved, "probe-model").await;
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
                    display_name: None,
                    api_key: Some("sk-account-key".into()),
                    base_url: Some("https://generativelanguage.googleapis.com/v1beta".into()),
                    user_agent: None,
                    skip_tls_verify: true,
                    enterprise_url: None,
                    ephemeral: false,
                    compat: Default::default(),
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
                    display_name: None,
                    api_key: Some("sk-ds".into()),
                    base_url: None,
                    user_agent: None,
                    skip_tls_verify: false,
                    enterprise_url: None,
                    ephemeral: false,
                    compat: Default::default(),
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
            model: String::new(),
        })
        .expect("resolve");

        assert_eq!(resolved.api_key, "sk-ds");
        assert_eq!(resolved.protocol, "openai");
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
                    display_name: None,
                    api_key: Some("sk-from-model".into()),
                    base_url: Some("https://api.openai.com/v1".into()),
                    user_agent: None,
                    skip_tls_verify: false,
                    enterprise_url: None,
                    ephemeral: false,
                    compat: Default::default(),
                },
            );
            config.models.insert(
                "chat".into(),
                ModelProfileConfig {
                    account: "acc".into(),
                    model: "gpt-4o".into(),
                    display_name: None,
                    system_prompt: None,
                    context_window: 128000,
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

        assert_eq!(err, "HTTP 401");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_config::config::Config;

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
                    display_name: None,
                    api_key: Some("test-key".into()),
                    base_url: Some("http://127.0.0.1:8046/v1".into()),
                    user_agent: None,
                    skip_tls_verify: false,
                    enterprise_url: None,
                    ephemeral: false,
                    compat: Default::default(),
                },
            );
            config.models.insert(
                "gemini-3.8.flash-high".into(),
                ModelProfileConfig {
                    account: "gemini".into(),
                    model: "gemini-3.8-flash-high".into(),
                    display_name: None,
                    system_prompt: None,
                    context_window: 1_000_000,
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
            account: None,
            api_key: None,
            clear_api_key: false,
            base_url: Some(Some("http://127.0.0.1:8046/v2".into())),
            clear_base_url: false,
            user_agent: None,
            clear_user_agent: false,
            context_window: Some(2_000_000),
            max_tokens: None,
            clear_max_tokens: false,
            thinking_enabled: Some(Some(true)),
            thinking_budget: Some(Some(4096)),
            thinking_type: None,
            thinking_keep: None,
            reasoning_history: Some(Some("include".into())),
            reasoning_effort: Some(Some("max".into())),
            skip_tls_verify: Some(false),
            pricing: None,
            clear_pricing: false,
            supports_vision: Some(Some(true)),
            clear_supports_vision: false,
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
        assert_eq!(model.context_window, 2_000_000);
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
        assert_eq!(
            loaded.provider_accounts["org/newapi"].provider,
            "chat-completions"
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
            model: String::new(),
        })
        .unwrap_err();
        assert!(err.contains("removed"));
    }

    #[test]
    #[serial_test::serial]
    fn resolve_upstream_blocks_custom_base_url_key_exfiltration_and_metadata_ssrf() {
        let _cfg = jeikcode_config::test_util::isolated_config();
        update_config(|config| {
            config.provider_accounts.insert(
                "corp-openai".into(),
                ProviderAccountConfig {
                    provider: "openai".into(),
                    display_name: None,
                    api_key: Some("sk-secret-do-not-leak".into()),
                    base_url: Some("https://api.openai.com/v1".into()),
                    user_agent: None,
                    skip_tls_verify: false,
                    enterprise_url: None,
                    ephemeral: false,
                    compat: Default::default(),
                },
            );
            Ok(())
        })
        .expect("seed account");

        // Attacker supplies saved account + attacker base_url while omitting api_key.
        let exfil_err = super::resolve_upstream_request(&super::UpstreamModelsRequest {
            protocol: "openai".into(),
            base_url: "https://attacker.example/v1".into(),
            api_key: None,
            account: Some("corp-openai".into()),
            provider_name: None,
            skip_tls_verify: false,
            probe: false,
            model: String::new(),
        })
        .unwrap_err();
        assert!(exfil_err.contains("custom base_url"), "{exfil_err}");

        // Sibling tenant path on same proxy origin must also be rejected without explicit key.
        assert!(
            super::resolve_upstream_request(&super::UpstreamModelsRequest {
                protocol: "openai".into(),
                base_url: "https://api.openai.com/attacker-hook".into(),
                api_key: None,
                account: Some("corp-openai".into()),
                provider_name: None,
                skip_tls_verify: false,
                probe: false,
                model: String::new(),
            })
            .is_err()
        );

        // Same origin + explicit api_key override succeeds, and local OpenAI-compatible endpoints succeed.
        assert!(
            super::resolve_upstream_request(&super::UpstreamModelsRequest {
                protocol: "openai".into(),
                base_url: "https://attacker.example/v1".into(),
                api_key: Some("sk-caller-key".into()),
                account: Some("corp-openai".into()),
                provider_name: None,
                skip_tls_verify: false,
                probe: false,
                model: String::new(),
            })
            .is_ok()
        );
        assert!(
            super::resolve_upstream_request(&super::UpstreamModelsRequest {
                protocol: "openai".into(),
                base_url: "http://127.0.0.1:11434/v1".into(),
                api_key: None,
                account: None,
                provider_name: None,
                skip_tls_verify: false,
                probe: false,
                model: String::new(),
            })
            .is_ok()
        );

        // Cloud metadata & IPv4-mapped IPv6 metadata & non-http(s) schemes are blocked.
        for bad in [
            "http://169.254.169.254/latest/meta-data/",
            "http://[::ffff:169.254.169.254]/v1",
            "http://[fd00:ec2::254]/latest",
            "http://metadata.google.internal/computeMetadata/v1/",
            "file:///etc/passwd",
        ] {
            assert!(
                super::validate_upstream_url(bad).is_err(),
                "must reject SSRF/scheme URL: {bad}"
            );
        }
    }
}
