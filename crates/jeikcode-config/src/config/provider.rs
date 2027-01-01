use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 通用协议兼容旋钮（面向未选择内置提供商预设的第三方网关与自建代理）。
/// 在配置文件中以扁平键挂载在 `[providers.*]`、`[provider_accounts.*]` 或 `[models.*]` 下；
/// 账号级与模型级同时存在时，模型级覆盖账号级，`extra_headers`/`extra_body` 按键合并。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProviderCompatOptions {
    /// OpenAI Chat：是否合并连续首部 system 消息。`None` 时沿用适配器默认（false）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coalesce_system: Option<bool>,
    /// OpenAI Chat / Responses：是否在工具定义上发送 `strict: false`。`None` 时沿用适配器默认。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_strict_mode: Option<bool>,
    /// Anthropic：是否发送 temperature 等采样参数。`None` 时沿用适配器默认。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_sampling_params: Option<bool>,
    /// OpenAI Chat：是否在流式请求上发送 `stream_options.include_usage = true`。`None` 时默认 true。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_usage: Option<bool>,
    /// OpenAI Chat：显式指定输出上限字段（`"max_tokens"` | `"max_completion_tokens"`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens_field: Option<String>,
    /// Anthropic 鉴权模式（`"x-api-key"` | `"bearer"` | `"both"` | `"none"`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_mode: Option<String>,
    /// 工具参数 Schema 投影方言（`"default"` | `"gemini"` | `"moonshot"` | `"none"`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_schema_sanitizer: Option<String>,
    /// 用户模型级 override：关闭思考时使用/探测到的 wire 值。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_off_wire: Option<String>,
    /// 用户模型级 override：思考/签名历史回放策略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_replay_policy: Option<String>,
    /// 用户模型级 override：Gemini 等工具签名 bypass 模式。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tool_signature_bypass: Option<String>,
    /// 用户模型级 override：严格网关是否要求 assistant 历史必须携带 reasoning 字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_require_assistant_field: Option<bool>,
    /// 是否将 `base_url` 作为完整请求 URL 原样使用，不再自动补全协议路径或版本前缀。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_url: Option<bool>,
    /// OpenAI Responses / Chat 可选请求级缓存 TTL（`"24h"` 写入 `prompt_cache_retention`，其余值写入 `prompt_cache_options.ttl`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_cache_ttl: Option<String>,
    /// 额外附加到 HTTP 请求的自定义 Header（键大小写原样透传）。
    /// 必须放在所有标量字段之后，避免 `toml` 序列化触发 value-after-table 错误。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_headers: Option<BTreeMap<String, String>>,
    /// 额外合并到请求体顶层的自定义 JSON 字段（仅对象值参与合并）。
    /// 必须放在所有标量字段之后，避免 `toml` 序列化触发 value-after-table 错误。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_body: Option<serde_json::Value>,
}

impl ProviderCompatOptions {
    /// 将当前选项作为基底，并用 `override_opts` 中的非空项覆盖/合并。
    pub fn merged_with(&self, override_opts: &Self) -> Self {
        let extra_headers = match (&self.extra_headers, &override_opts.extra_headers) {
            (None, None) => None,
            (Some(base), None) => (!base.is_empty()).then(|| base.clone()),
            (None, Some(over)) => (!over.is_empty()).then(|| over.clone()),
            (Some(base), Some(over)) => {
                let mut merged = base.clone();
                for (k, v) in over {
                    merged.insert(k.clone(), v.clone());
                }
                (!merged.is_empty()).then_some(merged)
            }
        };
        let extra_body = match (&self.extra_body, &override_opts.extra_body) {
            (Some(serde_json::Value::Object(base)), Some(serde_json::Value::Object(over))) => {
                let mut merged = base.clone();
                for (k, v) in over {
                    merged.insert(k.clone(), v.clone());
                }
                Some(serde_json::Value::Object(merged))
            }
            (_, Some(over)) => Some(over.clone()),
            (Some(base), None) => Some(base.clone()),
            (None, None) => None,
        };
        Self {
            coalesce_system: override_opts.coalesce_system.or(self.coalesce_system),
            supports_strict_mode: override_opts
                .supports_strict_mode
                .or(self.supports_strict_mode),
            send_sampling_params: override_opts
                .send_sampling_params
                .or(self.send_sampling_params),
            stream_usage: override_opts.stream_usage.or(self.stream_usage),
            max_tokens_field: override_opts
                .max_tokens_field
                .clone()
                .or_else(|| self.max_tokens_field.clone()),
            auth_mode: override_opts
                .auth_mode
                .clone()
                .or_else(|| self.auth_mode.clone()),
            tool_schema_sanitizer: override_opts
                .tool_schema_sanitizer
                .clone()
                .or_else(|| self.tool_schema_sanitizer.clone()),
            extra_headers,
            extra_body,
            reasoning_off_wire: override_opts
                .reasoning_off_wire
                .clone()
                .or_else(|| self.reasoning_off_wire.clone()),
            reasoning_replay_policy: override_opts
                .reasoning_replay_policy
                .clone()
                .or_else(|| self.reasoning_replay_policy.clone()),
            reasoning_tool_signature_bypass: override_opts
                .reasoning_tool_signature_bypass
                .clone()
                .or_else(|| self.reasoning_tool_signature_bypass.clone()),
            reasoning_require_assistant_field: override_opts
                .reasoning_require_assistant_field
                .or(self.reasoning_require_assistant_field),
            full_url: override_opts.full_url.or(self.full_url),
            prompt_cache_ttl: override_opts
                .prompt_cache_ttl
                .clone()
                .or_else(|| self.prompt_cache_ttl.clone()),
        }
    }
}

/// Optional local estimate in USD per million tokens. Absence means pricing is
/// unknown; an explicitly configured all-zero value means the model is free.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ProviderPricing {
    pub input_per_million: f64,
    pub output_per_million: f64,
    #[serde(default)]
    pub cached_input_per_million: f64,
}

impl ProviderPricing {
    pub fn validated(self) -> Option<Self> {
        [
            self.input_per_million,
            self.output_per_million,
            self.cached_input_per_million,
        ]
        .into_iter()
        .all(|value| value.is_finite() && value >= 0.0)
        .then_some(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    #[serde(rename = "type")]
    pub provider_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    pub model: String,
    pub base_url: Option<String>,
    pub system_prompt: Option<String>,
    /// Override User-Agent for this provider (useful when the upstream blocks generic UAs).
    /// Defaults to `jeikcode/<version>` if not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    /// Maximum tokens to use for context (system prompt + messages).
    /// The windowing algorithm fits messages within this budget,
    /// condensing old tool results to save space.
    /// Defaults vary by provider type; use `default_context_window_for` after deserialization.
    #[serde(default = "default_context_window")]
    pub context_window: usize,
    /// Maximum tokens the model can output per response.
    /// Larger values allow batching multiple write_file calls in one turn.
    /// If not set, defaults to context_window / 4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<usize>,
    /// Kimi K2.5 / K2.6 thinking control — emitted as `thinking.type`
    /// in the request body. `"enabled"` | `"disabled"`. K2-thinking is
    /// always on and ignores this. Unset = don't forward the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_type: Option<String>,
    /// Kimi K2.6 Preserved Thinking — emitted as `thinking.keep` in the
    /// request body. `"all"` to have the server reprocess historical
    /// reasoning_content (more expensive). Unset = default behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_keep: Option<String>,
    /// Override the history-echo policy for `reasoning_content` on
    /// historical assistant tool_call messages. `"include"` = always echo
    /// the stored reasoning back (default for DeepSeek, Moonshot Kimi, MiMo, Grok);
    /// `"exclude"` = never echo (safe default for plain OpenAI / GLM). Unset =
    /// use the built-in auto-detect heuristic based on model name / base_url.
    /// Lets users work around new provider quirks without a code change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_history: Option<String>,
    /// DeepSeek V4 reasoning effort control ("high" | "max").
    /// Sent as top-level `reasoning_effort` in the request body.
    /// None = don't send the field (API uses its own default).
    /// Only emitted when the provider's base_url or model name
    /// matches the applicable heuristic (see OpenAiProvider).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    /// Customizable list of reasoning effort levels (e.g. `["low", "medium", "high", "xhigh"]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_levels: Option<Vec<String>>,
    /// Whether extended thinking is enabled for this provider.
    /// For Claude: sends `thinking.type = "enabled"` in request body.
    /// Default: not set (thinking disabled).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_enabled: Option<bool>,
    /// Maximum tokens allocated to the thinking phase.
    /// Claude (<= 4.6): sent as `thinking.budget_tokens`.
    /// Gemini 2.5: sent as `thinkingConfig.thinkingBudget`.
    /// Claude 4.7+, Gemini 3+, OpenAI, and Responses do not use this field.
    /// The resolved budget never expands `max_tokens`; it is clamped down to
    /// leave answer room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget: Option<u32>,
    /// Skip TLS certificate verification for this provider.
    /// Useful for self-signed certificates in enterprise/internal environments.
    /// Default: false (TLS verification enabled).
    /// WARNING: Setting this to true reduces security by accepting any certificate.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_tls_verify: bool,
    /// If true, this provider was added at runtime (e.g. OAuth /login)
    /// and should NOT be persisted to config.toml on save.
    #[serde(skip)]
    pub ephemeral: bool,
    /// Capability rank for the `task` subagent's strong/weak auto-routing. Higher = more
    /// capable. A provider WITHOUT this set does NOT participate in tier routing. Populated
    /// from the JeikCode server's model list at login (or hand-written in config.toml). When
    /// ≥2 providers carry it, the highest is the `capable` tier and the lowest the `fast`
    /// tier; fewer than 2 (or a non-participating host) ⇒ the subagent uses the current model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capable_model: Option<i64>,
    /// Whether this model accepts image inputs on the wire (OpenAI
    /// `image_url` / Anthropic base64 `image` blocks). `None` = unset —
    /// resolved by [`resolve_supports_vision`] (opt-in: openai/claude/anthropic
    /// default **false**; other types fall back to the model-name heuristic).
    ///
    /// TOML key is **`image_input`** on both legacy `[providers.*]` and new
    /// `[models.*]` entries. The older name `supports_vision` is still accepted
    /// when reading. Set interactively via `/provider`, or by CodingPlan login.
    #[serde(
        default,
        rename = "image_input",
        alias = "supports_vision",
        skip_serializing_if = "Option::is_none"
    )]
    pub supports_vision: Option<bool>,
    /// 该模型是否支持视频输入（TOML 键为 `video_input`，兼容别名 `supports_video`）。
    #[serde(
        default,
        rename = "video_input",
        alias = "supports_video",
        skip_serializing_if = "Option::is_none"
    )]
    pub supports_video: Option<bool>,
    /// 该模型是否支持音频输入（TOML 键为 `audio_input`，兼容别名 `supports_audio`）。
    #[serde(
        default,
        rename = "audio_input",
        alias = "supports_audio",
        skip_serializing_if = "Option::is_none"
    )]
    pub supports_audio: Option<bool>,
    /// 该模型是否支持 PDF/文档/富媒体输入（TOML 键为 `rich_media_input`，兼容别名 `supports_rich_media`）。
    #[serde(
        default,
        rename = "rich_media_input",
        alias = "supports_rich_media",
        skip_serializing_if = "Option::is_none"
    )]
    pub supports_rich_media: Option<bool>,
    /// Whether this model is a reasoning / thinking model that requires echoing
    /// reasoning content or thinking blocks on subsequent turns.
    /// `None` = unset (auto-detected from model name and base URL).
    /// Defaults to false in UI model creation.
    #[serde(
        default,
        rename = "reasoning_model",
        alias = "is_reasoning_model",
        alias = "thinking_model",
        skip_serializing_if = "Option::is_none"
    )]
    pub reasoning_model: Option<bool>,
    /// 通用协议兼容旋钮（标量字段位于 TOML 表之前，避免 value-after-table 错误）。
    #[serde(flatten, default)]
    pub compat: ProviderCompatOptions,
    /// Optional price snapshot used for local `/cost` estimates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<ProviderPricing>,
}

/// Resolve whether image bytes should be encoded for a model selection.
///
/// Priority:
/// 1. Explicit `image_input` / `supports_vision` in config (`Some(true|false)`)
/// 2. OpenAI-compatible / Anthropic Messages protocol → `false` (opt-in;
///    avoids pure-text gateways 400ing on accidental multimodal payloads)
/// 3. Gemini → `true`; other / unrecognized types → model-name heuristic
///
/// When the main model accepts images, paste/send go straight to it and VL
/// preprocessing is skipped — even if `vision_preprocessor_provider` is set.
pub fn resolve_supports_vision(explicit: Option<bool>, provider_type: &str, model: &str) -> bool {
    if let Some(v) = explicit {
        return v;
    }
    match super::provider_preset::ProviderType::from_alias(provider_type) {
        Some(
            super::provider_preset::ProviderType::OpenAi
            | super::provider_preset::ProviderType::Anthropic
            | super::provider_preset::ProviderType::Responses,
        ) => false,
        Some(super::provider_preset::ProviderType::Gemini) => true,
        _ => crate::util::model_name_suggests_vision(model),
    }
}

/// Major Gemini generation from a model id (`gemini-2.5-flash` → 2,
/// `gemini-live-2.5-flash` → 2, `gemini-3.8-flash` → 3, `gemini-4-pro` → 4).
/// `None` when the name is not a versioned Gemini id (e.g. `gemini-exp-1206`).
pub fn gemini_major_version(model: &str) -> Option<u32> {
    let raw = model.trim();
    let stem = raw.rsplit(['/', ':']).next().unwrap_or(raw).trim();
    let stem = stem
        .strip_prefix("models/")
        .unwrap_or(stem)
        .to_ascii_lowercase()
        .replace('_', "-");
    let rest = stem
        .strip_prefix("gemini-live-")
        .or_else(|| stem.strip_prefix("gemini-"))
        .or_else(|| stem.strip_prefix("gemini"))
        .map(|s| s.trim_start_matches('-'))?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok().filter(|&n| n > 0)
}

/// Gemini 2.5 and **Gemini 3+** think by default. 2.0 / 1.5 do not.
pub fn gemini_defaults_thinking(model: &str) -> bool {
    match gemini_major_version(model) {
        Some(v) if v >= 3 => true,
        Some(2) => {
            let s = model.to_ascii_lowercase().replace('_', "-");
            s.contains("gemini-2.5") || s.contains("gemini2.5")
        }
        _ => false,
    }
}

/// Gemini 2.5 uses `thinkingBudget`; Gemini 3+ and non-Gemini models routed
/// through the Gemini protocol default to `thinkingConfig.thinkingLevel`.
pub fn gemini_uses_thinking_level(model: &str) -> bool {
    if model.to_ascii_lowercase().contains("gemini") {
        !gemini_major_version(model).is_some_and(|v| v < 3)
    } else {
        true
    }
}

/// Resolve whether this model is treated as a reasoning / thinking model.
///
/// Priority:
/// 1. Explicit `reasoning_model` in config (`Some(true|false)`)
/// 2. If unset (`None`), auto-detect based on model name & base_url (e.g. grok, deepseek-v4, kimi, etc.)
pub fn resolve_is_reasoning_model(explicit: Option<bool>, model: &str, base_url: &str) -> bool {
    if let Some(v) = explicit {
        return v;
    }
    let m = model.to_ascii_lowercase();
    let u = base_url.to_ascii_lowercase();
    m.contains("grok")
        || m.contains("deepseek")
        || u.contains("deepseek.com")
        || gemini_defaults_thinking(model)
        || m.starts_with("kimi-")
        || m.starts_with("moonshot")
        || m.starts_with("mimo-")
        || u.contains("moonshot")
        || u.contains("kimi")
        || u.contains("xiaomimimo")
        || u.contains("mimo")
}

/// Full standard reasoning-effort ladder used only when neither configuration
/// nor a model capability recommendation provides a supported level list.
pub fn full_reasoning_levels() -> Vec<String> {
    vec![
        "off".into(),
        "minimal".into(),
        "low".into(),
        "medium".into(),
        "high".into(),
        "xhigh".into(),
        "max".into(),
    ]
}

/// Cycle list for Ctrl+T / `/effort` when `reasoning_levels` is unset.
///
/// The caller is expected to resolve model capability recommendations first;
/// this only provides the full standard fallback ladder.
///
/// `reasoning_effort` (the current wire value) is a **separate** field: set
/// either one and the UI still shows the control; this list is what gets cycled.
pub fn default_reasoning_levels_for(_model: &str) -> Vec<String> {
    full_reasoning_levels()
}

/// Suggested current gear when adding a model that has no `reasoning_effort` yet.
pub fn default_reasoning_effort_for(model: &str) -> Option<String> {
    let m = model.to_ascii_lowercase();
    if m.contains("grok") {
        Some("high".into())
    } else {
        None
    }
}

/// A provider *account*: a reusable connection + credential identity (new schema,
/// design §3.2). `provider` references a preset id (see
/// [`super::provider_preset`]) or a custom-compatible preset. One account can
/// back many [`ModelProfileConfig`]s, so two models from the same vendor no
/// longer duplicate `type` / `base_url` / `api_key`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProviderAccountConfig {
    /// Preset id or custom protocol preset (`openai-compatible` /
    /// `anthropic-compatible` / `responses-compatible` / `gemini-compatible`).
    pub provider: String,
    /// Optional default protocol override for endpoints that do not specify one.
    /// Provider identity and wire protocol are deliberately independent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    /// Default endpoint used by models that do not select one explicitly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// Compatibility default endpoint URL. New configurations should prefer an
    /// explicit [`ProviderEndpointConfig`] so one account can back several
    /// protocol/endpoint combinations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_tls_verify: bool,
    /// Enterprise/self-hosted control-plane URL for OAuth-style providers
    /// (reserved; unused until an OAuth adapter lands).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enterprise_url: Option<String>,
    /// 账号级通用协议兼容旋钮（如 `auth_mode`、`extra_headers`、`extra_body` 等，可被模型级覆盖）。
    #[serde(flatten, default)]
    pub compat: ProviderCompatOptions,
    /// Runtime-only account (e.g. OAuth `/login`); never persisted to disk.
    #[serde(skip)]
    pub ephemeral: bool,
}

/// A concrete protocol endpoint backed by one provider account.
///
/// The account owns identity and credentials; the endpoint owns protocol and
/// connection details. Multiple endpoints may reference the same account, which
/// lets one API key serve different protocols or base URLs without duplication.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderEndpointConfig {
    pub account: String,
    pub protocol: String,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_tls_verify: bool,
    /// Endpoint-level compatibility options. Account values remain the base and
    /// model-level values still win when a request is resolved.
    #[serde(flatten, default)]
    pub compat: ProviderCompatOptions,
}

/// A model *profile*: a selectable model plus its model-specific behavior (new
/// schema, design §3.3). `account` references a [`ProviderAccountConfig`]; the
/// profile owns only per-model limits, so an account can expose several models.
/// The recommended selection-id key is `<account>/<model-or-alias>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelProfileConfig {
    pub account: String,
    /// Optional explicit endpoint. When absent, the account's compatibility
    /// default endpoint is resolved from `protocol` + `base_url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Wire model name sent to the provider (kept separate from the selection id
    /// so aliases / deployment names are supported).
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Optional per-model system-prompt override (carried through resolution,
    /// design §14.5). Projected from a legacy provider's `system_prompt`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// Explicit context-window override. `None` keeps the value sparse so
    /// protocol defaults and model capability recommendations can evolve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<usize>,
    /// Per-model capability rank for the `task` subagent's strong/weak routing
    /// (design §14.2). Higher = more capable; unset ⇒ does not participate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capable_model: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_keep: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_history: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_levels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget: Option<u32>,
    /// Whether this model accepts image inputs. TOML key: `image_input`
    /// (alias `supports_vision`). See [`ProviderConfig::supports_vision`].
    #[serde(
        default,
        rename = "image_input",
        alias = "supports_vision",
        skip_serializing_if = "Option::is_none"
    )]
    pub supports_vision: Option<bool>,
    /// 该模型是否支持视频输入（TOML 键为 `video_input`，兼容别名 `supports_video`）。
    #[serde(
        default,
        rename = "video_input",
        alias = "supports_video",
        skip_serializing_if = "Option::is_none"
    )]
    pub supports_video: Option<bool>,
    /// 该模型是否支持音频输入（TOML 键为 `audio_input`，兼容别名 `supports_audio`）。
    #[serde(
        default,
        rename = "audio_input",
        alias = "supports_audio",
        skip_serializing_if = "Option::is_none"
    )]
    pub supports_audio: Option<bool>,
    /// 该模型是否支持 PDF/文档/富媒体输入（TOML 键为 `rich_media_input`，兼容别名 `supports_rich_media`）。
    #[serde(
        default,
        rename = "rich_media_input",
        alias = "supports_rich_media",
        skip_serializing_if = "Option::is_none"
    )]
    pub supports_rich_media: Option<bool>,
    /// Whether this model is a reasoning / thinking model.
    #[serde(
        default,
        rename = "reasoning_model",
        alias = "is_reasoning_model",
        alias = "thinking_model",
        skip_serializing_if = "Option::is_none"
    )]
    pub reasoning_model: Option<bool>,
    /// 模型级通用协议兼容旋钮（覆盖账号级配置）。
    #[serde(flatten, default)]
    pub compat: ProviderCompatOptions,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<ProviderPricing>,
}

/// One flattened, immutable resolution of a model selection (design §3.4). This
/// is the single value provider construction consumes — accounts, presets,
/// legacy entries, and environment variables are all resolved away by
/// [`super::Config::resolve_model`]. Carries everything a provider adapter needs
/// (including the per-model dynamic `base_url` and `system_prompt`, §14.5) but
/// owns no runtime state. Never serialized; `Debug` redacts the api key.
#[derive(Clone)]
pub struct ResolvedModelConfig {
    pub selection_id: String,
    pub account_id: String,
    /// Explicit endpoint id, when the model selected one.
    pub endpoint_id: Option<String>,
    /// Provider definition id (or legacy provider id).
    pub provider_id: String,
    /// Wire protocol string the provider factory dispatches on.
    pub provider_type: String,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub model: String,
    pub context_window: usize,
    /// Explicit persisted override, when the user pinned one.
    pub context_window_override: Option<usize>,
    pub max_tokens: Option<usize>,
    pub system_prompt: Option<String>,
    pub user_agent: Option<String>,
    pub skip_tls_verify: bool,
    pub thinking_type: Option<String>,
    pub thinking_keep: Option<String>,
    pub reasoning_history: Option<String>,
    pub reasoning_effort: Option<String>,
    pub reasoning_levels: Option<Vec<String>>,
    pub thinking_enabled: Option<bool>,
    pub thinking_budget: Option<u32>,
    pub capable_model: Option<i64>,
    pub pricing: Option<ProviderPricing>,
    /// Explicit config value (may be `None` when unset).
    pub supports_vision: Option<bool>,
    /// 显式配置的视频输入能力（未设置时为 `None`）。
    pub supports_video: Option<bool>,
    /// 显式配置的音频输入能力（未设置时为 `None`）。
    pub supports_audio: Option<bool>,
    /// 显式配置的文档/富媒体输入能力（未设置时为 `None`）。
    pub supports_rich_media: Option<bool>,
    /// Explicit config value (may be `None` when unset).
    pub reasoning_model: Option<bool>,
    /// 合并账号级与模型级后的通用协议兼容旋钮。
    pub compat: ProviderCompatOptions,
}

/// Fully resolved connection facts for one account endpoint.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedEndpoint {
    pub id: Option<String>,
    pub protocol: String,
    pub base_url: Option<String>,
    pub user_agent: Option<String>,
    pub skip_tls_verify: bool,
    pub compat: ProviderCompatOptions,
}

impl std::fmt::Debug for ResolvedModelConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedModelConfig")
            .field("selection_id", &self.selection_id)
            .field("account_id", &self.account_id)
            .field("endpoint_id", &self.endpoint_id)
            .field("provider_id", &self.provider_id)
            .field("provider_type", &self.provider_type)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("model", &self.model)
            .field("context_window", &self.context_window)
            .finish_non_exhaustive()
    }
}

impl ResolvedModelConfig {
    /// Reconstruct a legacy-shaped [`ProviderConfig`] from this resolution.
    /// Lets consumers that still key off `config.providers` (the daemon live
    /// runtime, the TUI `/think`/`/effort` readers) accept a new-schema or
    /// folded-CodingPlan selection without a full schema migration. `ephemeral`
    /// is always `false` — a resolved selection is a persisted/projected model,
    /// never a runtime-only provider handle.
    pub fn to_provider_config(&self) -> ProviderConfig {
        ProviderConfig {
            provider_type: self.provider_type.clone(),
            api_key: self.api_key.clone(),
            model: self.model.clone(),
            base_url: self.base_url.clone(),
            system_prompt: self.system_prompt.clone(),
            user_agent: self.user_agent.clone(),
            context_window: self.context_window,
            max_tokens: self.max_tokens,
            thinking_type: self.thinking_type.clone(),
            thinking_keep: self.thinking_keep.clone(),
            reasoning_history: self.reasoning_history.clone(),
            reasoning_effort: self.reasoning_effort.clone(),
            reasoning_levels: self.reasoning_levels.clone(),
            thinking_enabled: self.thinking_enabled,
            thinking_budget: self.thinking_budget,
            skip_tls_verify: self.skip_tls_verify,
            ephemeral: false,
            capable_model: self.capable_model,
            pricing: self.pricing,
            supports_vision: self.supports_vision,
            supports_video: self.supports_video,
            supports_audio: self.supports_audio,
            supports_rich_media: self.supports_rich_media,
            reasoning_model: self.reasoning_model,
            compat: self.compat.clone(),
        }
    }

    /// Whether image bytes should be sent for this resolved selection.
    pub fn accepts_images(&self) -> bool {
        resolve_supports_vision(self.supports_vision, &self.provider_type, &self.model)
    }

    /// Whether this resolved model selection is a reasoning model.
    pub fn is_reasoning_model(&self) -> bool {
        resolve_is_reasoning_model(
            self.reasoning_model,
            &self.model,
            self.base_url.as_deref().unwrap_or(""),
        )
    }
}

impl ProviderConfig {
    /// True if this provider's active model can accept image inputs.
    /// Honors explicit `supports_vision` when set; otherwise OpenAI/Anthropic
    /// protocol defaults to false (opt-in), other types use the model-name heuristic.
    pub fn accepts_images(&self) -> bool {
        resolve_supports_vision(self.supports_vision, &self.provider_type, &self.model)
    }

    /// True if this provider's active model is a reasoning model.
    pub fn is_reasoning_model(&self) -> bool {
        resolve_is_reasoning_model(
            self.reasoning_model,
            &self.model,
            self.base_url.as_deref().unwrap_or(""),
        )
    }

    /// Retrieve the effective reasoning effort levels for this provider.
    ///
    /// `reasoning_levels` (the Ctrl+T cycle list) wins when set. Otherwise the
    /// model-name heuristic in [`default_reasoning_levels_for`] applies.
    /// `reasoning_effort` is the *current* gear sent on the wire — a different
    /// field. Setting either is enough for the UI to show the control.
    pub fn effective_reasoning_levels(&self) -> Vec<String> {
        if let Some(ref levels) = self.reasoning_levels {
            if !levels.is_empty() {
                return levels.clone();
            }
        }
        default_reasoning_levels_for(&self.model)
    }

    /// Resolve the API key for this provider, taking environment variables into account.
    ///
    /// Resolution order:
    /// 1. If `api_key` is configured as a non-empty string:
    ///    a. If it contains `$`, expand environment variables (e.g. `$MY_KEY`, `${MY_KEY}`, `${MY_KEY:-default}`).
    ///    b. If it matches an existing environment variable name (e.g. `api_key = "MY_KEY_VAR"`), return its value.
    ///    c. Otherwise, return the configured string as a literal key.
    /// 2. If `api_key` is `None` or empty (or expanded to empty):
    ///    a. Check provider-type specific environment variables (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY`).
    ///    b. Check general environment variable `JEIKCODE_API_KEY`.
    pub fn resolved_api_key(&self) -> Option<String> {
        if let Some(key_str) = self.api_key.as_deref() {
            let trimmed = key_str.trim();
            if !trimmed.is_empty() {
                if trimmed.contains('$') {
                    let expanded = expand_env_vars(trimmed);
                    if !expanded.trim().is_empty() {
                        return Some(expanded);
                    }
                } else if let Ok(env_val) = std::env::var(trimmed) {
                    if !env_val.trim().is_empty() {
                        return Some(env_val);
                    }
                } else {
                    return Some(trimmed.to_string());
                }
            }
        }

        let env_var = match super::provider_preset::ProviderType::from_alias(&self.provider_type) {
            Some(
                super::provider_preset::ProviderType::OpenAi
                | super::provider_preset::ProviderType::Responses,
            ) => "OPENAI_API_KEY",
            Some(super::provider_preset::ProviderType::Anthropic) => "ANTHROPIC_API_KEY",
            Some(super::provider_preset::ProviderType::Gemini) => "GEMINI_API_KEY",
            None => "",
        };

        if !env_var.is_empty() {
            if let Ok(val) = std::env::var(env_var) {
                if !val.trim().is_empty() {
                    return Some(val);
                }
            }
        }

        if let Ok(val) = std::env::var("JEIKCODE_API_KEY") {
            if !val.trim().is_empty() {
                return Some(val);
            }
        }

        None
    }
}

/// Expand environment variables in a string.
///
/// Supports `$VAR`, `${VAR}`, `${VAR:-default}` syntax.
pub fn expand_env_vars(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() {
            if chars[i + 1] == '{' {
                i += 2; // skip ${
                let mut var_name = String::new();
                let mut default_val = String::new();
                let mut has_default = false;

                while i < chars.len() && chars[i] != '}' {
                    if !has_default && chars[i] == ':' && i + 1 < chars.len() && chars[i + 1] == '-'
                    {
                        has_default = true;
                        i += 2;
                        continue;
                    }
                    if has_default {
                        default_val.push(chars[i]);
                    } else {
                        var_name.push(chars[i]);
                    }
                    i += 1;
                }
                if i < chars.len() && chars[i] == '}' {
                    i += 1; // skip }
                }

                let val = std::env::var(&var_name)
                    .ok()
                    .filter(|v| !v.trim().is_empty());
                if let Some(v) = val {
                    result.push_str(&v);
                } else if has_default {
                    result.push_str(&default_val);
                }
            } else if chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_' {
                i += 1; // skip $
                let mut var_name = String::new();
                while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                    var_name.push(chars[i]);
                    i += 1;
                }
                if let Ok(val) = std::env::var(&var_name) {
                    result.push_str(&val);
                }
            } else {
                result.push(chars[i]);
                i += 1;
            }
        } else {
            result.push(chars[i]);
            i += 1;
        }
    }

    result
}

fn default_context_window() -> usize {
    128000
}

pub fn default_context_window_for(provider_type: &str) -> usize {
    match super::provider_preset::ProviderType::from_alias(provider_type) {
        Some(super::provider_preset::ProviderType::Gemini) => 1_048_576,
        _ => 128000,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pricing_is_optional_and_explicit_zero_means_free() {
        let unknown: ProviderConfig = toml::from_str(
            r#"
type = "openai"
model = "custom"
base_url = "https://example.test/v1"
"#,
        )
        .unwrap();
        assert_eq!(unknown.pricing, None);

        let free: ProviderConfig = toml::from_str(
            r#"
type = "openai"
model = "custom"
base_url = "https://example.test/v1"
[pricing]
input_per_million = 0
output_per_million = 0
"#,
        )
        .unwrap();
        assert_eq!(
            free.pricing,
            Some(ProviderPricing {
                input_per_million: 0.0,
                output_per_million: 0.0,
                cached_input_per_million: 0.0,
            })
        );
        assert!(ProviderPricing {
            input_per_million: -1.0,
            output_per_million: 0.0,
            cached_input_per_million: 0.0,
        }
        .validated()
        .is_none());
    }

    #[test]
    fn accepts_images_false_for_text_only_model() {
        // OpenAI protocol defaults to false when unset (opt-in multimodal).
        let toml_str = r#"
            type = "openai"
            model = "GLM-5.1"
            api_key = "sk-test"
            base_url = "https://api-ai.github.com/JeikCode/JeikCode/v1"
            image_input = false
        "#;
        let cfg: ProviderConfig = toml::from_str(toml_str).expect("parse");
        assert!(!cfg.accepts_images());
        // Unset + openai protocol → false.
        let open: ProviderConfig = toml::from_str(
            r#"
            type = "openai"
            model = "GLM-5.1"
            api_key = "sk-test"
        "#,
        )
        .expect("parse");
        assert!(!open.accepts_images());
        // Explicit true still wins for custom VL gateways.
        let vl: ProviderConfig = toml::from_str(
            r#"
            type = "openai"
            model = "my-vl"
            api_key = "sk-test"
            image_input = true
        "#,
        )
        .expect("parse");
        assert!(vl.accepts_images());
    }

    #[test]
    fn accepts_images_true_via_heuristic_on_known_vision_model() {
        // Non-OpenAI/Anthropic types fall back to the model-name heuristic.
        let toml_str = r#"
            type = "custom-vision-endpoint"
            model = "llava"
            api_key = "sk-test"
        "#;
        let cfg: ProviderConfig = toml::from_str(toml_str).expect("parse");
        assert!(cfg.accepts_images());
    }

    #[test]
    fn thinking_fields_default_to_none() {
        let toml_str = r#"
            type = "claude"
            model = "claude-sonnet-4"
            base_url = "https://api.anthropic.com"
            context_window = 128000
        "#;
        let cfg: ProviderConfig = toml::from_str(toml_str).expect("parse");
        assert!(cfg.thinking_enabled.is_none());
        assert!(cfg.thinking_budget.is_none());
    }

    #[test]
    fn thinking_fields_parse_correctly() {
        let toml_str = r#"
            type = "claude"
            model = "claude-sonnet-4"
            base_url = "https://api.anthropic.com"
            context_window = 128000
            thinking_enabled = true
            thinking_budget = 20000
        "#;
        let cfg: ProviderConfig = toml::from_str(toml_str).expect("parse");
        assert_eq!(cfg.thinking_enabled, Some(true));
        assert_eq!(cfg.thinking_budget, Some(20000));
    }

    #[test]
    fn skip_tls_verify_defaults_to_false() {
        let toml_str = r#"
            type = "openai"
            model = "gpt-4o"
            api_key = "sk-test"
        "#;
        let cfg: ProviderConfig = toml::from_str(toml_str).expect("parse");
        assert!(
            !cfg.skip_tls_verify,
            "skip_tls_verify should default to false"
        );
    }

    #[test]
    fn skip_tls_verify_can_be_set_true() {
        let toml_str = r#"
            type = "openai"
            model = "gpt-4o"
            api_key = "sk-test"
            base_url = "https://self-signed.example.com/v1"
            skip_tls_verify = true
        "#;
        let cfg: ProviderConfig = toml::from_str(toml_str).expect("parse");
        assert!(cfg.skip_tls_verify, "skip_tls_verify should be true");
    }

    #[test]
    fn resolve_supports_vision_prefers_explicit_then_protocol() {
        assert!(resolve_supports_vision(
            Some(true),
            "openai",
            "deepseek-chat"
        ));
        assert!(!resolve_supports_vision(Some(false), "openai", "gpt-4o"));
        // Unset + OpenAI/Anthropic protocol → false (opt-in).
        assert!(!resolve_supports_vision(None, "openai", "any-custom-model"));
        assert!(!resolve_supports_vision(None, "claude", "any-custom-model"));
        assert!(!resolve_supports_vision(
            None,
            "anthropic",
            "any-custom-model"
        ));
        // Unrecognized types fall back to the name heuristic.
        assert!(!resolve_supports_vision(None, "custom-provider", "llama3"));
        assert!(resolve_supports_vision(None, "custom-provider", "llava"));
    }

    #[test]
    fn image_input_round_trips_in_toml() {
        // Canonical TOML key on disk is `image_input`.
        let toml_str = r#"
            type = "openai"
            model = "my-vl-model"
            api_key = "sk-test"
            image_input = true
        "#;
        let cfg: ProviderConfig = toml::from_str(toml_str).expect("parse");
        assert_eq!(cfg.supports_vision, Some(true));
        assert!(cfg.accepts_images());
        let s = toml::to_string(&cfg).expect("serialize");
        assert!(
            s.contains("image_input = true"),
            "serialize must use image_input key: {s}"
        );
        // Legacy alias still loads.
        let legacy: ProviderConfig = toml::from_str(
            r#"
            type = "openai"
            model = "x"
            supports_vision = false
        "#,
        )
        .expect("parse alias");
        assert_eq!(legacy.supports_vision, Some(false));
    }

    #[test]
    fn model_profile_image_input_parses() {
        let toml_str = r#"
            account = "maxo"
            model = "auto"
            context_window = 262144
            image_input = true
        "#;
        let m: ModelProfileConfig = toml::from_str(toml_str).expect("parse model profile");
        assert_eq!(m.supports_vision, Some(true));
    }

    #[test]
    fn skip_tls_verify_not_serialized_when_false() {
        let cfg = ProviderConfig {
            provider_type: "openai".into(),
            api_key: Some("sk-test".into()),
            model: "gpt-4o".into(),
            base_url: None,
            system_prompt: None,
            user_agent: None,
            context_window: 128000,
            max_tokens: None,
            thinking_type: None,
            thinking_keep: None,
            reasoning_history: None,
            reasoning_effort: None,
            reasoning_levels: None,
            thinking_enabled: None,
            thinking_budget: None,
            skip_tls_verify: false,
            ephemeral: false,
            capable_model: None,
            pricing: None,
            supports_vision: None,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: None,
            compat: Default::default(),
        };
        let serialized = toml::to_string(&cfg).expect("serialize");
        assert!(
            !serialized.contains("skip_tls_verify"),
            "skip_tls_verify should not be serialized when false"
        );
    }

    #[test]
    fn skip_tls_verify_serialized_when_true() {
        let cfg = ProviderConfig {
            provider_type: "openai".into(),
            api_key: Some("sk-test".into()),
            model: "gpt-4o".into(),
            base_url: Some("https://self-signed.example.com/v1".into()),
            system_prompt: None,
            user_agent: None,
            context_window: 128000,
            max_tokens: None,
            thinking_type: None,
            thinking_keep: None,
            reasoning_history: None,
            reasoning_effort: None,
            reasoning_levels: None,
            thinking_enabled: None,
            thinking_budget: None,
            skip_tls_verify: true,
            ephemeral: false,
            capable_model: None,
            pricing: None,
            supports_vision: None,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: None,
            compat: Default::default(),
        };
        let serialized = toml::to_string(&cfg).expect("serialize");
        assert!(
            serialized.contains("skip_tls_verify = true"),
            "skip_tls_verify should be serialized when true"
        );
    }

    #[test]
    fn capable_model_round_trips_and_skips_none() {
        // Hand-written (or server-persisted) rank parses.
        let toml_str = r#"
            type = "openai"
            model = "GLM-5.2"
            base_url = ""
            context_window = 200000
            capable_model = 1
        "#;
        let cfg: ProviderConfig = toml::from_str(toml_str).expect("parse");
        assert_eq!(cfg.capable_model, Some(1));
        // Round-trips on save, and `None` is not emitted (existing configs stay clean).
        let s = toml::to_string(&cfg).expect("serialize");
        assert!(s.contains("capable_model = 1"), "set rank must serialize");
        let none_cfg = ProviderConfig {
            capable_model: None,
            pricing: None,
            ..cfg
        };
        let s2 = toml::to_string(&none_cfg).expect("serialize");
        assert!(!s2.contains("capable_model"), "None must not be serialized");
    }

    #[test]
    fn reasoning_model_round_trips_and_detects() {
        let toml_str = r#"
            type = "openai"
            model = "grok-4.6"
            reasoning_model = true
        "#;
        let cfg: ProviderConfig = toml::from_str(toml_str).expect("parse");
        assert_eq!(cfg.reasoning_model, Some(true));
        assert!(cfg.is_reasoning_model());

        // Test alias is_reasoning_model
        let toml_alias = r#"
            type = "openai"
            model = "some-custom-model"
            is_reasoning_model = true
        "#;
        let cfg_alias: ProviderConfig = toml::from_str(toml_alias).expect("parse alias");
        assert_eq!(cfg_alias.reasoning_model, Some(true));
        assert!(cfg_alias.is_reasoning_model());

        // Test alias thinking_model
        let toml_alias2 = r#"
            account = "acc"
            model = "some-custom-model"
            thinking_model = false
        "#;
        let m_alias: ModelProfileConfig = toml::from_str(toml_alias2).expect("parse model profile");
        assert_eq!(m_alias.reasoning_model, Some(false));

        // Auto-detection for grok and deepseek-v4 without explicit flag
        assert!(resolve_is_reasoning_model(
            None,
            "grok-4.6",
            "https://api.x.ai/v1"
        ));
        assert!(resolve_is_reasoning_model(
            None,
            "grok-4.5",
            "https://api.x.ai/v1"
        ));
        assert!(resolve_is_reasoning_model(
            None,
            "deepseek-chat",
            "https://api.deepseek.com/v1"
        ));
        assert!(resolve_is_reasoning_model(
            None,
            "deepseek-v4-flash",
            "https://api.deepseek.com/v1"
        ));
        assert!(resolve_is_reasoning_model(
            None,
            "kimi-k2.5",
            "https://api.moonshot.cn/v1"
        ));
        assert!(resolve_is_reasoning_model(
            None,
            "gemini-2.5-flash",
            "https://generativelanguage.googleapis.com/v1beta"
        ));
        assert!(resolve_is_reasoning_model(None, "gemini-3-pro", ""));
        assert!(resolve_is_reasoning_model(None, "gemini-3.8-flash", ""));
        assert!(resolve_is_reasoning_model(None, "gemini-4-pro", ""));
        assert!(!resolve_is_reasoning_model(None, "gemini-2.0-flash", ""));
        assert!(!resolve_is_reasoning_model(None, "gemini-1.5-pro", ""));
        assert!(!resolve_is_reasoning_model(
            None,
            "gpt-4o",
            "https://api.openai.com/v1"
        ));
        assert!(!resolve_is_reasoning_model(
            None,
            "glm-5.1",
            "https://open.bigmodel.cn/v1"
        ));

        // Explicit override wins over name heuristic
        assert!(!resolve_is_reasoning_model(Some(false), "grok-4.6", ""));
        assert!(resolve_is_reasoning_model(Some(true), "gpt-4o", ""));
    }

    #[test]
    fn multimodal_input_flags_round_trip_with_aliases() {
        let profile: ModelProfileConfig = toml::from_str(
            r#"
            account = "google"
            model = "gemini-2.5-pro"
            video_input = true
            audio_input = false
            supports_rich_media = true
            "#,
        )
        .expect("parse multimodal profile");
        assert_eq!(profile.supports_video, Some(true));
        assert_eq!(profile.supports_audio, Some(false));
        assert_eq!(profile.supports_rich_media, Some(true));
        let rendered = toml::to_string(&profile).expect("serialize");
        assert!(rendered.contains("video_input = true"));
        assert!(rendered.contains("audio_input = false"));
        assert!(rendered.contains("rich_media_input = true"));
    }

    #[test]
    fn gemini_major_version_reads_3_plus_and_2_5() {
        assert_eq!(gemini_major_version("gemini-2.5-flash"), Some(2));
        assert_eq!(gemini_major_version("gemini-live-2.5-flash"), Some(2));
        assert_eq!(gemini_major_version("gemini-3"), Some(3));
        assert_eq!(gemini_major_version("gemini-live-3.0-flash"), Some(3));
        assert_eq!(gemini_major_version("gemini-3.8-flash"), Some(3));
        assert_eq!(gemini_major_version("models/gemini-4-pro"), Some(4));
        assert_eq!(gemini_major_version("gemini-exp-1206"), None);
        assert!(gemini_defaults_thinking("gemini-3.8-flash"));
        assert!(gemini_defaults_thinking("gemini-4-pro"));
        assert!(gemini_uses_thinking_level("gemini-4-pro"));
        assert!(!gemini_uses_thinking_level("gemini-2.5-flash"));
        assert!(gemini_uses_thinking_level("gemini-exp-1206"));
        assert!(gemini_uses_thinking_level(
            "openkodo/deepseek-v4.1-flash-1017"
        ));
        assert!(!gemini_defaults_thinking("gemini-2.0-flash"));
    }

    #[test]
    fn any_grok_model_gets_four_thinking_gears() {
        for name in ["grok-4.6", "grok-4.5", "x-ai/grok-4", "GROK-beta"] {
            assert_eq!(default_reasoning_levels_for(name), full_reasoning_levels());
            assert_eq!(default_reasoning_effort_for(name).as_deref(), Some("high"));
        }
        let cfg = ProviderConfig {
            provider_type: "responses".into(),
            api_key: None,
            model: "grok-4.6".into(),
            base_url: None,
            system_prompt: None,
            user_agent: None,
            context_window: 128000,
            max_tokens: None,
            thinking_type: None,
            thinking_keep: None,
            reasoning_history: None,
            reasoning_effort: None,
            reasoning_levels: None,
            thinking_enabled: None,
            thinking_budget: None,
            skip_tls_verify: false,
            ephemeral: false,
            capable_model: None,
            pricing: None,
            supports_vision: None,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: None,
            compat: Default::default(),
        };
        assert_eq!(cfg.effective_reasoning_levels(), full_reasoning_levels());
    }

    #[test]
    fn test_expand_env_vars() {
        std::env::set_var("TEST_ENV_VAR_1", "secret_key_value");
        std::env::set_var("TEST_ENV_VAR_2", "secondary_value");

        assert_eq!(expand_env_vars("$TEST_ENV_VAR_1"), "secret_key_value");
        assert_eq!(expand_env_vars("${TEST_ENV_VAR_1}"), "secret_key_value");
        assert_eq!(
            expand_env_vars("prefix_${TEST_ENV_VAR_1}_suffix"),
            "prefix_secret_key_value_suffix"
        );
        assert_eq!(
            expand_env_vars("${NON_EXISTENT_VAR:-fallback_value}"),
            "fallback_value"
        );
        assert_eq!(
            expand_env_vars("${TEST_ENV_VAR_1:-fallback_value}"),
            "secret_key_value"
        );
        assert_eq!(expand_env_vars("plain_literal_key"), "plain_literal_key");
    }

    #[test]
    fn test_resolved_api_key_env_expansion() {
        std::env::set_var("TEST_API_KEY_ENV", "sk-from-env-var");

        let cfg = ProviderConfig {
            provider_type: "openai".into(),
            api_key: Some("$TEST_API_KEY_ENV".into()),
            model: "gpt-4o".into(),
            base_url: None,
            system_prompt: None,
            user_agent: None,
            context_window: 128000,
            max_tokens: None,
            thinking_type: None,
            thinking_keep: None,
            reasoning_history: None,
            reasoning_effort: None,
            reasoning_levels: None,
            thinking_enabled: None,
            thinking_budget: None,
            skip_tls_verify: false,
            ephemeral: false,
            capable_model: None,
            pricing: None,
            supports_vision: None,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: None,
            compat: Default::default(),
        };

        assert_eq!(cfg.resolved_api_key(), Some("sk-from-env-var".to_string()));
    }

    #[test]
    fn test_resolved_api_key_direct_env_name() {
        std::env::set_var("MY_CUSTOM_KEY_NAME", "sk-custom-123");

        let cfg = ProviderConfig {
            provider_type: "openai".into(),
            api_key: Some("MY_CUSTOM_KEY_NAME".into()),
            model: "gpt-4o".into(),
            base_url: None,
            system_prompt: None,
            user_agent: None,
            context_window: 128000,
            max_tokens: None,
            thinking_type: None,
            thinking_keep: None,
            reasoning_history: None,
            reasoning_effort: None,
            reasoning_levels: None,
            thinking_enabled: None,
            thinking_budget: None,
            skip_tls_verify: false,
            ephemeral: false,
            capable_model: None,
            pricing: None,
            supports_vision: None,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: None,
            compat: Default::default(),
        };

        assert_eq!(cfg.resolved_api_key(), Some("sk-custom-123".to_string()));
    }

    #[test]
    fn test_resolved_api_key_fallback_to_standard_env() {
        std::env::set_var("OPENAI_API_KEY", "sk-openai-std");

        let cfg = ProviderConfig {
            provider_type: "openai".into(),
            api_key: None,
            model: "gpt-4o".into(),
            base_url: None,
            system_prompt: None,
            user_agent: None,
            context_window: 128000,
            max_tokens: None,
            thinking_type: None,
            thinking_keep: None,
            reasoning_history: None,
            reasoning_effort: None,
            reasoning_levels: None,
            thinking_enabled: None,
            thinking_budget: None,
            skip_tls_verify: false,
            ephemeral: false,
            capable_model: None,
            pricing: None,
            supports_vision: None,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: None,
            compat: Default::default(),
        };

        assert_eq!(cfg.resolved_api_key(), Some("sk-openai-std".to_string()));
    }

    #[test]
    fn compat_options_round_trip_with_pricing_and_aliases_in_toml() {
        let toml_str = r#"
            type = "openai"
            model = "custom-model"
            base_url = "https://proxy.example/v1"
            supports_vision = true
            supports_video = true
            supports_audio = false
            supports_rich_media = true
            is_reasoning_model = true
            coalesce_system = false
            supports_strict_mode = false
            send_sampling_params = false
            stream_usage = false
            max_tokens_field = "max_completion_tokens"
            auth_mode = "bearer"
            tool_schema_sanitizer = "gemini"
            reasoning_require_assistant_field = true
            full_url = true

            [extra_headers]
            X-Custom = "abc"
            HTTP-Referer = "https://jeikcode.dev"

            [extra_body]
            service_tier = "auto"

            [pricing]
            input_per_million = 1.5
            output_per_million = 6.0
        "#;
        let cfg: ProviderConfig = toml::from_str(toml_str).expect("parse compat toml");
        assert_eq!(cfg.supports_vision, Some(true));
        assert_eq!(cfg.reasoning_model, Some(true));
        assert_eq!(cfg.compat.coalesce_system, Some(false));
        assert_eq!(cfg.compat.supports_strict_mode, Some(false));
        assert_eq!(cfg.compat.send_sampling_params, Some(false));
        assert_eq!(cfg.compat.stream_usage, Some(false));
        assert_eq!(
            cfg.compat.max_tokens_field.as_deref(),
            Some("max_completion_tokens")
        );
        assert_eq!(cfg.compat.auth_mode.as_deref(), Some("bearer"));
        assert_eq!(cfg.compat.tool_schema_sanitizer.as_deref(), Some("gemini"));
        assert_eq!(
            cfg.compat
                .extra_headers
                .as_ref()
                .and_then(|h| h.get("X-Custom"))
                .map(String::as_str),
            Some("abc")
        );
        assert_eq!(
            cfg.compat
                .extra_body
                .as_ref()
                .and_then(|b| b.get("service_tier"))
                .and_then(|v| v.as_str()),
            Some("auto")
        );
        assert!(cfg.pricing.is_some());

        // 确保序列化回 TOML 不会触发 value-after-table 错误，且能完整反序列化回来。
        let serialized = toml::to_string(&cfg).expect("serialize compat + pricing toml");
        assert!(serialized.contains("video_input = true"));
        assert!(serialized.contains("audio_input = false"));
        assert!(serialized.contains("rich_media_input = true"));
        assert!(serialized.contains("full_url = true"));
        assert!(serialized.contains("reasoning_require_assistant_field = true"));
        let reparsed: ProviderConfig = toml::from_str(&serialized).expect("reparse");
        assert_eq!(reparsed.compat, cfg.compat);
        assert_eq!(reparsed.pricing, cfg.pricing);
        assert_eq!(reparsed.supports_vision, Some(true));
        assert_eq!(reparsed.supports_video, Some(true));
        assert_eq!(reparsed.supports_audio, Some(false));
        assert_eq!(reparsed.supports_rich_media, Some(true));
        assert_eq!(reparsed.reasoning_model, Some(true));
    }

    #[test]
    fn compat_options_merge_prefers_model_and_merges_maps() {
        let mut acc = ProviderCompatOptions {
            auth_mode: Some("bearer".into()),
            stream_usage: Some(false),
            reasoning_require_assistant_field: Some(false),
            extra_headers: Some(BTreeMap::from([
                ("X-Shared".into(), "from-account".into()),
                ("X-Acc".into(), "1".into()),
            ])),
            extra_body: Some(serde_json::json!({"a": 1, "b": "acc"})),
            ..Default::default()
        };
        let model = ProviderCompatOptions {
            stream_usage: Some(true),
            max_tokens_field: Some("max_completion_tokens".into()),
            reasoning_require_assistant_field: Some(true),
            extra_headers: Some(BTreeMap::from([
                ("X-Shared".into(), "from-model".into()),
                ("X-Model".into(), "2".into()),
            ])),
            extra_body: Some(serde_json::json!({"b": "model", "c": true})),
            ..Default::default()
        };
        let merged = acc.merged_with(&model);
        assert_eq!(merged.auth_mode.as_deref(), Some("bearer"));
        assert_eq!(merged.stream_usage, Some(true));
        assert_eq!(
            merged.max_tokens_field.as_deref(),
            Some("max_completion_tokens")
        );
        assert_eq!(merged.reasoning_require_assistant_field, Some(true));
        let headers = merged.extra_headers.as_ref().unwrap();
        assert_eq!(
            headers.get("X-Shared").map(String::as_str),
            Some("from-model")
        );
        assert_eq!(headers.get("X-Acc").map(String::as_str), Some("1"));
        assert_eq!(headers.get("X-Model").map(String::as_str), Some("2"));
        assert_eq!(
            merged.extra_body,
            Some(serde_json::json!({"a": 1, "b": "model", "c": true}))
        );
        acc.extra_headers = None;
        assert_eq!(
            acc.merged_with(&ProviderCompatOptions::default())
                .extra_headers,
            None
        );
    }

    #[test]
    fn protocol_helpers_accept_new_and_case_insensitive_aliases() {
        assert!(!resolve_supports_vision(None, "chat-completions", "gpt-4o"));
        assert!(!resolve_supports_vision(None, "CHAT", "gpt-4o"));
        assert!(!resolve_supports_vision(
            None,
            "ANTHROPIC-COMPATIBLE",
            "claude-4"
        ));
        assert!(!resolve_supports_vision(
            None,
            "Responses-Compatible",
            "gpt-5"
        ));
        assert!(resolve_supports_vision(None, "GEMINI", "custom-model"));

        assert_eq!(default_context_window_for("GEMINI"), 1_048_576);
        assert_eq!(default_context_window_for("Gemini-Compatible"), 1_048_576);
        assert_eq!(default_context_window_for("chat-completions"), 128_000);
        assert_eq!(default_context_window_for("custom-provider"), 128_000);
    }
}
