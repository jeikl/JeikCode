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
    Responses,
    Gemini,
}

impl ProviderType {
    /// The wire `type` string used by the provider factory and runtime DTOs.
    pub fn wire(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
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
            _ => None,
        }
    }
}

/// 判断协议名是否为已移除的 Ollama 协议（不区分大小写）。
pub fn is_removed_ollama_protocol(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "ollama" | "ollama-compatible" | "ollama_compatible" | "ollama-compat"
    )
}

/// 校验协议名是否有效：若命中已移除的 Ollama 协议则显式返回错误。
pub fn validate_supported_protocol(raw: &str) -> Result<(), &'static str> {
    if is_removed_ollama_protocol(raw) {
        Err("The ollama protocol has been removed; please switch to chat-completions, responses, anthropic, or gemini (e.g. OpenAI-compatible /v1).")
    } else {
        Ok(())
    }
}

/// 将请求或配置中的协议字段规范化为新配置标准写法；内置厂商预设（如 `deepseek`、`openai`）保持原样。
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

const MAX_MODELS_CANDIDATES: usize = 20;

fn push_unique_candidate(out: &mut Vec<String>, candidate: String) {
    if out.len() < MAX_MODELS_CANDIDATES && !out.iter().any(|existing| existing == &candidate) {
        out.push(candidate);
    }
}

/// 从 `scheme://authority/a/b/c` 按路径深度从深到浅拆出前缀序列，直到根域名 `scheme://authority`。
fn url_ancestor_prefixes(clean_base: &str) -> Vec<String> {
    let Some((scheme, rest)) = clean_base.split_once("://") else {
        return vec![clean_base.to_string()];
    };
    let Some((authority, raw_path)) = rest.split_once('/') else {
        return vec![clean_base.to_string()];
    };
    let origin = format!("{scheme}://{authority}");
    let segments: Vec<&str> = raw_path.split('/').filter(|seg| !seg.is_empty()).collect();
    let mut out = Vec::with_capacity(segments.len() + 1);
    for len in (1..=segments.len()).rev() {
        out.push(format!("{origin}/{}", segments[..len].join("/")));
    }
    out.push(origin);
    out
}

fn authority_lower(clean_base: &str) -> String {
    let after_scheme = clean_base
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(clean_base);
    after_scheme
        .split('/')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// 根据协议与 `base_url` 生成去重后的多候选 `/models` 探测端点列表。
///
/// 常见厂商把 Anthropic/Coding 等兼容入口挂在子路径下（如 `https://api.deepseek.com/anthropic`、
/// `https://coding.dashscope.aliyuncs.com/apps/anthropic`、`https://ark.cn-beijing.volces.com/api/coding`），
/// 而模型目录通常挂在根域名或相邻路径（`/models`、`/v1/models`、`/api/v3/models`、`/compatible-mode/v1/models`）。
/// 返回列表首位始终保留最贴合配置协议的规范端点（与 [`models_endpoint`] 一致），随后逐级回落探测。
pub fn models_endpoint_candidates(protocol: &str, base_url: &str) -> Vec<String> {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let (raw_path, qf_suffix) = match trimmed.find(['?', '#']) {
        Some(idx) => (&trimmed[..idx], &trimmed[idx..]),
        None => (trimmed, ""),
    };
    let clean_base = raw_path.trim_end_matches('/');
    if clean_base.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let is_gemini = matches!(
        ProviderType::from_alias(protocol),
        Some(ProviderType::Gemini)
    );
    let already_models =
        split_last_path_segment(clean_base).is_some_and(|seg| seg.eq_ignore_ascii_case("models"));

    let effective_base = if already_models {
        push_unique_candidate(&mut out, format!("{clean_base}{qf_suffix}"));
        let prefix = clean_base
            .rsplit_once('/')
            .map(|(head, _)| head)
            .unwrap_or("");
        if prefix.is_empty() || prefix.ends_with(":/") {
            clean_base
        } else {
            prefix
        }
    } else {
        push_unique_candidate(
            &mut out,
            format!("{}{qf_suffix}", models_endpoint(protocol, clean_base)),
        );
        clean_base
    };

    let ancestors = url_ancestor_prefixes(effective_base);
    let Some(origin) = ancestors.last().cloned() else {
        return out;
    };

    // 1. 当前 base（effective_base）的直接候选（支持根路径 `/models` 及常见版本）。
    if !ends_with_api_version(effective_base) {
        push_unique_candidate(&mut out, format!("{effective_base}/models{qf_suffix}"));
        push_unique_candidate(&mut out, format!("{effective_base}/v1/models{qf_suffix}"));
        if effective_base.ends_with("/api") {
            push_unique_candidate(&mut out, format!("{effective_base}/v3/models{qf_suffix}"));
        }
    }

    // 2. 逐级剥离子路径至域名根目录，覆盖 `/anthropic`、`/apps/anthropic`、`/api/coding` 等路由挂载。
    for ancestor in ancestors.iter().skip(1) {
        if split_last_path_segment(ancestor).is_some_and(|seg| seg.eq_ignore_ascii_case("models")) {
            push_unique_candidate(&mut out, format!("{ancestor}{qf_suffix}"));
            continue;
        }
        if ends_with_api_version(ancestor) {
            push_unique_candidate(&mut out, format!("{ancestor}/models{qf_suffix}"));
            continue;
        }
        push_unique_candidate(&mut out, format!("{ancestor}/models{qf_suffix}"));
        push_unique_candidate(&mut out, format!("{ancestor}/v1/models{qf_suffix}"));
        if ancestor.ends_with("/api") {
            push_unique_candidate(&mut out, format!("{ancestor}/v3/models{qf_suffix}"));
        }
    }

    // 3. 特定云平台常用目录路径（仅在域名命中时追加，避免对无关域名发额外探测）。
    let host = authority_lower(clean_base);
    if host.contains("aliyuncs") || host.contains("dashscope") || host.contains("qianwen") {
        push_unique_candidate(
            &mut out,
            format!("{origin}/compatible-mode/v1/models{qf_suffix}"),
        );
        push_unique_candidate(&mut out, format!("{origin}/api/v1/models{qf_suffix}"));
    }
    if host.contains("volces") || host.contains("volcengine") {
        push_unique_candidate(&mut out, format!("{origin}/api/v3/models{qf_suffix}"));
        push_unique_candidate(&mut out, format!("{origin}/api/v1/models{qf_suffix}"));
    }

    // 4. 跨协议兜底（Gemini `/v1beta/models` 与 `/v1alpha/models`）。
    push_unique_candidate(
        &mut out,
        format!("{effective_base}/v1beta/models{qf_suffix}"),
    );
    if origin != effective_base {
        push_unique_candidate(&mut out, format!("{origin}/v1beta/models{qf_suffix}"));
    }
    if is_gemini {
        push_unique_candidate(
            &mut out,
            format!("{effective_base}/v1alpha/models{qf_suffix}"),
        );
        if origin != effective_base {
            push_unique_candidate(&mut out, format!("{origin}/v1alpha/models{qf_suffix}"));
        }
    }

    out
}

fn normalize_listed_model_id(id: &str) -> String {
    id.strip_prefix("models/").unwrap_or(id).to_string()
}

fn extract_ids_from_array(arr: &[serde_json::Value], out: &mut Vec<String>) {
    for item in arr {
        let id = item
            .get("id")
            .and_then(|x| x.as_str())
            .or_else(|| item.get("name").and_then(|x| x.as_str()))
            .or_else(|| item.get("model").and_then(|x| x.as_str()))
            .or_else(|| item.as_str());
        if let Some(id) = id.filter(|s| !s.is_empty()) {
            out.push(normalize_listed_model_id(id));
        }
    }
}

/// 解析各协议/网关返回的上游模型目录 JSON（OpenAI/Anthropic `{data:[...]}`, Gemini `{models:[...]}`, 或顶层数组）。
pub fn parse_upstream_model_ids(body: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    if let Some(arr) = value.get("data").and_then(|d| d.as_array()) {
        extract_ids_from_array(arr, &mut ids);
    }
    if ids.is_empty() {
        if let Some(arr) = value.get("models").and_then(|d| d.as_array()) {
            extract_ids_from_array(arr, &mut ids);
        }
    }
    if ids.is_empty() {
        if let Some(arr) = value.as_array() {
            extract_ids_from_array(arr, &mut ids);
        }
    }
    ids.sort();
    ids.dedup();
    ids
}

/// 判断 200 响应是否为「合法但列表为空」的模型目录 JSON，避免把 HTML/文本兜底页误判为空目录。
pub fn is_empty_model_catalog_json(body: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return false;
    };
    value.get("data").and_then(|d| d.as_array()).is_some()
        || value.get("models").and_then(|d| d.as_array()).is_some()
        || value.as_array().is_some()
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

    /// The curated vendor set (13 vendors + 4 generic compatible presets) must
    /// all be present and resolvable by id.
    #[test]
    fn registry_covers_the_curated_vendors() {
        assert!(
            PRESETS.len() >= 17,
            "expected the curated vendor set (>=17), got {}",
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
            "openai-compatible",
            "anthropic-compatible",
            "responses-compatible",
            "gemini-compatible",
        ] {
            assert!(preset(id).is_some(), "missing preset: {id}");
        }
        assert!(preset("ollama").is_none());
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
            // Every curated and compatible vendor uses an API key (OAuth presets are deferred).
            assert_eq!(p.auth_kind, AuthKind::ApiKey, "{}", p.id);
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

        assert_eq!(ProviderType::from_alias("OLLAMA"), None);
        assert!(validate_supported_protocol("ollama").is_err());
        assert!(validate_supported_protocol("OLLAMA").is_err());
        assert!(validate_supported_protocol("chat-completions").is_ok());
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

    #[test]
    fn models_endpoint_candidates_cover_subpaths_and_vendor_roots() {
        let deepseek =
            models_endpoint_candidates("anthropic", "https://api.deepseek.com/anthropic/");
        assert_eq!(deepseek[0], "https://api.deepseek.com/anthropic/v1/models");
        assert!(deepseek.contains(&"https://api.deepseek.com/anthropic/models".to_string()));
        assert!(deepseek.contains(&"https://api.deepseek.com/models".to_string()));
        assert!(deepseek.contains(&"https://api.deepseek.com/v1/models".to_string()));

        let dashscope = models_endpoint_candidates(
            "anthropic",
            "https://coding.dashscope.aliyuncs.com/apps/anthropic",
        );
        assert!(dashscope.contains(
            &"https://coding.dashscope.aliyuncs.com/compatible-mode/v1/models".to_string()
        ));
        assert!(dashscope.contains(&"https://coding.dashscope.aliyuncs.com/v1/models".to_string()));

        let ark =
            models_endpoint_candidates("anthropic", "https://ark.cn-beijing.volces.com/api/coding");
        assert!(ark.contains(&"https://ark.cn-beijing.volces.com/api/v3/models".to_string()));
        assert!(ark.contains(&"https://ark.cn-beijing.volces.com/v1/models".to_string()));

        let opencode_go = models_endpoint_candidates("openai", "https://opencode.ai/zen/go");
        assert_eq!(opencode_go[0], "https://opencode.ai/zen/go/v1/models");
        assert!(opencode_go.contains(&"https://opencode.ai/zen/go/models".to_string()));

        let gemini =
            models_endpoint_candidates("gemini", "https://generativelanguage.googleapis.com");
        assert_eq!(
            gemini[0],
            "https://generativelanguage.googleapis.com/v1beta/models"
        );
        assert!(gemini.contains(&"https://generativelanguage.googleapis.com/models".to_string()));
    }

    #[test]
    fn parse_upstream_model_ids_supports_common_shapes() {
        assert_eq!(
            parse_upstream_model_ids(
                r#"{"object":"list","data":[{"id":"deepseek-flash"},{"id":"deepseek-v4-pro"}]}"#
            ),
            vec!["deepseek-flash".to_string(), "deepseek-v4-pro".to_string()]
        );
        assert_eq!(
            parse_upstream_model_ids(
                r#"{"models":[{"name":"models/gemini-2.5-flash"},{"id":"gemini-2.5-pro"}]}"#
            ),
            vec!["gemini-2.5-flash".to_string(), "gemini-2.5-pro".to_string()]
        );
        assert_eq!(
            parse_upstream_model_ids(r#"["mimo-v2-pro",{"id":"mimo-v2-flash"}]"#),
            vec!["mimo-v2-flash".to_string(), "mimo-v2-pro".to_string()]
        );
        assert!(is_empty_model_catalog_json(
            r#"{"object":"list","data":[]}"#
        ));
        assert!(!is_empty_model_catalog_json(
            "<html><body>404</body></html>"
        ));
    }
}
