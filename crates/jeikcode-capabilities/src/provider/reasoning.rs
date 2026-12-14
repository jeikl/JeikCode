//! `reasoning_content` round-trip POLICY for OpenAI-compatible providers.
//!
//! The kernel STORES reasoning losslessly on `Message.reasoning`; THIS module decides
//! the per-model *wire* behaviour — whether the prior turn's reasoning is echoed back
//! on the next request. (Mechanism lives in L0; policy lives here in L1.)
//!
//! Whether a model echoes prior-turn `reasoning_content` back on the next request:
//!
//! ```text
//! deepseek* / deepseek.com
//!                        Echoes `reasoning_content` on assistant tool-call turns under
//!                        [`ReasoningPolicy::Include`] (an empty string is rejected by
//!                        thinking endpoints, so [`REASONING_PLACEHOLDER`] is sent when
//!                        no reasoning was captured).
//! Moonshot / Kimi / MiMo / Grok
//!                        Requires/expects `reasoning_content` on assistant tool-call turns.
//! GLM / everything else  Safe default: do not echo (`ReasoningPolicy::Exclude`); explicit
//!                        `reasoning_history = "include" | "exclude"` always wins.
//! ```
//!
//! There is NO opaque signature on this path — reasoning is plain text — so the flat
//! kernel `reasoning: Option<String>` is fully sufficient (see its FUTURE doc note for
//! the signed-provider extension).

/// Placeholder echoed when a model REQUIRES `reasoning_content` on a historical
/// assistant message but none was captured (resumed/compacted history, or a turn
/// produced by a non-thinking model). DeepSeek-V4 rejects an *empty* `reasoning_content`
/// on tool-call messages, so a non-empty placeholder is mandatory under [`ReasoningPolicy::Include`].
///
/// It is a single NON-PROSE sentinel (`·`), not an English sentence: at high context a
/// history full of an English placeholder *sentence* led DeepSeek-V4-Flash to MIMIC it and
/// emit it as its only assistant text, stalling the turn. A bare middle-dot satisfies the
/// non-empty requirement without giving the model prose to echo (ported from core 54c9e4bb).
pub const REASONING_PLACEHOLDER: &str = "·";

/// Whether a model echoes prior-turn `reasoning_content` back on the next request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReasoningPolicy {
    /// Echo `reasoning_content` on assistant messages (placeholder if missing).
    Include,
    /// Never echo `reasoning_content`.
    Exclude,
}

impl ReasoningPolicy {
    /// Parse the user-facing `reasoning_history` config value into an explicit
    /// override. `None`/empty ⇒ `Ok(None)` (caller falls back to [`derive`]);
    /// `"include"`/`"exclude"` (case/space-insensitive) ⇒ the matching policy; any
    /// other value is a typo and fails fast — mirrors `jeikcode-core`'s load-time
    /// validation so a bad config errors the same way on either engine.
    ///
    /// [`derive`]: ReasoningPolicy::derive
    pub fn from_config(value: Option<&str>) -> Result<Option<Self>, String> {
        match value.map(|s| s.trim().to_ascii_lowercase()) {
            None => Ok(None),
            Some(s) if s.is_empty() => Ok(None),
            Some(s) if s == "include" => Ok(Some(ReasoningPolicy::Include)),
            Some(s) if s == "exclude" => Ok(Some(ReasoningPolicy::Exclude)),
            Some(other) => Err(format!(
                "invalid `reasoning_history` value {other:?} — expected \"include\" or \
                 \"exclude\" (unset = auto-detect)"
            )),
        }
    }

    /// Resolve policy given optional explicit `reasoning_model` bool, optional `reasoning_history` string, model and base_url.
    ///
    /// Turning on the reasoning switch (`reasoning_model: true`) does NOT mean history
    /// must be echoed (e.g. DeepSeek-R1 strictly forbids it and 400s if sent).
    /// Explicit `reasoning_history` always takes highest precedence.
    pub fn resolve(
        reasoning_model: Option<bool>,
        reasoning_history: Option<&str>,
        model: &str,
        base_url: &str,
    ) -> Result<Self, String> {
        // 1. Explicit `reasoning_history` override ("include" | "exclude") always wins.
        if let Some(parsed) = Self::from_config(reasoning_history)? {
            return Ok(parsed);
        }
        // 2. If the user explicitly disabled reasoning (reasoning_model = false), never echo.
        if reasoning_model == Some(false) {
            return Ok(ReasoningPolicy::Exclude);
        }
        // 3. When reasoning_model is Some(true) or None (unset), defer to derive(model, base_url).
        // A reasoning model does not automatically echo history unless its wire protocol specifies it.
        Ok(Self::derive(model, base_url))
    }

    /// Resolve the effective policy for a provider protocol.
    ///
    /// This is the single fallback used when neither the session request table
    /// nor the model config specifies `reasoning_history`. Explicit values are
    /// parsed first; protocol defaults then mirror each adapter's constructor.
    pub fn resolve_for_protocol(
        provider_type: &str,
        reasoning_model: Option<bool>,
        thinking_enabled: Option<bool>,
        reasoning_history: Option<&str>,
        model: &str,
        base_url: &str,
    ) -> Result<Self, String> {
        if let Some(policy) = Self::from_config(reasoning_history)? {
            return Ok(policy);
        }
        if reasoning_model == Some(false) {
            return Ok(ReasoningPolicy::Exclude);
        }
        match jeikcode_config::config::provider_preset::ProviderType::from_alias(provider_type) {
            Some(
                jeikcode_config::config::provider_preset::ProviderType::Responses
                | jeikcode_config::config::provider_preset::ProviderType::Gemini,
            ) => Ok(ReasoningPolicy::Include),
            Some(jeikcode_config::config::provider_preset::ProviderType::Anthropic)
                if thinking_enabled == Some(true) || reasoning_model == Some(true) =>
            {
                Ok(ReasoningPolicy::Include)
            }
            _ => Ok(Self::derive(model, base_url)),
        }
    }

    /// Derive the default policy from the model name + base URL (some vendors are only
    /// identifiable by host, e.g. Moonshot/MiMo/DeepSeek gateways). An explicit
    /// [`OpenAiCompatConfig::reasoning_policy`](super::OpenAiCompatConfig) override takes
    /// precedence over this. Aligned with OpenCode's unified DeepSeek handling.
    pub fn derive(model: &str, base_url: &str) -> Self {
        let m = model.to_ascii_lowercase();
        let u = base_url.to_ascii_lowercase();
        if m.contains("deepseek") || u.contains("deepseek.com") || m.contains("grok") {
            ReasoningPolicy::Include
        } else if m.starts_with("kimi-")
            || m.starts_with("moonshot")
            || m.starts_with("mimo-")
            || u.contains("moonshot")
            || u.contains("kimi")
            || u.contains("xiaomimimo")
            || u.contains("mimo")
        {
            // Moonshot/Kimi/MiMo: require reasoning_content on every assistant tool_call.
            ReasoningPolicy::Include
        } else {
            // GLM / vanilla OpenAI-compat: safe default: do not echo.
            ReasoningPolicy::Exclude
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_resolution_matches_adapter_defaults_and_parses_explicit_values() {
        assert_eq!(
            ReasoningPolicy::resolve_for_protocol("gemini", None, None, None, "gemini-3-pro", "")
                .unwrap(),
            ReasoningPolicy::Include
        );
        assert_eq!(
            ReasoningPolicy::resolve_for_protocol("responses", None, None, None, "gpt-5", "")
                .unwrap(),
            ReasoningPolicy::Include
        );
        assert_eq!(
            ReasoningPolicy::resolve_for_protocol(
                "anthropic",
                Some(true),
                None,
                None,
                "claude",
                ""
            )
            .unwrap(),
            ReasoningPolicy::Include
        );
        assert_eq!(
            ReasoningPolicy::resolve_for_protocol(
                "anthropic",
                None,
                None,
                Some(" Exclude "),
                "claude",
                ""
            )
            .unwrap(),
            ReasoningPolicy::Exclude
        );
        assert_eq!(
            ReasoningPolicy::resolve_for_protocol("openai", None, None, None, "deepseek-v4", "")
                .unwrap(),
            ReasoningPolicy::Include
        );
    }

    #[test]
    fn deepseek_v4_and_grok_include() {
        assert_eq!(
            ReasoningPolicy::derive("deepseek-v4-flash", ""),
            ReasoningPolicy::Include
        );
        assert_eq!(
            ReasoningPolicy::derive("DeepSeek-V4", ""),
            ReasoningPolicy::Include
        );
        // Current official Flash ID (V4.1) — must follow the same echo policy.
        assert_eq!(
            ReasoningPolicy::derive("deepseek-flash", ""),
            ReasoningPolicy::Include
        );
        assert_eq!(
            ReasoningPolicy::derive("grok-4.6", "https://api.x.ai/v1"),
            ReasoningPolicy::Include
        );
        assert_eq!(
            ReasoningPolicy::derive("grok-4.5", "https://gateway.example/v1"),
            ReasoningPolicy::Include
        );
        assert_eq!(
            ReasoningPolicy::derive("gemini-2.5-flash", ""),
            ReasoningPolicy::Exclude
        );
        assert_eq!(
            ReasoningPolicy::derive("gemini-3-pro", ""),
            ReasoningPolicy::Exclude
        );
        assert_eq!(
            ReasoningPolicy::derive("gemini-3.8-flash", ""),
            ReasoningPolicy::Exclude
        );
        assert_eq!(
            ReasoningPolicy::derive("gemini-4-pro", ""),
            ReasoningPolicy::Exclude
        );
        assert_eq!(
            ReasoningPolicy::derive("gemini-2.0-flash", ""),
            ReasoningPolicy::Exclude
        );
    }

    #[test]
    fn deepseek_all_variants_include_and_exclude_override_works() {
        assert_eq!(
            ReasoningPolicy::derive("deepseek-chat", ""),
            ReasoningPolicy::Include
        );
        assert_eq!(
            ReasoningPolicy::derive("deepseek-v4-flash", ""),
            ReasoningPolicy::Include
        );
        assert_eq!(
            ReasoningPolicy::derive("custom-alias", "https://api.deepseek.com/v1"),
            ReasoningPolicy::Include
        );
        assert_eq!(
            ReasoningPolicy::resolve(Some(true), Some("exclude"), "deepseek-chat", ""),
            Ok(ReasoningPolicy::Exclude)
        );
    }

    #[test]
    fn moonshot_kimi_mimo_include() {
        assert_eq!(
            ReasoningPolicy::derive("kimi-k2", ""),
            ReasoningPolicy::Include
        );
        assert_eq!(
            ReasoningPolicy::derive("moonshot-v1-8k", ""),
            ReasoningPolicy::Include
        );
        // MiMo by MODEL NAME (reuses DeepSeek-V4 thinking protocol) — even on a generic
        // gateway URL that doesn't contain "mimo".
        assert_eq!(
            ReasoningPolicy::derive("mimo-v2.5-pro", "https://generic-gateway.example/v1"),
            ReasoningPolicy::Include
        );
        // identifiable only by host:
        assert_eq!(
            ReasoningPolicy::derive("some-model", "https://api.moonshot.cn/v1"),
            ReasoningPolicy::Include
        );
        assert_eq!(
            ReasoningPolicy::derive("some-model", "https://api-inference.xiaomimimo.com/v1"),
            ReasoningPolicy::Include
        );
    }

    #[test]
    fn from_config_parses_override_or_errors() {
        assert_eq!(ReasoningPolicy::from_config(None), Ok(None));
        assert_eq!(ReasoningPolicy::from_config(Some("")), Ok(None));
        assert_eq!(ReasoningPolicy::from_config(Some("  ")), Ok(None));
        assert_eq!(
            ReasoningPolicy::from_config(Some("include")),
            Ok(Some(ReasoningPolicy::Include))
        );
        assert_eq!(
            ReasoningPolicy::from_config(Some(" Exclude ")),
            Ok(Some(ReasoningPolicy::Exclude))
        );
        assert!(ReasoningPolicy::from_config(Some("sometimes")).is_err());
    }

    #[test]
    fn resolve_prioritizes_config_then_reasoning_model_then_derive() {
        // Explicit reasoning_history override wins even if reasoning_model is Some(true)
        assert_eq!(
            ReasoningPolicy::resolve(Some(true), Some("exclude"), "deepseek-chat", ""),
            Ok(ReasoningPolicy::Exclude)
        );
        // Explicit reasoning_history = "include" wins even if reasoning_model is Some(false)
        assert_eq!(
            ReasoningPolicy::resolve(Some(false), Some("include"), "grok-4.6", ""),
            Ok(ReasoningPolicy::Include)
        );
        // Explicit reasoning_history = "exclude" suppresses even DeepSeek/Grok endpoints.
        assert_eq!(
            ReasoningPolicy::resolve(Some(true), Some("exclude"), "grok-4.6", ""),
            Ok(ReasoningPolicy::Exclude)
        );
        // For DeepSeek/Grok, derive yields Include when reasoning_history is unset.
        assert_eq!(
            ReasoningPolicy::resolve(Some(true), None, "deepseek-v4-flash", ""),
            Ok(ReasoningPolicy::Include)
        );
        assert_eq!(
            ReasoningPolicy::resolve(Some(true), None, "deepseek-chat", ""),
            Ok(ReasoningPolicy::Include)
        );
        // Explicit reasoning_model = Some(false) forces Exclude when reasoning_history is None
        assert_eq!(
            ReasoningPolicy::resolve(Some(false), None, "grok-4.6", ""),
            Ok(ReasoningPolicy::Exclude)
        );
        // Fallback to derive
        assert_eq!(
            ReasoningPolicy::resolve(None, None, "grok-4.6", ""),
            Ok(ReasoningPolicy::Include)
        );
        assert_eq!(
            ReasoningPolicy::resolve(None, None, "gpt-4o", ""),
            Ok(ReasoningPolicy::Exclude)
        );
    }

    #[test]
    fn glm_and_default_exclude() {
        assert_eq!(
            ReasoningPolicy::derive("glm-5.1", "https://open.bigmodel.cn/api/paas/v4"),
            ReasoningPolicy::Exclude
        );
        assert_eq!(
            ReasoningPolicy::derive("gpt-4o", "https://api.openai.com/v1"),
            ReasoningPolicy::Exclude
        );
        assert_eq!(ReasoningPolicy::derive("", ""), ReasoningPolicy::Exclude);
    }
}
