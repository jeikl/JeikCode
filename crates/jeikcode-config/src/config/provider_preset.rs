//! Compiled, read-only provider presets.
//!
//! A preset carries stable per-vendor connection + auth defaults so the
//! `/provider` flow can offer "pick a vendor, add a key" instead of asking for
//! low-level fields. Presets are NOT persistence owners: a provider *account*
//! (see [`super::provider`]) references a preset by `id`, and every preset field
//! remains overridable by that account. Model recommendation / discovery data is
//! deliberately kept out of this module (it lives in the future model catalog);
//! presets hold only stable connection metadata.
//!
//! The registry is curated, not exhaustive. An unknown vendor id resolves to the
//! generic OpenAI-compatible preset via [`preset_or_compatible`], so a custom
//! endpoint is always reachable without waiting for a release.

/// Wire protocol a preset speaks. Maps 1:1 to the `type = "..."` string that
/// `provider_factory` dispatches on (`ProviderConfig.provider_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderType {
    OpenAi,
    Anthropic,
    Ollama,
    Responses,
    Gemini,
}

impl ProviderType {
    /// The wire `type` string used by the provider factory and runtime DTOs.
    pub fn wire(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Ollama => "ollama",
            Self::Responses => "responses",
            Self::Gemini => "gemini",
        }
    }

    /// 新配置默认落盘的协议标识。
    pub fn config_protocol(self) -> &'static str {
        match self {
            Self::OpenAi => "chat-completions",
            Self::Responses => "responses",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Ollama => "ollama",
        }
    }

    /// 不区分大小写解析协议类型与历史别名。
    pub fn from_alias(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "chat-completions"
            | "chat"
            | "chat_completions"
            | "chatcompletions"
            | "openai-chat"
            | "openai-chat-completions"
            | "openai"
            | "openai-compatible"
            | "openai-compat"
            | "openai_compat"
            | "openai_compatible"
            | "completions" => Some(Self::OpenAi),
            "responses"
            | "responses-compatible"
            | "responses_compatible"
            | "responses-compat"
            | "openai-responses"
            | "openai_responses" => Some(Self::Responses),
            "anthropic"
            | "anthropic-compatible"
            | "anthropic_compatible"
            | "anthropic-compat"
            | "anthropic-messages"
            | "claude" => Some(Self::Anthropic),
            "gemini"
            | "gemini-compatible"
            | "gemini_compatible"
            | "gemini-compat"
            | "google-gemini"
            | "google_gemini"
            | "gemini-generatecontent" => Some(Self::Gemini),
            "ollama" => Some(Self::Ollama),
            _ => None,
        }
    }
}

/// 将请求或配置中的协议字段规范化为新配置标准写法；内置厂商预设（如 `deepseek`、`openai`、`ollama`）保持原样。
pub fn canonical_protocol_for_persistence(raw: &str) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "chat-completions"
        | "chat"
        | "chat_completions"
        | "chatcompletions"
        | "openai-chat"
        | "openai-chat-completions"
        | "openai-compatible"
        | "openai-compat"
        | "openai_compat"
        | "openai_compatible"
        | "completions" => "chat-completions".to_string(),
        "responses"
        | "responses-compatible"
        | "responses_compatible"
        | "responses-compat"
        | "openai-responses"
        | "openai_responses" => "responses".to_string(),
        "anthropic"
        | "anthropic-compatible"
        | "anthropic_compatible"
        | "anthropic-compat"
        | "anthropic-messages" => "anthropic".to_string(),
        "gemini"
        | "gemini-compatible"
        | "gemini_compatible"
        | "gemini-compat"
        | "gemini-generatecontent" => "gemini".to_string(),
        _ => trimmed.to_string(),
    }
}

fn split_last_path_segment(base_url: &str) -> Option<&str> {
    let path_part = base_url
        .trim()
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    let after_scheme = match path_part.split_once("://") {
        Some((_, rest)) => rest,
        None => path_part,
    };
    after_scheme.rsplit_once('/').map(|(_, seg)| seg)
}

fn is_api_version_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix('v') else {
        return false;
    };
    let bytes = rest.as_bytes();
    let mut i = 0;
    let digit_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == digit_start {
        return false;
    }
    while i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let sub_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == sub_start {
            return false;
        }
    }
    if i == bytes.len() {
        return true;
    }
    let mut tail = &rest[i..];
    if let Some(stripped) = tail.strip_prefix('-').or_else(|| tail.strip_prefix('_')) {
        tail = stripped;
    }
    ["alpha", "beta", "preview", "rc"].iter().any(|tag| {
        tail.strip_prefix(tag)
            .is_some_and(|after_tag| after_tag.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// 判断 URL 末段路径是否为 API 版本号（如 `v1`、`v2`、`v3`、`v1beta`、`v1alpha`）。
/// 仅校验主机名之后的真实路径末段，避免将 `https://v2.example.com` 这类域名误判为版本后缀。
pub fn ends_with_api_version(base_url: &str) -> bool {
    split_last_path_segment(base_url).is_some_and(is_api_version_segment)
}

/// 为 Gemini 协议规范化 `base_url`：
/// - 空白输入返回空串；
/// - 已包含 query/fragment、`/models/` 或 `:streamGenerateContent` / `:generateContent` 时原样保留；
/// - 末段路径为 `/v1` 时自动替换为 `/v1beta`（如 `http://127.0.0.1:3425/v1` -> `http://127.0.0.1:3425/v1beta`）；
/// - 末段路径已包含其他 API 版本号（如 `/v1beta`、`/v1alpha`、`/v2`、`/v3`）时原样保留并仅去尾部斜杠；
/// - 仅填写主机名或无版本号路径前缀时自动补齐 `/v1beta`（如 `http://127.0.0.1:3425` -> `http://127.0.0.1:3425/v1beta`）。
pub fn normalize_gemini_base_url(base_url: &str) -> String {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains("/models/")
        || trimmed.contains(":streamGenerateContent")
        || trimmed.contains(":generateContent")
    {
        return trimmed.to_string();
    }
    let no_trailing = trimmed.trim_end_matches('/');
    if no_trailing.is_empty() {
        return String::new();
    }
    if let Some(segment) = split_last_path_segment(no_trailing) {
        if segment.eq_ignore_ascii_case("v1") {
            return format!("{}/v1beta", &no_trailing[..no_trailing.len() - 3]);
        }
        if is_api_version_segment(segment) {
            return no_trailing.to_string();
        }
    }
    format!("{no_trailing}/v1beta")
}

/// 根据协议与 `base_url` 构造上游模型目录 `/models` 请求地址（兼容 `/v2`、`/v3`、`/v1alpha` 等自定义版本后缀）。
pub fn models_endpoint(protocol: &str, base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    match ProviderType::from_alias(protocol) {
        Some(ProviderType::Ollama) => {
            let origin = base
                .strip_suffix("/v1")
                .unwrap_or(base)
                .trim_end_matches('/');
            format!("{origin}/api/tags")
        }
        Some(ProviderType::Gemini) => {
            if ends_with_api_version(base) {
                format!("{base}/models")
            } else {
                format!("{base}/v1beta/models")
            }
        }
        _ => {
            if ends_with_api_version(base) {
                format!("{base}/models")
            } else {
                format!("{base}/v1/models")
            }
        }
    }
}

/// How an account authenticates against a preset. `OAuth` is reserved for future
/// adapters (e.g. GitHub Copilot, deferred); no current preset uses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthKind {
    ApiKey,
    OAuth,
    None,
}

/// Where a preset's selectable model list comes from. This is only a hint for the
/// wizard/discovery layer; the actual model data is populated elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelSource {
    Embedded,
    DiscoveryApi,
    Manual,
}

/// A compiled vendor preset. All fields are `'static` — presets live in the
/// binary and are never mutated or persisted.
#[derive(Debug, Clone, Copy)]
pub struct ProviderPreset {
    pub id: &'static str,
    pub display_name: &'static str,
    pub provider_type: ProviderType,
    pub default_base_url: Option<&'static str>,
    pub auth_kind: AuthKind,
    pub api_key_env: Option<&'static str>,
    pub model_source: ModelSource,
}

/// Generic OpenAI-compatible custom endpoint, and the fallback for unknown ids.
pub const OPENAI_COMPATIBLE: ProviderPreset = ProviderPreset {
    id: "openai-compatible",
    display_name: "OpenAI-compatible endpoint",
    provider_type: ProviderType::OpenAi,
    default_base_url: None,
    auth_kind: AuthKind::ApiKey,
    api_key_env: None,
    model_source: ModelSource::Manual,
};

/// Generic Anthropic-compatible custom endpoint.
pub const ANTHROPIC_COMPATIBLE: ProviderPreset = ProviderPreset {
    id: "anthropic-compatible",
    display_name: "Anthropic-compatible endpoint",
    provider_type: ProviderType::Anthropic,
    default_base_url: None,
    auth_kind: AuthKind::ApiKey,
    api_key_env: None,
    model_source: ModelSource::Manual,
};

/// Generic OpenAI Responses API custom endpoint (`POST /v1/responses`).
pub const RESPONSES_COMPATIBLE: ProviderPreset = ProviderPreset {
    id: "responses-compatible",
    display_name: "OpenAI Responses endpoint",
    provider_type: ProviderType::Responses,
    default_base_url: None,
    auth_kind: AuthKind::ApiKey,
    api_key_env: None,
    model_source: ModelSource::Manual,
};

/// Official Google Gemini `generateContent` / `streamGenerateContent`.
pub const GEMINI: ProviderPreset = ProviderPreset {
    id: "gemini",
    display_name: "Google Gemini",
    provider_type: ProviderType::Gemini,
    default_base_url: Some("https://generativelanguage.googleapis.com/v1beta"),
    auth_kind: AuthKind::ApiKey,
    api_key_env: Some("GEMINI_API_KEY"),
    model_source: ModelSource::DiscoveryApi,
};

/// Generic Gemini-compatible custom endpoint (`:streamGenerateContent`).
pub const GEMINI_COMPATIBLE: ProviderPreset = ProviderPreset {
    id: "gemini-compatible",
    display_name: "Gemini generateContent endpoint",
    provider_type: ProviderType::Gemini,
    default_base_url: None,
    auth_kind: AuthKind::ApiKey,
    api_key_env: None,
    model_source: ModelSource::Manual,
};

/// The curated preset registry, in display order. Curated, not exhaustive —
/// every field is overridable by the referencing account, and an unlisted
/// vendor falls back to [`OPENAI_COMPATIBLE`]. Default base URLs are best-effort
/// vendor defaults and may be overridden per account.
pub const PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        id: "aliyun",
        display_name: "Alibaba Cloud Model Studio (DashScope)",
        provider_type: ProviderType::OpenAi,
        default_base_url: Some("https://dashscope.aliyuncs.com/compatible-mode/v1"),
        auth_kind: AuthKind::ApiKey,
        api_key_env: Some("DASHSCOPE_API_KEY"),
        model_source: ModelSource::Manual,
    },
    ProviderPreset {
        id: "volcengine",
        display_name: "Volcengine Ark (火山引擎)",
        provider_type: ProviderType::OpenAi,
        default_base_url: Some("https://ark.cn-beijing.volces.com/api/v3"),
        auth_kind: AuthKind::ApiKey,
        api_key_env: Some("ARK_API_KEY"),
        model_source: ModelSource::Manual,
    },
    ProviderPreset {
        id: "xiaomi-mimo",
        display_name: "Xiaomi MiMo",
        provider_type: ProviderType::OpenAi,
        default_base_url: None,
        auth_kind: AuthKind::ApiKey,
        api_key_env: None,
        model_source: ModelSource::Manual,
    },
    ProviderPreset {
        id: "deepseek",
        display_name: "DeepSeek",
        provider_type: ProviderType::OpenAi,
        default_base_url: Some("https://api.deepseek.com/v1"),
        auth_kind: AuthKind::ApiKey,
        api_key_env: Some("DEEPSEEK_API_KEY"),
        model_source: ModelSource::DiscoveryApi,
    },
    ProviderPreset {
        id: "zhipu",
        display_name: "Zhipu AI (智谱)",
        provider_type: ProviderType::OpenAi,
        default_base_url: Some("https://open.bigmodel.cn/api/paas/v4"),
        auth_kind: AuthKind::ApiKey,
        api_key_env: Some("ZHIPUAI_API_KEY"),
        model_source: ModelSource::Manual,
    },
    ProviderPreset {
        id: "moonshot",
        display_name: "Moonshot",
        provider_type: ProviderType::OpenAi,
        default_base_url: Some("https://api.moonshot.cn/v1"),
        auth_kind: AuthKind::ApiKey,
        api_key_env: Some("MOONSHOT_API_KEY"),
        model_source: ModelSource::DiscoveryApi,
    },
    ProviderPreset {
        id: "minimax",
        display_name: "MiniMax",
        provider_type: ProviderType::OpenAi,
        default_base_url: Some("https://api.minimaxi.com/v1"),
        auth_kind: AuthKind::ApiKey,
        api_key_env: Some("MINIMAX_API_KEY"),
        model_source: ModelSource::Manual,
    },
    ProviderPreset {
        id: "siliconflow",
        display_name: "SiliconFlow",
        provider_type: ProviderType::OpenAi,
        default_base_url: Some("https://api.siliconflow.cn/v1"),
        auth_kind: AuthKind::ApiKey,
        api_key_env: Some("SILICONFLOW_API_KEY"),
        model_source: ModelSource::DiscoveryApi,
    },
    ProviderPreset {
        id: "openrouter",
        display_name: "OpenRouter",
        provider_type: ProviderType::OpenAi,
        default_base_url: Some("https://openrouter.ai/api/v1"),
        auth_kind: AuthKind::ApiKey,
        api_key_env: Some("OPENROUTER_API_KEY"),
        model_source: ModelSource::DiscoveryApi,
    },
    ProviderPreset {
        id: "taotoken",
        display_name: "TaoToken",
        provider_type: ProviderType::OpenAi,
        default_base_url: Some("https://taotoken.net/api/v1"),
        auth_kind: AuthKind::ApiKey,
        api_key_env: None,
        model_source: ModelSource::Manual,
    },
    ProviderPreset {
        id: "openai",
        display_name: "OpenAI",
        provider_type: ProviderType::OpenAi,
        default_base_url: Some("https://api.openai.com/v1"),
        auth_kind: AuthKind::ApiKey,
        api_key_env: Some("OPENAI_API_KEY"),
        model_source: ModelSource::DiscoveryApi,
    },
    ProviderPreset {
        id: "anthropic",
        display_name: "Anthropic (Claude)",
        provider_type: ProviderType::Anthropic,
        default_base_url: Some("https://api.anthropic.com"),
        auth_kind: AuthKind::ApiKey,
        api_key_env: Some("ANTHROPIC_API_KEY"),
        model_source: ModelSource::Manual,
    },
    GEMINI,
    ProviderPreset {
        id: "ollama",
        display_name: "Ollama",
        provider_type: ProviderType::Ollama,
        default_base_url: Some("http://localhost:11434"),
        auth_kind: AuthKind::None,
        api_key_env: None,
        model_source: ModelSource::DiscoveryApi,
    },
    OPENAI_COMPATIBLE,
    ANTHROPIC_COMPATIBLE,
    RESPONSES_COMPATIBLE,
    GEMINI_COMPATIBLE,
];

/// Exact lookup of a preset by its `id`.
pub fn preset(id: &str) -> Option<&'static ProviderPreset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// Map UI / wire aliases onto a curated preset id before lookup.
///
/// WebUI protocol options use short wire names (`responses`, `claude`); the
/// registry keys custom endpoints as `*-compatible`. Without this alias step,
/// `preset_or_compatible("responses")` would fall through to OpenAI Chat and
/// silently ignore a Responses selection.
pub fn canonical_preset_id(id: &str) -> &str {
    match id.trim().to_ascii_lowercase().as_str() {
        "chat-completions"
        | "chat"
        | "chat_completions"
        | "chatcompletions"
        | "openai-chat"
        | "openai-chat-completions"
        | "openai-compat"
        | "openai_compat"
        | "openai_compatible"
        | "completions" => "openai-compatible",
        "responses"
        | "openai-responses"
        | "openai_responses"
        | "responses_compatible"
        | "responses-compat" => "responses-compatible",
        "claude" => "anthropic",
        "anthropic-compat" | "anthropic_compatible" | "anthropic-messages" => {
            "anthropic-compatible"
        }
        "google-gemini" | "google_gemini" => "gemini",
        "gemini-compat" | "gemini_compatible" | "gemini-generatecontent" => "gemini-compatible",
        _ => id.trim(),
    }
}

/// Resolve a preset by id, falling back to the generic OpenAI-compatible preset
/// for unknown ids (custom endpoints / unrecognised vendors always resolve).
pub fn preset_or_compatible(id: &str) -> &'static ProviderPreset {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return &OPENAI_COMPATIBLE;
    }
    let canonical = canonical_preset_id(trimmed);
    if let Some(p) = preset(canonical) {
        return p;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(p) = PRESETS.iter().find(|p| p.id.eq_ignore_ascii_case(&lower)) {
        return p;
    }
    &OPENAI_COMPATIBLE
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// The curated vendor set (14 vendors + 4 generic compatible presets) must
    /// all be present and resolvable by id.
    #[test]
    fn registry_covers_the_curated_vendors() {
        assert!(
            PRESETS.len() >= 18,
            "expected the curated vendor set (>=18), got {}",
            PRESETS.len()
        );
        for id in [
            "aliyun",
            "volcengine",
            "xiaomi-mimo",
            "deepseek",
            "zhipu",
            "moonshot",
            "minimax",
            "siliconflow",
            "openrouter",
            "taotoken",
            "openai",
            "anthropic",
            "gemini",
            "ollama",
            "openai-compatible",
            "anthropic-compatible",
            "responses-compatible",
            "gemini-compatible",
        ] {
            assert!(preset(id).is_some(), "missing preset: {id}");
        }
    }

    #[test]
    fn preset_ids_are_unique() {
        let mut seen = HashSet::new();
        for p in PRESETS {
            assert!(seen.insert(p.id), "duplicate preset id: {}", p.id);
        }
    }

    #[test]
    fn taotoken_uses_its_openai_compatible_endpoint() {
        let taotoken = preset("taotoken").expect("taotoken preset");
        assert_eq!(taotoken.display_name, "TaoToken");
        assert_eq!(taotoken.provider_type, ProviderType::OpenAi);
        assert_eq!(
            taotoken.default_base_url,
            Some("https://taotoken.net/api/v1")
        );
        assert_eq!(taotoken.auth_kind, AuthKind::ApiKey);
        assert_eq!(taotoken.model_source, ModelSource::Manual);
    }

    #[test]
    fn every_preset_has_required_stable_fields() {
        for p in PRESETS {
            assert!(!p.id.is_empty(), "empty id");
            assert!(
                !p.display_name.is_empty(),
                "empty display_name for {}",
                p.id
            );
            // Concrete hosted vendors ship a default base_url. The generic
            // `*-compatible` presets and open-weights models without a fixed
            // public endpoint (Xiaomi MiMo) legitimately leave it unset.
            let endpoint_optional = matches!(
                p.id,
                "openai-compatible"
                    | "anthropic-compatible"
                    | "responses-compatible"
                    | "gemini-compatible"
                    | "xiaomi-mimo"
            );
            if !endpoint_optional {
                assert!(
                    p.default_base_url.is_some(),
                    "{} must ship a default base_url",
                    p.id
                );
            }
            // Ollama is keyless local; every hosted vendor here uses an API key
            // (OAuth presets are deferred with GitHub Copilot).
            match p.provider_type {
                ProviderType::Ollama => assert_eq!(p.auth_kind, AuthKind::None, "{}", p.id),
                _ => assert_eq!(p.auth_kind, AuthKind::ApiKey, "{}", p.id),
            }
        }
    }

    #[test]
    fn lookup_by_id_returns_the_matching_preset() {
        let ds = preset("deepseek").expect("deepseek preset");
        assert_eq!(ds.provider_type, ProviderType::OpenAi);
        assert_eq!(ds.provider_type.wire(), "openai");
        assert!(
            ds.default_base_url.unwrap().contains("deepseek"),
            "deepseek base_url looks wrong: {:?}",
            ds.default_base_url
        );
        let an = preset("anthropic").expect("anthropic preset");
        assert_eq!(an.provider_type.wire(), "anthropic");
        let gm = preset("gemini").expect("gemini preset");
        assert_eq!(gm.provider_type, ProviderType::Gemini);
        assert_eq!(gm.provider_type.wire(), "gemini");
        assert_eq!(
            gm.default_base_url,
            Some("https://generativelanguage.googleapis.com/v1beta")
        );
    }

    #[test]
    fn unknown_id_falls_back_to_openai_compatible() {
        let p = preset_or_compatible("some-unlisted-vendor");
        assert_eq!(p.id, "openai-compatible");
        assert_eq!(p.provider_type, ProviderType::OpenAi);
        assert!(p.default_base_url.is_none());
        // A known id resolves to itself, not the fallback.
        assert_eq!(preset_or_compatible("deepseek").id, "deepseek");
    }

    #[test]
    fn wire_aliases_resolve_to_compatible_presets() {
        let responses = preset_or_compatible("responses");
        assert_eq!(responses.id, "responses-compatible");
        assert_eq!(responses.provider_type, ProviderType::Responses);
        assert_eq!(responses.provider_type.wire(), "responses");

        assert_eq!(
            preset_or_compatible("openai-responses").id,
            "responses-compatible"
        );
        assert_eq!(preset_or_compatible("claude").id, "anthropic");
        assert_eq!(preset_or_compatible("google-gemini").id, "gemini");
    }

    #[test]
    fn protocol_aliases_are_case_insensitive_and_persist_canonical_names() {
        assert_eq!(ProviderType::OpenAi.config_protocol(), "chat-completions");
        assert_eq!(ProviderType::Responses.config_protocol(), "responses");
        assert_eq!(ProviderType::Anthropic.config_protocol(), "anthropic");
        assert_eq!(ProviderType::Gemini.config_protocol(), "gemini");

        for alias in [
            "chat-completions",
            "CHAT-COMPLETIONS",
            "chat",
            "Chat",
            "openai",
            "OpenAI-Compatible",
            "openai-compat",
        ] {
            assert_eq!(
                ProviderType::from_alias(alias),
                Some(ProviderType::OpenAi),
                "alias={alias}"
            );
            assert_eq!(
                preset_or_compatible(alias).provider_type,
                ProviderType::OpenAi,
                "preset alias={alias}"
            );
        }

        for alias in [
            "responses",
            "RESPONSES",
            "responses-compatible",
            "OpenAI-Responses",
        ] {
            assert_eq!(
                ProviderType::from_alias(alias),
                Some(ProviderType::Responses),
                "alias={alias}"
            );
        }

        for alias in ["anthropic", "Anthropic", "anthropic-compatible", "CLAUDE"] {
            assert_eq!(
                ProviderType::from_alias(alias),
                Some(ProviderType::Anthropic),
                "alias={alias}"
            );
        }

        for alias in ["gemini", "GEMINI", "gemini-compatible", "Google-Gemini"] {
            assert_eq!(
                ProviderType::from_alias(alias),
                Some(ProviderType::Gemini),
                "alias={alias}"
            );
        }

        assert_eq!(
            ProviderType::from_alias("OLLAMA"),
            Some(ProviderType::Ollama)
        );
        assert_eq!(
            canonical_protocol_for_persistence("CHAT"),
            "chat-completions"
        );
        assert_eq!(
            canonical_protocol_for_persistence("OpenAI-Compatible"),
            "chat-completions"
        );
        assert_eq!(
            canonical_protocol_for_persistence("Responses-Compatible"),
            "responses"
        );
        assert_eq!(
            canonical_protocol_for_persistence("ANTHROPIC-COMPATIBLE"),
            "anthropic"
        );
        assert_eq!(
            canonical_protocol_for_persistence("Gemini-Compatible"),
            "gemini"
        );
        // 内置厂商预设保持原名，避免丢失默认端点与环境变量映射。
        assert_eq!(canonical_protocol_for_persistence("deepseek"), "deepseek");
        assert_eq!(canonical_protocol_for_persistence("openai"), "openai");
    }

    #[test]
    fn normalize_gemini_base_url_replaces_v1_and_completes_host_only() {
        assert_eq!(normalize_gemini_base_url(""), "");
        assert_eq!(normalize_gemini_base_url("   "), "");
        assert_eq!(
            normalize_gemini_base_url("http://127.0.0.1:3425/v1"),
            "http://127.0.0.1:3425/v1beta"
        );
        assert_eq!(
            normalize_gemini_base_url("http://127.0.0.1:3425/v1/"),
            "http://127.0.0.1:3425/v1beta"
        );
        assert_eq!(
            normalize_gemini_base_url("http://127.0.0.1:3425"),
            "http://127.0.0.1:3425/v1beta"
        );
        assert_eq!(
            normalize_gemini_base_url("http://127.0.0.1:3425/"),
            "http://127.0.0.1:3425/v1beta"
        );
        assert_eq!(
            normalize_gemini_base_url("https://proxy.example.com/custom"),
            "https://proxy.example.com/custom/v1beta"
        );
        assert_eq!(
            normalize_gemini_base_url("https://generativelanguage.googleapis.com/v1beta/"),
            "https://generativelanguage.googleapis.com/v1beta"
        );
        // 自定义 API 版本号（如 /v3、/v2、/v1alpha、/v10）原样保留，不追加 /v1beta 也不替换为 /v1beta
        assert_eq!(
            normalize_gemini_base_url("http://127.0.0.1:3425/v3"),
            "http://127.0.0.1:3425/v3"
        );
        assert_eq!(
            normalize_gemini_base_url("http://127.0.0.1:3425/v3/"),
            "http://127.0.0.1:3425/v3"
        );
        assert_eq!(
            normalize_gemini_base_url("https://generativelanguage.googleapis.com/v1alpha"),
            "https://generativelanguage.googleapis.com/v1alpha"
        );
        assert_eq!(
            normalize_gemini_base_url("http://localhost:8080/v10"),
            "http://localhost:8080/v10"
        );
        // 域名开头含 v2/v3（无路径段）或非版本号路径（如 /v2ray）仍正常补齐 /v1beta
        assert_eq!(
            normalize_gemini_base_url("https://v2.example.com"),
            "https://v2.example.com/v1beta"
        );
        assert_eq!(
            normalize_gemini_base_url("https://proxy.example.com/v2ray"),
            "https://proxy.example.com/v2ray/v1beta"
        );
    }

    #[test]
    fn models_endpoint_preserves_custom_version_suffixes() {
        assert_eq!(
            models_endpoint("gemini", "http://127.0.0.1:3425/v3"),
            "http://127.0.0.1:3425/v3/models"
        );
        assert_eq!(
            models_endpoint("gemini", "http://127.0.0.1:3425"),
            "http://127.0.0.1:3425/v1beta/models"
        );
        assert_eq!(
            models_endpoint(
                "chat-completions",
                "https://ark.cn-beijing.volces.com/api/v3"
            ),
            "https://ark.cn-beijing.volces.com/api/v3/models"
        );
        assert_eq!(
            models_endpoint("anthropic", "https://gateway.example/anthropic/v3"),
            "https://gateway.example/anthropic/v3/models"
        );
        assert_eq!(
            models_endpoint("openai", "https://v2.example.com"),
            "https://v2.example.com/v1/models"
        );
    }
}
