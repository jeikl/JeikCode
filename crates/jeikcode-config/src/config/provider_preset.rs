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

use serde::Serialize;

/// One model row from an upstream `/models` catalog.
///
/// Capability fields stay optional: an absent field means the vendor did not
/// say, which is different from an explicit `false` or empty modality list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct UpstreamModel {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_modalities: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_modalities: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_levels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_model: Option<bool>,
    /// Upstream-declared routes such as `/v1/messages` or `/v1/responses`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_endpoints: Option<Vec<String>>,
    /// Whether this endpoint is the recommended route for the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_endpoint: Option<bool>,
}

/// Wire protocol a preset speaks. Maps 1:1 to the `type = "..."` string that
/// `provider_factory` dispatches on (`ProviderConfig.provider_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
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

fn positive_u32(value: &serde_json::Value) -> Option<u32> {
    let n = value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .or_else(|| {
            let n = value.as_f64()?;
            if !n.is_finite() || n.fract() != 0.0 || n <= 0.0 || n > u32::MAX as f64 {
                None
            } else {
                Some(n as u32)
            }
        })?;
    (n > 0).then_some(n)
}

fn string_array(value: &serde_json::Value) -> Option<Vec<String>> {
    value.as_array().map(|items| {
        items
            .iter()
            .filter_map(|item| item.as_str())
            .map(str::to_string)
            .collect()
    })
}

/// Normalize modality words used by the common catalog shapes. MIME values such
/// as `image/jpeg` and `application/pdf` are reduced to the kind the runtime
/// reasons about; unknown words are kept rather than discarded.
fn normalize_modalities(values: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        let lower = value.trim().to_ascii_lowercase();
        let kind = if lower == "application/pdf" {
            "pdf".to_string()
        } else if let Some((prefix, _)) = lower.split_once('/') {
            if matches!(prefix, "text" | "image" | "audio" | "video") {
                prefix.to_string()
            } else {
                lower
            }
        } else {
            lower
        };
        if !kind.is_empty() && !out.contains(&kind) {
            out.push(kind);
        }
    }
    out
}

fn modalities_from_object(value: &serde_json::Value) -> (Option<Vec<String>>, Option<Vec<String>>) {
    let Some(obj) = value.as_object() else {
        return (None, None);
    };
    let input = obj
        .get("input")
        .and_then(string_array)
        .or_else(|| obj.get("input_modalities").and_then(string_array))
        .map(|values| normalize_modalities(&values));
    let output = obj
        .get("output")
        .and_then(string_array)
        .or_else(|| obj.get("output_modalities").and_then(string_array))
        .map(|values| normalize_modalities(&values));
    (input, output)
}

fn modalities_from_row(item: &serde_json::Value) -> (Option<Vec<String>>, Option<Vec<String>>) {
    let mut input = None;
    let mut output = None;
    if let Some(modalities) = item.get("modalities") {
        if modalities.is_object() {
            (input, output) = modalities_from_object(modalities);
        } else if let Some(values) = string_array(modalities) {
            input = Some(normalize_modalities(&values));
        }
    }
    if input.is_none() {
        input = item
            .get("input_modalities")
            .and_then(string_array)
            .map(|values| normalize_modalities(&values));
    }
    if output.is_none() {
        output = item
            .get("output_modalities")
            .and_then(string_array)
            .map(|values| normalize_modalities(&values));
    }
    // OpenRouter nests the same words under `architecture`.
    if input.is_none() || output.is_none() {
        if let Some(architecture) = item.get("architecture") {
            let (nested_input, nested_output) = modalities_from_object(architecture);
            if input.is_none() {
                input = nested_input;
            }
            if output.is_none() {
                output = nested_output;
            }
        }
    }
    (input, output)
}

fn reasoning_levels_from_row(item: &serde_json::Value) -> Option<Vec<String>> {
    let raw = item
        .get("supported_reasoning_levels")
        .or_else(|| item.get("reasoning_levels"))
        .or_else(|| {
            item.get("reasoning_parameters")
                .and_then(|value| value.get("efforts"))
        });
    let Some(raw) = raw else {
        return None;
    };
    let mut levels = Vec::new();
    if let Some(values) = raw.as_array() {
        for value in values {
            let level = value
                .as_str()
                .or_else(|| value.get("effort").and_then(|effort| effort.as_str()));
            if let Some(level) = level {
                levels.push(level.to_string());
            }
        }
    }
    levels.retain(|level| !level.trim().is_empty());
    levels.sort();
    levels.dedup();
    Some(levels)
}

fn reasoning_from_row(item: &serde_json::Value, levels: &Option<Vec<String>>) -> Option<bool> {
    if let Some(value) = item.get("reasoning").and_then(|value| value.as_bool()) {
        return Some(value);
    }
    if levels.as_ref().is_some_and(|levels| !levels.is_empty()) {
        return Some(true);
    }
    let features = item.get("supported_features").and_then(string_array);
    if features.as_ref().is_some_and(|features| {
        features
            .iter()
            .any(|feature| feature.eq_ignore_ascii_case("reasoning"))
    }) {
        return Some(true);
    }
    if item.get("supports_thinking_type").is_some() {
        return Some(true);
    }
    None
}

fn upstream_model_from_value(item: &serde_json::Value) -> Option<UpstreamModel> {
    let id = item
        .get("id")
        .and_then(|value| value.as_str())
        .or_else(|| item.get("name").and_then(|value| value.as_str()))
        .or_else(|| item.get("model").and_then(|value| value.as_str()))
        .or_else(|| item.get("slug").and_then(|value| value.as_str()))
        .or_else(|| item.as_str())
        .map(normalize_listed_model_id)?;
    if id.is_empty() {
        return None;
    }
    let name = item
        .get("display_name")
        .and_then(|value| value.as_str())
        .or_else(|| item.get("label").and_then(|value| value.as_str()))
        .or_else(|| item.get("name").and_then(|value| value.as_str()))
        .filter(|name| *name != id)
        .map(str::to_string);
    let context_window = [
        "context_length",
        "context_window",
        "inputTokenLimit",
        "max_input_tokens",
        "max_context_window",
    ]
    .iter()
    .find_map(|key| item.get(*key).and_then(positive_u32));
    let max_output_tokens = [
        "max_output_tokens",
        "max_output_length",
        "max_completion_tokens",
        "outputTokenLimit",
        "max_tokens",
    ]
    .iter()
    .find_map(|key| item.get(*key).and_then(positive_u32))
    .or_else(|| {
        item.get("top_provider")
            .and_then(|provider| provider.get("max_completion_tokens"))
            .and_then(positive_u32)
    });
    let (input_modalities, output_modalities) = modalities_from_row(item);
    let reasoning_levels = reasoning_levels_from_row(item);
    let reasoning_model = reasoning_from_row(item, &reasoning_levels);
    let supported_endpoints = item
        .get("supported_endpoints")
        .and_then(|value| value.as_array())
        .map(|routes| {
            routes
                .iter()
                .filter_map(|route| route.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        })
        .filter(|routes| !routes.is_empty());
    Some(UpstreamModel {
        id,
        name,
        context_window,
        max_output_tokens,
        input_modalities,
        output_modalities,
        reasoning_levels,
        reasoning_model,
        supported_endpoints,
        recommended_endpoint: None,
    })
}

fn extract_upstream_models(arr: &[serde_json::Value], out: &mut Vec<UpstreamModel>) {
    for item in arr {
        if let Some(model) = upstream_model_from_value(item) {
            out.push(model);
        }
    }
}

/// Parse an upstream catalog into structured model rows. Supports the common
/// `{data:[...]}`, `{models:[...]}`, and top-level array envelopes.
pub fn parse_upstream_models(body: &str) -> Vec<UpstreamModel> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let mut models = Vec::new();
    if let Some(arr) = value.get("data").and_then(|data| data.as_array()) {
        extract_upstream_models(arr, &mut models);
    }
    if models.is_empty() {
        if let Some(arr) = value.get("models").and_then(|models| models.as_array()) {
            extract_upstream_models(arr, &mut models);
        }
    }
    if models.is_empty() {
        if let Some(arr) = value.as_array() {
            extract_upstream_models(arr, &mut models);
        }
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    let mut merged: Vec<UpstreamModel> = Vec::with_capacity(models.len());
    for model in models {
        if let Some(existing) = merged.last_mut().filter(|existing| existing.id == model.id) {
            if existing.name.is_none() {
                existing.name = model.name;
            }
            if existing.context_window.is_none() {
                existing.context_window = model.context_window;
            }
            if existing.max_output_tokens.is_none() {
                existing.max_output_tokens = model.max_output_tokens;
            }
            if existing.input_modalities.is_none() {
                existing.input_modalities = model.input_modalities;
            }
            if existing.output_modalities.is_none() {
                existing.output_modalities = model.output_modalities;
            }
            if existing.reasoning_levels.is_none() {
                existing.reasoning_levels = model.reasoning_levels;
            }
            if existing.reasoning_model.is_none() {
                existing.reasoning_model = model.reasoning_model;
            }
            if existing.supported_endpoints.is_none() {
                existing.supported_endpoints = model.supported_endpoints;
            }
        } else {
            merged.push(model);
        }
    }
    merged
}

/// Parse only model ids, preserving the historical helper contract.
pub fn parse_upstream_model_ids(body: &str) -> Vec<String> {
    parse_upstream_models(body)
        .into_iter()
        .map(|model| model.id)
        .collect()
}

fn valid_compact_date(tail: &str) -> bool {
    let (year, month, day) = match tail.len() {
        8 if tail.starts_with("20") => (&tail[..4], &tail[4..6], &tail[6..]),
        6 if tail.starts_with('2') => ("20", &tail[..2], &tail[2..]),
        _ => return false,
    };
    if !year.bytes().all(|byte| byte.is_ascii_digit())
        || !month.bytes().all(|byte| byte.is_ascii_digit())
        || !day.bytes().all(|byte| byte.is_ascii_digit())
    {
        return false;
    }
    let month = month.parse::<u32>().unwrap_or(0);
    let day = day.parse::<u32>().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// Normalize a model id for catalog matching without guessing which leading
/// word is a relay prefix. Prefix stripping is done only when the remainder is
/// a known catalog key.
pub fn normalize_model_id_for_catalog(id: &str) -> String {
    let mut normalized = id.trim().to_ascii_lowercase();
    if let Some((_, bare)) = normalized.rsplit_once('/') {
        normalized = bare.to_string();
    }
    normalized = normalized
        .chars()
        .map(|ch| {
            if ch.is_whitespace() || ch == '_' {
                '-'
            } else {
                ch
            }
        })
        .collect();
    while normalized.contains("--") {
        normalized = normalized.replace("--", "-");
    }
    normalized = normalized.trim_matches('-').to_string();

    let bytes = normalized.as_bytes();
    let mut dotted = Vec::with_capacity(bytes.len());
    for (i, byte) in bytes.iter().copied().enumerate() {
        if (byte == b'.' || byte == b'p')
            && i > 0
            && i + 1 < bytes.len()
            && bytes[i - 1].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
        {
            dotted.push(b'-');
        } else {
            dotted.push(byte);
        }
    }
    normalized = String::from_utf8_lossy(&dotted).into_owned();

    if let Some(open) = normalized.rfind('[') {
        if normalized.ends_with(']') {
            let mark = &normalized[open + 1..normalized.len() - 1];
            let number = mark
                .strip_suffix('k')
                .or_else(|| mark.strip_suffix('m'))
                .unwrap_or("");
            if !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) {
                normalized = normalized[..open].trim_end_matches('-').to_string();
            }
        }
    }

    if let Some(prefix) = normalized.strip_suffix(":free") {
        normalized = prefix.to_string();
    }
    for suffix in [
        ":batch",
        ":thinking",
        "-thinking",
        "-xhigh",
        "-medium",
        "-high",
        "-low",
        "-max",
        "-fast",
    ] {
        if let Some(prefix) = normalized.strip_suffix(suffix) {
            normalized = prefix.to_string();
            break;
        }
    }
    if normalized.ends_with(")") {
        if let Some(open) = normalized.rfind('(') {
            let variant = &normalized[open + 1..normalized.len() - 1];
            if matches!(
                variant.to_ascii_lowercase().as_str(),
                "high" | "max" | "medium" | "low" | "xhigh" | "thinking" | "fast"
            ) {
                normalized = normalized[..open].trim_end_matches('-').to_string();
            }
        }
    }

    if let Some((head, tail)) = normalized.rsplit_once('-') {
        if valid_compact_date(tail) {
            normalized = head.to_string();
        }
    }
    if let Some((head, tail)) = normalized.rsplit_once('@') {
        if valid_compact_date(tail) {
            normalized = head.to_string();
        }
    }
    normalized
}

/// Read a context window from a model name such as `qwen-3.8-27b-128k`.
pub fn context_window_from_model_name(id: &str) -> Option<u32> {
    let lower = id.trim().to_ascii_lowercase();
    let tail = lower
        .rsplit_once('-')
        .or_else(|| lower.rsplit_once('_'))
        .or_else(|| lower.rsplit_once(' '))
        .map(|(_, tail)| tail)?;
    let (number, multiplier) = match tail.strip_suffix('k') {
        Some(number) => (number, 1_000u32),
        None => (tail.strip_suffix('m')?, 1_000_000u32),
    };
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value = number.parse::<u32>().ok()?.checked_mul(multiplier)?;
    (value >= 2048).then_some(value)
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthKind {
    ApiKey,
    OAuth,
    None,
}

/// Where a preset's selectable model list comes from. This is only a hint for the
/// wizard/discovery layer; the actual model data is populated elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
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

/// Hidden compatibility metadata for provider ids written by older releases.
/// These entries are never exposed by the user-facing provider catalog. They
/// exist only so existing `[providers.*]` / `[provider_accounts.*]` files keep
/// their default endpoint, environment variable, and protocol behavior.
const LEGACY_PRESETS: &[ProviderPreset] = &[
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

/// User-visible provider presets. Vendor integrations are intentionally not
/// bundled here; only the generic custom provider is offered out of the box.
pub const PRESETS: &[ProviderPreset] = &[OPENAI_COMPATIBLE];

/// Exact lookup of a user-visible preset by its `id`.
pub fn preset(id: &str) -> Option<&'static ProviderPreset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// Resolve hidden metadata for a legacy provider id.
pub fn legacy_preset(id: &str) -> Option<&'static ProviderPreset> {
    LEGACY_PRESETS.iter().find(|p| p.id == id)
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
    if let Some(p) = LEGACY_PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(&lower))
    {
        return p;
    }
    if let Some(provider_type) = ProviderType::from_alias(trimmed) {
        return match provider_type {
            ProviderType::OpenAi => &OPENAI_COMPATIBLE,
            ProviderType::Responses => &RESPONSES_COMPATIBLE,
            ProviderType::Anthropic => &ANTHROPIC_COMPATIBLE,
            ProviderType::Gemini => &GEMINI_COMPATIBLE,
        };
    }
    &OPENAI_COMPATIBLE
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Only the generic custom provider is user-visible. Historical vendor
    /// metadata remains available exclusively through `legacy_preset`.
    #[test]
    fn registry_exposes_only_custom_provider() {
        assert_eq!(PRESETS.len(), 1);
        assert_eq!(PRESETS[0].id, "openai-compatible");
        for id in [
            "aliyun",
            "deepseek",
            "openrouter",
            "openai",
            "anthropic",
            "gemini",
        ] {
            assert!(preset(id).is_none(), "built-in vendor still visible: {id}");
            assert!(legacy_preset(id).is_some(), "legacy metadata missing: {id}");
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
    fn every_preset_has_required_stable_fields() {
        for p in PRESETS {
            assert!(!p.id.is_empty(), "empty id");
            assert!(
                !p.display_name.is_empty(),
                "empty display_name for {}",
                p.id
            );
            assert!(
                p.default_base_url.is_none(),
                "custom provider must not ship an endpoint"
            );
            assert_eq!(p.auth_kind, AuthKind::ApiKey, "{}", p.id);
        }
    }

    #[test]
    fn lookup_by_id_returns_the_matching_preset() {
        let custom = preset("openai-compatible").expect("custom preset");
        assert_eq!(custom.provider_type, ProviderType::OpenAi);
        assert!(custom.default_base_url.is_none());

        let ds = legacy_preset("deepseek").expect("legacy deepseek metadata");
        assert_eq!(ds.provider_type, ProviderType::OpenAi);
        assert!(ds.default_base_url.unwrap().contains("deepseek"));
        let gm = legacy_preset("gemini").expect("legacy gemini metadata");
        assert_eq!(gm.provider_type, ProviderType::Gemini);
    }

    #[test]
    fn unknown_id_falls_back_to_openai_compatible() {
        let p = preset_or_compatible("some-unlisted-vendor");
        assert_eq!(p.id, "openai-compatible");
        assert_eq!(p.provider_type, ProviderType::OpenAi);
        assert!(p.default_base_url.is_none());
        // Historical ids still resolve through the hidden compatibility table.
        assert_eq!(preset_or_compatible("deepseek").id, "deepseek");
    }

    #[test]
    fn wire_aliases_resolve_to_shared_protocol_catalog() {
        for alias in ["responses", "openai-responses", "responses-compatible"] {
            let protocol = crate::config::provider_catalog::resolve_protocol(alias)
                .expect("responses alias must resolve");
            assert_eq!(protocol.id, "responses");
            assert_eq!(protocol.provider_type, ProviderType::Responses);
            assert_eq!(protocol.provider_type.wire(), "responses");
        }
        assert_eq!(
            crate::config::provider_catalog::resolve_protocol("claude").map(|protocol| protocol.id),
            Some("anthropic")
        );
        assert_eq!(
            crate::config::provider_catalog::resolve_protocol("google-gemini")
                .map(|protocol| protocol.id),
            Some("gemini")
        );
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
    fn parse_upstream_models_reads_common_capability_shapes() {
        let body = r#"{"data":[
          {"id":"openai/gpt-4o","context_length":128000,"architecture":{"input_modalities":["text","image"],"output_modalities":["text"]},"top_provider":{"max_completion_tokens":16384}},
          {"id":"ark-model","modalities":{"input_modalities":["text","image/jpeg"],"output_modalities":["text"]}},
          {"id":"flat-model","modalities":["text","application/pdf"]},
          {"id":"gemini-model","inputTokenLimit":1048576,"outputTokenLimit":65536},
          {"id":"reasoner","supported_reasoning_levels":[{"effort":"high"},"low"],"supported_features":["reasoning"]},
          {"id":"odd","modalities":42}
        ]}"#;
        let models = parse_upstream_models(body);
        assert_eq!(models.len(), 6);
        let gpt = models
            .iter()
            .find(|model| model.id == "openai/gpt-4o")
            .unwrap();
        assert_eq!(gpt.context_window, Some(128000));
        assert_eq!(gpt.max_output_tokens, Some(16384));
        assert_eq!(
            gpt.input_modalities.as_deref(),
            Some(&["text".to_string(), "image".to_string()][..])
        );
        assert_eq!(
            gpt.output_modalities.as_deref(),
            Some(&["text".to_string()][..])
        );
        let ark = models.iter().find(|model| model.id == "ark-model").unwrap();
        assert_eq!(
            ark.input_modalities.as_deref(),
            Some(&["text".to_string(), "image".to_string()][..])
        );
        let flat = models
            .iter()
            .find(|model| model.id == "flat-model")
            .unwrap();
        assert_eq!(
            flat.input_modalities.as_deref(),
            Some(&["text".to_string(), "pdf".to_string()][..])
        );
        let gemini = models
            .iter()
            .find(|model| model.id == "gemini-model")
            .unwrap();
        assert_eq!(gemini.context_window, Some(1_048_576));
        assert_eq!(gemini.max_output_tokens, Some(65_536));
        let reasoner = models.iter().find(|model| model.id == "reasoner").unwrap();
        assert_eq!(reasoner.reasoning_model, Some(true));
        assert_eq!(
            reasoner.reasoning_levels.as_deref(),
            Some(&["high".to_string(), "low".to_string()][..])
        );
        let odd = models.iter().find(|model| model.id == "odd").unwrap();
        assert!(odd.input_modalities.is_none());
    }

    #[test]
    fn parse_upstream_models_merges_duplicate_rows_without_losing_facts() {
        let models = parse_upstream_models(
            r#"[{"id":"same","context_length":128000},{"id":"same","max_output_tokens":8192,"modalities":["text","image"]}]"#,
        );
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].context_window, Some(128000));
        assert_eq!(models[0].max_output_tokens, Some(8192));
        assert_eq!(
            models[0].input_modalities.as_deref(),
            Some(&["text".to_string(), "image".to_string()][..])
        );
    }

    #[test]
    fn model_id_normalization_is_conservative_and_repeatable() {
        for (input, expected) in [
            ("anthropic/claude-opus-5.5", "claude-opus-5-5"),
            ("Claude_Opus_5-5-20260801", "claude-opus-5-5"),
            ("deepseek-v4.1-flash[1M]", "deepseek-v4-1-flash"),
            ("glm-5:free", "glm-5"),
            ("gpt-5.5(high)", "gpt-5-5"),
            ("openai/gpt-4o-2024-08-06", "gpt-4o-2024-08-06"),
            ("qwen3-32b", "qwen3-32b"),
        ] {
            let normalized = normalize_model_id_for_catalog(input);
            assert_eq!(normalized, expected, "input={input}");
            assert_eq!(normalize_model_id_for_catalog(&normalized), normalized);
        }
    }

    #[test]
    fn context_window_from_model_name_ignores_sizes_and_versions() {
        assert_eq!(
            context_window_from_model_name("qwen-3.8-27b-128k"),
            Some(128_000)
        );
        assert_eq!(
            context_window_from_model_name("qwen3:27b-128k"),
            Some(128_000)
        );
        assert_eq!(context_window_from_model_name("qwen3-32b"), None);
        assert_eq!(context_window_from_model_name("gpt-4o-2024"), None);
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
