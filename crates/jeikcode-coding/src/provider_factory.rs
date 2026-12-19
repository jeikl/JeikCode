use std::sync::Arc;

use jeikcode_capabilities::provider::{
    AnthropicConfig, AnthropicProvider, ApplyTimeouts, GeminiConfig, GeminiProvider,
    OpenAiCompatConfig, OpenAiCompatProvider, ReasoningPolicy, RequestSigner, ResponsesConfig,
    ResponsesProvider,
};
use jeikcode_kernel::provider::LlmProvider;

use crate::CodingAgentConfig;
use crate::{SubagentProvider, TierProvider};

#[derive(Debug)]
pub enum ProviderBuildError {
    Adapter(String),
    Authentication(String),
    SourceBuildGatewayUnsupported { base_url: String },
}

impl std::fmt::Display for ProviderBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Adapter(message) | Self::Authentication(message) => f.write_str(message),
            Self::SourceBuildGatewayUnsupported { base_url } => write!(
                f,
                "gateway authentication is unavailable in this build: {base_url}"
            ),
        }
    }
}

impl std::error::Error for ProviderBuildError {}

/// Host seam for endpoint-specific request authentication. Returning `None` means the endpoint
/// uses the configured static API key. The implementation owns gateway identification as well as
/// signer construction, keeping auth and stored-credential access out of the coding layer.
pub trait ProviderAuthenticator: Send + Sync {
    fn request_signer(
        &self,
        base_url: &str,
    ) -> Result<Option<Arc<dyn RequestSigner>>, ProviderBuildError>;
}

pub fn jeikcode_provider_factory(
    default_user_agent: impl Into<String>,
) -> Arc<dyn CodingProviderFactory> {
    Arc::new(DefaultCodingProviderFactory::new(default_user_agent))
}

pub trait CodingProviderFactory: Send + Sync {
    fn build(
        &self,
        config: &CodingAgentConfig,
        session_id: Option<&str>,
    ) -> Result<Arc<dyn LlmProvider>, ProviderBuildError>;
}

#[derive(Clone)]
pub struct DefaultCodingProviderFactory {
    default_user_agent: String,
    authenticator: Option<Arc<dyn ProviderAuthenticator>>,
}

impl DefaultCodingProviderFactory {
    pub fn new(default_user_agent: impl Into<String>) -> Self {
        Self {
            default_user_agent: default_user_agent.into(),
            authenticator: None,
        }
    }

    pub fn with_authenticator(mut self, authenticator: Arc<dyn ProviderAuthenticator>) -> Self {
        self.authenticator = Some(authenticator);
        self
    }
}

impl CodingProviderFactory for DefaultCodingProviderFactory {
    fn build(
        &self,
        cfg: &CodingAgentConfig,
        session_id: Option<&str>,
    ) -> Result<Arc<dyn LlmProvider>, ProviderBuildError> {
        let ua = cfg
            .user_agent
            .clone()
            .unwrap_or_else(|| self.default_user_agent.clone());
        let provider_identity =
            (!cfg.provider_name.trim().is_empty()).then(|| cfg.provider_name.trim().to_string());
        use jeikcode_config::config::provider_preset::{validate_supported_protocol, ProviderType};
        if let Err(msg) = validate_supported_protocol(&cfg.provider_type) {
            return Err(ProviderBuildError::Adapter(msg.to_string()));
        }
        let register_compat = |protocol: &str| {
            jeikcode_capabilities::provider::register_reasoning_compat_config_override(
                protocol,
                provider_identity.as_deref(),
                &cfg.base_url,
                &cfg.model,
                cfg.compat.reasoning_off_wire.clone(),
                cfg.compat.reasoning_replay_policy.clone(),
                cfg.compat.reasoning_tool_signature_bypass.clone(),
                cfg.reasoning_history.clone(),
                cfg.compat.reasoning_require_assistant_field,
            );
        };
        let provider: Arc<dyn LlmProvider> = match ProviderType::from_alias(&cfg.provider_type) {
            Some(ProviderType::Responses) => {
                register_compat("responses");
                let mut rc = ResponsesConfig::new(&cfg.api_key, &cfg.base_url, &cfg.model);
                rc.context_window = cfg.context_window;
                rc.apply_timeouts(&cfg.timeouts);
                rc.max_tokens = Some(cfg.chat_options.max_tokens.unwrap_or(65536));
                rc.supports_vision = cfg.supports_vision;
                rc.reasoning_model = cfg.reasoning_model;
                rc.reasoning_policy =
                    ReasoningPolicy::from_config(cfg.reasoning_history.as_deref())
                        .map_err(ProviderBuildError::Adapter)?;
                rc.thinking_budget = cfg.thinking_budget;
                rc.thinking_type = cfg.thinking_type.clone();
                rc.thinking_enabled = cfg.thinking_enabled;
                if cfg.chat_options.reasoning_effort.as_ref().is_some_and(|e| {
                    matches!(e, jeikcode_kernel::provider::ReasoningEffort::Off)
                        || e.as_str().eq_ignore_ascii_case("off")
                        || e.as_str().eq_ignore_ascii_case("none")
                }) {
                    rc.thinking_enabled = Some(false);
                    rc.thinking_type = Some("disabled".to_string());
                }
                rc.user_agent = Some(ua.clone());
                rc.skip_tls_verify = cfg.skip_tls_verify;
                rc.provider_identity = provider_identity.clone();
                if let Some(strict) = cfg.compat.supports_strict_mode {
                    rc.supports_strict_mode = strict;
                }
                rc.tool_schema_sanitizer = cfg.compat.tool_schema_sanitizer.clone();
                rc.extra_headers = cfg.compat.extra_headers.clone();
                rc.extra_body = cfg.compat.extra_body.clone();
                rc.http_policy = cfg.http_policy.clone();
                if let Some(authenticator) = &self.authenticator {
                    rc.request_signer = authenticator.request_signer(&cfg.base_url)?;
                }
                Arc::new(
                    ResponsesProvider::new(rc)
                        .map_err(|e| ProviderBuildError::Adapter(e.message))?,
                )
            }
            Some(ProviderType::Anthropic) => {
                register_compat("anthropic");
                let mut ac = AnthropicConfig::new(&cfg.api_key, &cfg.base_url, &cfg.model);
                ac.context_window = cfg.context_window;
                ac.apply_timeouts(&cfg.timeouts);
                ac.max_tokens = cfg.chat_options.max_tokens.unwrap_or(65536);
                ac.thinking_enabled = cfg.thinking_enabled;
                ac.thinking = cfg
                    .thinking_enabled
                    .unwrap_or_else(|| cfg.reasoning_model.unwrap_or(false));
                ac.thinking_budget = cfg.thinking_budget;
                ac.thinking_type = cfg.thinking_type.clone();
                if cfg.chat_options.reasoning_effort.as_ref().is_some_and(|e| {
                    matches!(e, jeikcode_kernel::provider::ReasoningEffort::Off)
                        || e.as_str().eq_ignore_ascii_case("off")
                        || e.as_str().eq_ignore_ascii_case("none")
                }) {
                    ac.thinking_enabled = Some(false);
                    ac.thinking = false;
                    ac.thinking_type = Some("disabled".to_string());
                }
                ac.reasoning_model = cfg.reasoning_model;
                ac.reasoning_policy =
                    ReasoningPolicy::from_config(cfg.reasoning_history.as_deref())
                        .map_err(ProviderBuildError::Adapter)?;
                ac.supports_vision = cfg.supports_vision;
                ac.user_agent = Some(ua.clone());
                ac.skip_tls_verify = cfg.skip_tls_verify;
                ac.provider_identity = provider_identity.clone();
                if let Some(send_sampling) = cfg.compat.send_sampling_params {
                    ac.send_sampling_params = send_sampling;
                }
                ac.auth_mode = cfg.compat.auth_mode.clone();
                ac.tool_schema_sanitizer = cfg.compat.tool_schema_sanitizer.clone();
                ac.extra_headers = cfg.compat.extra_headers.clone();
                ac.extra_body = cfg.compat.extra_body.clone();
                ac.http_policy = cfg.http_policy.clone();
                Arc::new(
                    AnthropicProvider::new(ac)
                        .map_err(|e| ProviderBuildError::Adapter(e.message))?,
                )
            }
            Some(ProviderType::Gemini) => {
                register_compat("gemini");
                let mut gc = GeminiConfig::new(&cfg.api_key, &cfg.base_url, &cfg.model);
                gc.context_window = cfg.context_window;
                gc.apply_timeouts(&cfg.timeouts);
                gc.max_tokens = Some(cfg.chat_options.max_tokens.unwrap_or(65536));
                gc.thinking_enabled = cfg.thinking_enabled;
                if cfg.chat_options.reasoning_effort.as_ref().is_some_and(|e| {
                    matches!(e, jeikcode_kernel::provider::ReasoningEffort::Off)
                        || e.as_str().eq_ignore_ascii_case("off")
                        || e.as_str().eq_ignore_ascii_case("none")
                }) {
                    gc.thinking_enabled = Some(false);
                }
                gc.thinking_budget = cfg.thinking_budget;
                gc.reasoning_model = cfg.reasoning_model;
                gc.reasoning_policy =
                    ReasoningPolicy::from_config(cfg.reasoning_history.as_deref())
                        .map_err(ProviderBuildError::Adapter)?;
                gc.supports_vision = cfg.supports_vision;
                gc.user_agent = Some(ua.clone());
                gc.skip_tls_verify = cfg.skip_tls_verify;
                gc.provider_identity = provider_identity.clone();
                gc.send_sampling_params = cfg.compat.send_sampling_params;
                gc.tool_schema_sanitizer = cfg.compat.tool_schema_sanitizer.clone();
                gc.extra_headers = cfg.compat.extra_headers.clone();
                gc.extra_body = cfg.compat.extra_body.clone();
                gc.http_policy = cfg.http_policy.clone();
                Arc::new(
                    GeminiProvider::new(gc).map_err(|e| ProviderBuildError::Adapter(e.message))?,
                )
            }
            Some(ProviderType::OpenAi) | None => {
                register_compat("chat");
                let mut pc = OpenAiCompatConfig::new(&cfg.api_key, &cfg.base_url, &cfg.model);
                pc.context_window = cfg.context_window;
                pc.apply_timeouts(&cfg.timeouts);
                // Config/protocol flag — not a model-name whitelist. OpenAI
                // and Anthropic wire formats accept base64 when this is true.
                pc.supports_vision = cfg.supports_vision;
                pc.max_tokens = Some(cfg.chat_options.max_tokens.unwrap_or(65536));
                pc.reasoning_model = cfg.reasoning_model;
                pc.reasoning_policy =
                    ReasoningPolicy::from_config(cfg.reasoning_history.as_deref())
                        .map_err(ProviderBuildError::Adapter)?;
                pc.thinking_type = cfg.thinking_type.clone();
                pc.thinking_keep = cfg.thinking_keep.clone();
                pc.thinking_budget = cfg.thinking_budget;
                pc.user_agent = Some(ua);
                pc.skip_tls_verify = cfg.skip_tls_verify;
                pc.provider_identity = provider_identity;
                if let Some(coalesce) = cfg.compat.coalesce_system {
                    pc.coalesce_system = coalesce;
                }
                if let Some(strict) = cfg.compat.supports_strict_mode {
                    pc.supports_strict_mode = Some(strict);
                }
                if let Some(stream_usage) = cfg.compat.stream_usage {
                    pc.stream_usage = stream_usage;
                }
                pc.max_tokens_field = cfg.compat.max_tokens_field.clone();
                pc.tool_schema_sanitizer = cfg.compat.tool_schema_sanitizer.clone();
                pc.extra_headers = cfg.compat.extra_headers.clone();
                pc.extra_body = cfg.compat.extra_body.clone();
                pc.http_policy = cfg.http_policy.clone();
                if let Some(authenticator) = &self.authenticator {
                    pc.request_signer = authenticator.request_signer(&cfg.base_url)?;
                }
                Arc::new(
                    OpenAiCompatProvider::new(pc)
                        .map_err(|e| ProviderBuildError::Adapter(e.message))?,
                )
            }
        };
        if let Some(session_id) = session_id {
            provider.bind_session_id(session_id);
        }
        Ok(provider)
    }
}

/// Default per-call output budget (the 64K tier) for a model that declares no
/// `max_tokens`, window-clamped. Delegates to the kernel's watermark model so the value the
/// agent loop puts on the wire and the value a configuration caller computes can never drift
/// apart. NOTE: a capability/protocol budget ONLY — it never feeds the context/watermark math.
pub fn default_max_tokens(context_window: u32) -> u32 {
    jeikcode_kernel::agent::wire_output_budget(context_window, None)
}

pub fn derive_tier_config(
    base: &CodingAgentConfig,
    provider_name: &str,
    provider: &jeikcode_config::config::provider::ProviderConfig,
) -> CodingAgentConfig {
    let mut tier = base.clone();
    tier.model = provider.model.clone();
    tier.provider_name = provider_name.to_string();
    tier.pricing = crate::resolve_provider_pricing(provider_name, provider);
    if let Some(base_url) = &provider.base_url {
        tier.base_url = base_url.clone();
    }
    if let Some(api_key) = provider.resolved_api_key() {
        tier.api_key = api_key;
    }
    tier.provider_type = provider.provider_type.clone();
    tier.context_window = provider.context_window as u32;
    tier.chat_options.max_tokens = provider.max_tokens.map(|value| value as u32);
    tier.thinking_type = provider.thinking_type.clone();
    tier.thinking_keep = provider.thinking_keep.clone();
    tier.reasoning_history = provider.reasoning_history.clone();
    tier.thinking_enabled = provider.thinking_enabled;
    tier.thinking_budget = provider.thinking_budget;
    tier.reasoning_model = provider.reasoning_model;
    tier.compat = provider.compat.clone();
    tier.user_agent = provider.user_agent.clone();
    tier.skip_tls_verify = provider.skip_tls_verify;
    tier.supports_vision = provider.accepts_images();
    tier.subagent_fast_provider = None;
    tier.subagent_capable_provider = None;
    tier.subagent_config = None;
    tier
}

pub fn tier_provider_builder(
    factory: Arc<dyn CodingProviderFactory>,
    base: &CodingAgentConfig,
    host_model: &str,
    provider_name: &str,
    provider: &jeikcode_config::config::provider::ProviderConfig,
) -> Option<SubagentProvider> {
    if provider.model == host_model {
        return None;
    }
    let tier = derive_tier_config(base, provider_name, provider);
    Some(Arc::new(move || factory.build(&tier, None).ok()))
}

/// Build a tier [`CodingAgentConfig`] from an already-resolved model selection
/// (design §14.2). Mirrors [`derive_tier_config`] but reads the flattened
/// [`ResolvedModelConfig`], so a tier can be a model profile on any account.
pub fn derive_tier_config_from_resolved(
    base: &CodingAgentConfig,
    resolved: &jeikcode_config::config::provider::ResolvedModelConfig,
) -> CodingAgentConfig {
    let mut tier = base.clone();
    tier.model = resolved.model.clone();
    tier.provider_name = resolved.selection_id.clone();
    tier.pricing = crate::resolve_resolved_pricing(resolved);
    if let Some(base_url) = &resolved.base_url {
        tier.base_url = base_url.clone();
    }
    if let Some(api_key) = &resolved.api_key {
        tier.api_key = api_key.clone();
    }
    tier.provider_type = resolved.provider_type.clone();
    tier.context_window = resolved.context_window as u32;
    tier.chat_options.max_tokens = resolved.max_tokens.map(|value| value as u32);
    tier.thinking_type = resolved.thinking_type.clone();
    tier.thinking_keep = resolved.thinking_keep.clone();
    tier.reasoning_history = resolved.reasoning_history.clone();
    tier.thinking_enabled = resolved.thinking_enabled;
    tier.thinking_budget = resolved.thinking_budget;
    tier.reasoning_model = resolved.reasoning_model;
    tier.compat = resolved.compat.clone();
    tier.user_agent = resolved.user_agent.clone();
    tier.skip_tls_verify = resolved.skip_tls_verify;
    tier.supports_vision = resolved.accepts_images();
    tier.subagent_fast_provider = None;
    tier.subagent_capable_provider = None;
    tier.subagent_config = None;
    tier
}

/// [`tier_provider_builder`] for a resolved model selection.
pub fn tier_provider_builder_from_resolved(
    factory: Arc<dyn CodingProviderFactory>,
    base: &CodingAgentConfig,
    host_model: &str,
    resolved: &jeikcode_config::config::provider::ResolvedModelConfig,
) -> Option<SubagentProvider> {
    if resolved.model == host_model {
        return None;
    }
    let tier = derive_tier_config_from_resolved(base, resolved);
    Some(Arc::new(move || factory.build(&tier, None).ok()))
}

pub fn resolve_subagent_tier_thunks(
    factory: Arc<dyn CodingProviderFactory>,
    base: &CodingAgentConfig,
    host_model: &str,
    config: &jeikcode_config::config::Config,
) -> (SubagentProvider, SubagentProvider) {
    let none = || -> SubagentProvider { Arc::new(|| None) };
    let Some((fast_key, capable_key)) =
        crate::subagent_tiers::resolve_tier_keys(config, host_model)
    else {
        return (none(), none());
    };
    let thunk_for = |key: &str| -> SubagentProvider {
        config
            .resolve_model(Some(key))
            .ok()
            .and_then(|resolved| {
                tier_provider_builder_from_resolved(factory.clone(), base, host_model, &resolved)
            })
            .unwrap_or_else(none)
    };
    (thunk_for(&fast_key), thunk_for(&capable_key))
}

pub fn refresh_subagent_tiers(
    factory: Arc<dyn CodingProviderFactory>,
    coding: &CodingAgentConfig,
    config: &jeikcode_config::config::Config,
) {
    if coding.subagent_fast_provider.is_none() && coding.subagent_capable_provider.is_none() {
        return;
    }
    let (fast, capable) = resolve_subagent_tier_thunks(factory, coding, &coding.model, config);
    if let Some(cell) = &coding.subagent_fast_provider {
        cell.reset(fast);
    }
    if let Some(cell) = &coding.subagent_capable_provider {
        cell.reset(capable);
    }
}

pub fn install_subagent_tiers(
    factory: Arc<dyn CodingProviderFactory>,
    coding: &mut CodingAgentConfig,
    config: &jeikcode_config::config::Config,
) {
    let (fast, capable) = resolve_subagent_tier_thunks(factory, coding, &coding.model, config);
    coding.subagent_fast_provider = Some(TierProvider::new(fast));
    coding.subagent_capable_provider = Some(TierProvider::new(capable));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn config(provider_type: &str) -> CodingAgentConfig {
        let mut cfg = CodingAgentConfig::new(
            "key",
            "http://127.0.0.1:8000/v1",
            "model",
            PathBuf::from("."),
        );
        cfg.provider_type = provider_type.to_string();
        cfg.context_window = 64_000;
        cfg.user_agent = Some("test-agent".into());
        cfg
    }

    #[test]
    fn dispatches_all_supported_provider_types() {
        let factory = DefaultCodingProviderFactory::new("fallback-agent");
        for kind in ["openai", "claude", "responses", "gemini"] {
            assert!(
                factory.build(&config(kind), None).is_ok(),
                "provider type {kind}"
            );
        }
        assert!(factory.build(&config("ollama"), None).is_err());
        assert!(factory.build(&config("OLLAMA"), None).is_err());
    }

    #[test]
    fn default_output_budget_is_the_64ki_tier_clamped_to_the_window() {
        // Unset `max_tokens` ⇒ the 64Ki default tier; never above the model window.
        assert_eq!(default_max_tokens(2_000_000), 65_536);
        assert_eq!(default_max_tokens(200_000), 65_536);
        assert_eq!(default_max_tokens(32_000), 32_000);
    }
}
