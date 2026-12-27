//! Normalized models.dev metadata shared by pricing, capability discovery, and
//! endpoint recommendation. Both the legacy v1 catalog and the v2 per-model API
//! catalog are accepted; runtime code only sees this module's stable types.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRoute {
    pub protocol: String,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recommended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens_field: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelPricing {
    pub input_per_million: f64,
    pub output_per_million: f64,
    pub cached_input_per_million: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelModalities {
    #[serde(default)]
    pub input: Vec<String>,
    #[serde(default)]
    pub output: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReasoningMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effort: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_min: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_max: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toggle: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFeatures {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_k: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_updates: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_updates: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_cache_key: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub service_tiers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelMetadata {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_model_id: Option<String>,
    #[serde(default)]
    pub limits: ModelLimits,
    #[serde(default)]
    pub modalities: ModelModalities,
    #[serde(default)]
    pub features: ModelFeatures,
    #[serde(default)]
    pub reasoning: ReasoningMetadata,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<ModelPricing>,
    #[serde(default)]
    pub routes: Vec<ModelRoute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_protocol: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelProviderMetadata {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default)]
    pub models: HashMap<String, ModelMetadata>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelCatalog {
    #[serde(default)]
    pub providers: HashMap<String, ModelProviderMetadata>,
}

impl ModelCatalog {
    pub fn parse_v1_v2(bytes: &[u8]) -> Result<Self, String> {
        let raw: HashMap<String, RawProvider> =
            serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        Self::from_raw(raw)
    }

    /// Stream-parse a v1/v2 catalog directly from a reader without buffering
    /// the raw JSON bytes or constructing an intermediate `serde_json::Value` DOM.
    pub fn parse_v1_v2_reader<R: std::io::Read>(reader: R) -> Result<Self, String> {
        let raw: HashMap<String, RawProvider> =
            serde_json::from_reader(reader).map_err(|error| error.to_string())?;
        Self::from_raw(raw)
    }

    fn from_raw(raw: HashMap<String, RawProvider>) -> Result<Self, String> {
        let mut catalog = Self::default();
        for (provider_key, provider) in raw {
            let Some(models) = provider.models else {
                continue;
            };
            let id =
                canonical_provider_id(provider.id.as_deref().unwrap_or(&provider_key)).to_string();
            let name = provider.name.unwrap_or_else(|| id.clone());
            let env = provider.env;
            let npm = provider.npm.as_deref();
            let provider_api = provider.api.as_deref();
            let mut normalized_models = HashMap::new();
            for (model_key, model_raw) in models {
                let Some(model) = normalize_raw_model(&model_key, model_raw, npm, provider_api)
                else {
                    continue;
                };
                normalized_models.insert(model_key, model);
            }
            if normalized_models.is_empty() {
                continue;
            }
            catalog.providers.insert(
                provider_key,
                ModelProviderMetadata {
                    id,
                    name,
                    env,
                    models: normalized_models,
                },
            );
        }
        if catalog.providers.is_empty() {
            return Err("model catalog contains no providers".into());
        }
        Ok(catalog)
    }

    pub fn from_json(value: Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or("model catalog root must be an object")?;
        let mut catalog = Self::default();
        for (provider_key, provider_value) in object {
            let Some(provider_object) = provider_value.as_object() else {
                continue;
            };
            let Some(models) = provider_object.get("models").and_then(Value::as_object) else {
                continue;
            };
            let id = canonical_provider_id(
                provider_object
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or(provider_key),
            );
            let name = provider_object
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let env = string_array(provider_object.get("env"));
            let npm = provider_object.get("npm").and_then(Value::as_str);
            let provider_api = provider_object.get("api").and_then(Value::as_str);
            let mut normalized_models = HashMap::new();
            for (model_key, model_value) in models {
                let Some(model) = normalize_model(model_key, model_value, npm, provider_api) else {
                    continue;
                };
                normalized_models.insert(model_key.clone(), model);
            }
            if normalized_models.is_empty() {
                continue;
            }
            catalog.providers.insert(
                provider_key.clone(),
                ModelProviderMetadata {
                    id: id.to_string(),
                    name,
                    env,
                    models: normalized_models,
                },
            );
        }
        if catalog.providers.is_empty() {
            return Err("model catalog contains no providers".into());
        }
        Ok(catalog)
    }

    pub fn provider(&self, id: &str) -> Option<&ModelProviderMetadata> {
        let id = canonical_provider_id(id);
        self.providers
            .get(id)
            .or_else(|| self.providers.values().find(|provider| provider.id == id))
    }

    pub fn model(&self, provider_id: &str, model_id: &str) -> Option<&ModelMetadata> {
        let provider = self.provider(provider_id)?;
        provider
            .models
            .get(model_id)
            .or_else(|| provider.models.values().find(|model| model.id == model_id))
            .or_else(|| {
                provider
                    .models
                    .values()
                    .find(|model| model.canonical_model_id.as_deref() == Some(model_id))
            })
    }

    pub fn models(&self) -> impl Iterator<Item = (&str, &ModelMetadata)> {
        self.providers.values().flat_map(|provider| {
            provider
                .models
                .values()
                .map(move |model| (provider.id.as_str(), model))
        })
    }

    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
    }
}

pub fn canonical_provider_id(id: &str) -> &str {
    match id.trim() {
        "commandcode" => "command-code",
        other => other,
    }
}

pub fn normalize_protocol(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "chat-completions" | "chat" | "openai" | "openai-compatible" => Some("chat-completions"),
        "responses" | "openai-responses" => Some("responses"),
        "messages" | "anthropic" | "anthropic-messages" => Some("anthropic"),
        "generate-content" | "gemini" => Some("gemini"),
        _ => None,
    }
}

pub fn input_has_modality(input: &[String], expected: &str) -> bool {
    input.iter().any(|kind| {
        let kind = kind.trim().to_ascii_lowercase();
        kind == expected
            || kind
                .strip_prefix(expected)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

pub fn input_has_rich_media(input: &[String]) -> bool {
    input.iter().any(|kind| {
        let kind = kind.trim().to_ascii_lowercase();
        matches!(kind.as_str(), "pdf" | "document" | "file") || kind.starts_with("application/pdf")
    })
}

fn normalize_model(
    model_key: &str,
    value: &Value,
    provider_npm: Option<&str>,
    provider_api: Option<&str>,
) -> Option<ModelMetadata> {
    let object = value.as_object()?;
    let id = string_field(object, "id").unwrap_or_else(|| model_key.to_string());
    if id.is_empty() {
        return None;
    }
    let is_v2 =
        object.get("api").is_some_and(Value::is_object) || object.get("recommended_api").is_some();
    let mut routes = Vec::new();
    let mut recommended_protocol = None;
    if is_v2 {
        if let Some(api) = object.get("api").and_then(Value::as_object) {
            for (raw_protocol, route_value) in api {
                let Some(protocol) = normalize_protocol(raw_protocol) else {
                    continue;
                };
                let Some(route_object) = route_value.as_object() else {
                    continue;
                };
                let base_url = route_object
                    .get("base_url")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if base_url.is_empty() {
                    continue;
                }
                let compatibility = route_object.get("compatibility").and_then(Value::as_object);
                routes.push(ModelRoute {
                    protocol: protocol.to_string(),
                    base_url,
                    recommended: false,
                    reasoning_field: compatibility
                        .and_then(|value| value.get("reasoning_field"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    max_tokens_field: compatibility
                        .and_then(|value| value.get("max_tokens_field"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                });
            }
        }
        recommended_protocol = object
            .get("recommended_api")
            .and_then(Value::as_str)
            .and_then(normalize_protocol)
            .map(str::to_string);
    } else {
        let provider = object.get("provider").and_then(Value::as_object);
        let npm = provider
            .and_then(|value| value.get("npm"))
            .and_then(Value::as_str)
            .or(provider_npm);
        let shape = provider
            .and_then(|value| value.get("shape"))
            .and_then(Value::as_str);
        let protocol = if shape == Some("responses") {
            "responses"
        } else if matches!(
            npm,
            Some("@ai-sdk/openai" | "@ai-sdk/azure" | "@ai-sdk/xai")
        ) {
            "responses"
        } else if npm == Some("@ai-sdk/anthropic") {
            "anthropic"
        } else if matches!(npm, Some("@ai-sdk/google" | "@ai-sdk/google-generative-ai")) {
            "gemini"
        } else {
            "chat-completions"
        };
        let base_url = provider
            .and_then(|value| value.get("api"))
            .and_then(Value::as_str)
            .or(provider_api)
            .unwrap_or_default()
            .trim()
            .to_string();
        if !base_url.is_empty() {
            routes.push(ModelRoute {
                protocol: protocol.to_string(),
                base_url,
                recommended: true,
                reasoning_field: provider
                    .and_then(|value| value.get("shape"))
                    .and_then(Value::as_str)
                    .filter(|value| value.starts_with("reasoning:"))
                    .map(|value| value.trim_start_matches("reasoning:").to_string()),
                max_tokens_field: None,
            });
            recommended_protocol = Some(protocol.to_string());
        }
    }
    if let Some(protocol) = &recommended_protocol {
        if let Some(route) = routes.iter_mut().find(|route| &route.protocol == protocol) {
            route.recommended = true;
        }
    }
    routes.sort_by_key(|route| !route.recommended);

    let limits_object = object.get("limit").and_then(Value::as_object);
    let limits = ModelLimits {
        context: limits_object.and_then(|value| positive_u32(value.get("context"))),
        input: limits_object.and_then(|value| positive_u32(value.get("input"))),
        output: limits_object.and_then(|value| positive_u32(value.get("output"))),
    };
    let modalities = object.get("modalities").and_then(Value::as_object);
    let modalities = ModelModalities {
        input: modalities
            .map(|value| string_array(value.get("input")))
            .unwrap_or_default(),
        output: modalities
            .map(|value| string_array(value.get("output")))
            .unwrap_or_default(),
    };
    let capabilities = object.get("capabilities").and_then(Value::as_object);
    let capabilities_reasoning = capabilities.and_then(|value| value.get("reasoning"));
    let reasoning = capabilities_reasoning
        .and_then(Value::as_object)
        .or_else(|| object.get("reasoning").and_then(Value::as_object));
    let reasoning_options = object.get("reasoning_options").and_then(Value::as_array);
    let effort_option = reasoning_options.and_then(|options| {
        options
            .iter()
            .find(|option| option.get("type").and_then(Value::as_str) == Some("effort"))
    });
    let budget_option = reasoning_options.and_then(|options| {
        options
            .iter()
            .find(|option| option.get("type").and_then(Value::as_str) == Some("budget_tokens"))
    });
    let default_reasoning = reasoning
        .and_then(|value| value.get("default"))
        .and_then(Value::as_object);
    let reasoning = ReasoningMetadata {
        supported: capabilities_reasoning
            .and_then(|value| value.get("supported"))
            .and_then(Value::as_bool)
            .or_else(|| object.get("reasoning").and_then(Value::as_bool)),
        default_effort: default_reasoning
            .and_then(|value| value.get("value"))
            .and_then(Value::as_str)
            .map(str::to_string),
        effort: reasoning
            .and_then(|value| value.get("effort"))
            .and_then(Value::as_array)
            .map(|values| string_values(values))
            .unwrap_or_else(|| {
                effort_option
                    .and_then(|value| value.get("values"))
                    .and_then(Value::as_array)
                    .map(|values| string_values(values))
                    .unwrap_or_default()
            }),
        budget_min: budget_option.and_then(|value| positive_u32(value.get("min"))),
        budget_max: budget_option.and_then(|value| positive_u32(value.get("max"))),
        toggle: reasoning
            .and_then(|value| value.get("toggle"))
            .and_then(Value::as_bool),
    };
    let service_tiers = object
        .get("capabilities")
        .and_then(|value| value.get("service_tier"))
        .and_then(Value::as_array)
        .map(|values| string_values(values))
        .unwrap_or_default();
    let features = ModelFeatures {
        tools: capabilities
            .and_then(|value| value.get("tools"))
            .and_then(|value| value.get("supported"))
            .and_then(Value::as_bool)
            .or_else(|| object.get("tool_call").and_then(Value::as_bool)),
        structured_output: capabilities
            .and_then(|value| value.get("structured_output"))
            .and_then(Value::as_bool),
        temperature: capabilities
            .and_then(|value| value.get("temperature"))
            .and_then(Value::as_bool)
            .or_else(|| object.get("temperature").and_then(Value::as_bool)),
        top_p: capabilities
            .and_then(|value| value.get("top_p"))
            .and_then(Value::as_bool),
        top_k: capabilities
            .and_then(|value| value.get("top_k"))
            .and_then(Value::as_bool),
        system_updates: capabilities
            .and_then(|value| value.get("system_updates"))
            .and_then(Value::as_bool),
        effort_updates: capabilities
            .and_then(|value| value.get("effort_updates"))
            .and_then(Value::as_bool),
        store: capabilities
            .and_then(|value| value.get("store"))
            .and_then(Value::as_bool),
        prompt_cache_key: capabilities
            .and_then(|value| value.get("prompt_cache_key"))
            .and_then(Value::as_bool),
        batch: capabilities
            .and_then(|value| value.get("batch"))
            .and_then(Value::as_bool),
        service_tiers,
        cache: capabilities.and_then(|value| value.get("cache")).cloned(),
    };
    let pricing = normalize_pricing(object.get("cost"));
    Some(ModelMetadata {
        id,
        name: string_field(object, "name"),
        family: string_field(object, "family"),
        release_date: string_field(object, "release_date"),
        status: string_field(object, "status"),
        canonical_model_id: string_field(object, "canonical_model_id"),
        limits,
        modalities,
        features,
        reasoning,
        pricing,
        routes,
        recommended_protocol,
    })
}

fn normalize_pricing(value: Option<&Value>) -> Option<ModelPricing> {
    let value = value?;
    let text = value.get("text");
    let input = text
        .and_then(|value| value.get("input"))
        .and_then(|value| value.get("price"))
        .or_else(|| value.get("input"));
    let output = text
        .and_then(|value| value.get("output"))
        .and_then(|value| value.get("price"))
        .or_else(|| value.get("output"));
    let input = finite_number(input)?;
    let output = finite_number(output)?;
    let cached = text
        .and_then(|value| value.get("input"))
        .and_then(|value| value.get("cache"))
        .and_then(|value| value.get("read"))
        .or_else(|| value.get("cache_read"))
        .and_then(|value| finite_number(Some(value)))
        .unwrap_or(input);
    [input, output, cached]
        .into_iter()
        .all(|value| value.is_finite() && value >= 0.0)
        .then_some(ModelPricing {
            input_per_million: input,
            output_per_million: output,
            cached_input_per_million: cached,
        })
}

fn finite_number(value: Option<&Value>) -> Option<f64> {
    value?.as_f64().filter(|value| value.is_finite())
}

fn positive_u32(value: Option<&Value>) -> Option<u32> {
    let value = value?.as_u64()?;
    (value > 0 && value <= u32::MAX as u64).then_some(value as u32)
}

fn string_field(object: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn string_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn string_values(values: &[Value]) -> Vec<String> {
    let mut result: Vec<String> = values
        .iter()
        .filter_map(Value::as_str)
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty() && value != "null")
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    result.sort();
    result
}

pub fn bundled_model_catalog() -> &'static ModelCatalog {
    static BUNDLED: OnceLock<ModelCatalog> = OnceLock::new();
    BUNDLED.get_or_init(|| {
        let bytes = include_bytes!("../../assets/model-metadata.json.gz");
        let decoder = flate2::read::GzDecoder::new(bytes.as_slice());
        ModelCatalog::parse_v1_v2_reader(std::io::BufReader::new(decoder))
            .expect("bundled model metadata must be valid")
    })
}

#[derive(Default, Deserialize)]
struct RawProvider {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default, deserialize_with = "de_string_vec_lossy")]
    env: Vec<String>,
    #[serde(default)]
    npm: Option<String>,
    #[serde(default)]
    api: Option<String>,
    #[serde(default)]
    models: Option<HashMap<String, RawModel>>,
}

#[derive(Default, Deserialize)]
struct RawModel {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    family: Option<String>,
    #[serde(default)]
    release_date: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    canonical_model_id: Option<String>,
    #[serde(default)]
    api: Option<HashMap<String, RawApiRoute>>,
    #[serde(default)]
    recommended_api: Option<String>,
    #[serde(default)]
    provider: Option<RawLegacyProvider>,
    #[serde(default)]
    limit: Option<RawLimits>,
    #[serde(default)]
    modalities: Option<RawModalities>,
    #[serde(default)]
    capabilities: Option<RawCapabilities>,
    #[serde(default)]
    reasoning: Option<RawReasoningField>,
    #[serde(default)]
    reasoning_options: Option<Vec<RawReasoningOption>>,
    #[serde(default)]
    tool_call: Option<bool>,
    #[serde(default)]
    temperature: Option<bool>,
    #[serde(default)]
    cost: Option<RawCost>,
}

#[derive(Default, Deserialize)]
struct RawApiRoute {
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    compatibility: Option<RawRouteCompat>,
}

#[derive(Default, Deserialize)]
struct RawRouteCompat {
    #[serde(default)]
    reasoning_field: Option<String>,
    #[serde(default)]
    max_tokens_field: Option<String>,
}

#[derive(Default, Deserialize)]
struct RawLegacyProvider {
    #[serde(default)]
    npm: Option<String>,
    #[serde(default)]
    shape: Option<String>,
    #[serde(default)]
    api: Option<String>,
}

#[derive(Default, Deserialize)]
struct RawLimits {
    #[serde(default)]
    context: Option<f64>,
    #[serde(default)]
    input: Option<f64>,
    #[serde(default)]
    output: Option<f64>,
}

#[derive(Default, Deserialize)]
struct RawModalities {
    #[serde(default, deserialize_with = "de_string_vec_lossy")]
    input: Vec<String>,
    #[serde(default, deserialize_with = "de_string_vec_lossy")]
    output: Vec<String>,
}

#[derive(Default, Deserialize)]
struct RawCapabilities {
    #[serde(default)]
    reasoning: Option<RawReasoningObj>,
    #[serde(default)]
    tools: Option<RawToolsCap>,
    #[serde(default)]
    structured_output: Option<bool>,
    #[serde(default)]
    temperature: Option<bool>,
    #[serde(default)]
    top_p: Option<bool>,
    #[serde(default)]
    top_k: Option<bool>,
    #[serde(default)]
    system_updates: Option<bool>,
    #[serde(default)]
    effort_updates: Option<bool>,
    #[serde(default)]
    store: Option<bool>,
    #[serde(default)]
    prompt_cache_key: Option<bool>,
    #[serde(default)]
    batch: Option<bool>,
    #[serde(default, deserialize_with = "de_string_vec_lossy")]
    service_tier: Vec<String>,
    #[serde(default)]
    cache: Option<Value>,
}

#[derive(Default, Deserialize)]
struct RawToolsCap {
    #[serde(default)]
    supported: Option<bool>,
}

#[derive(Default, Deserialize)]
struct RawReasoningObj {
    #[serde(default)]
    supported: Option<bool>,
    #[serde(default)]
    default: Option<RawDefaultValue>,
    #[serde(default, deserialize_with = "de_string_vec_lossy")]
    effort: Vec<String>,
    #[serde(default)]
    toggle: Option<bool>,
}

#[derive(Default, Deserialize)]
struct RawDefaultValue {
    #[serde(default, deserialize_with = "de_opt_string_lossy")]
    value: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawReasoningField {
    Bool(bool),
    Obj(RawReasoningObj),
}

#[derive(Default, Deserialize)]
struct RawReasoningOption {
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default, deserialize_with = "de_string_vec_lossy")]
    values: Vec<String>,
    #[serde(default)]
    min: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
}

#[derive(Default, Deserialize)]
struct RawCost {
    #[serde(default)]
    text: Option<RawCostText>,
    #[serde(default)]
    input: Option<f64>,
    #[serde(default)]
    output: Option<f64>,
    #[serde(default)]
    cache_read: Option<f64>,
}

#[derive(Default, Deserialize)]
struct RawCostText {
    #[serde(default)]
    input: Option<RawCostSide>,
    #[serde(default)]
    output: Option<RawCostSide>,
}

#[derive(Default, Deserialize)]
struct RawCostSide {
    #[serde(default)]
    price: Option<f64>,
    #[serde(default)]
    cache: Option<RawCostCache>,
}

#[derive(Default, Deserialize)]
struct RawCostCache {
    #[serde(default)]
    read: Option<f64>,
}

fn de_opt_string_lossy<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct LossyStrVisitor;
    impl<'de> serde::de::Visitor<'de> for LossyStrVisitor {
        type Value = Option<String>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("optional string (non-strings ignored)")
        }
        fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
            Ok(Some(v.to_string()))
        }
        fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
            Ok(Some(v))
        }
        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
        where
            A: serde::de::SeqAccess<'de>,
        {
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            Ok(None)
        }
        fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
        where
            A: serde::de::MapAccess<'de>,
        {
            while map
                .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                .is_some()
            {}
            Ok(None)
        }
    }
    deserializer.deserialize_any(LossyStrVisitor)
}

fn de_string_vec_lossy<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct LossyVecVisitor;
    impl<'de> serde::de::Visitor<'de> for LossyVecVisitor {
        type Value = Vec<String>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("optional array of strings")
        }
        fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
        where
            A: serde::de::SeqAccess<'de>,
        {
            let mut out = Vec::new();
            while let Some(item) = seq.next_element::<LossyStr>()? {
                if let Some(s) = item.0 {
                    out.push(s);
                }
            }
            Ok(out)
        }
        fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
        where
            A: serde::de::MapAccess<'de>,
        {
            while map
                .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                .is_some()
            {}
            Ok(Vec::new())
        }
    }
    struct LossyStr(Option<String>);
    impl<'de> serde::Deserialize<'de> for LossyStr {
        fn deserialize<D2>(d: D2) -> Result<Self, D2::Error>
        where
            D2: serde::Deserializer<'de>,
        {
            de_opt_string_lossy(d).map(LossyStr)
        }
    }
    deserializer.deserialize_any(LossyVecVisitor)
}

fn non_empty_trimmed(opt: Option<String>) -> Option<String> {
    opt.and_then(|s| {
        let t = s.trim();
        (!t.is_empty()).then(|| t.to_string())
    })
}

fn positive_u32_f64(val: Option<f64>) -> Option<u32> {
    let v = val?;
    if !v.is_finite() || v.fract() != 0.0 || v <= 0.0 || v > u32::MAX as f64 {
        return None;
    }
    Some(v as u32)
}

fn normalize_lower_sorted_dedup(values: Vec<String>) -> Vec<String> {
    let mut result: Vec<String> = values
        .into_iter()
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty() && v != "null")
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    result.sort();
    result
}

fn normalize_raw_model(
    model_key: &str,
    raw: RawModel,
    provider_npm: Option<&str>,
    provider_api: Option<&str>,
) -> Option<ModelMetadata> {
    let id = non_empty_trimmed(raw.id).unwrap_or_else(|| model_key.to_string());
    if id.is_empty() {
        return None;
    }
    let is_v2 = raw.api.is_some() || raw.recommended_api.is_some();
    let mut routes = Vec::new();
    let mut recommended_protocol = None;
    if is_v2 {
        if let Some(api) = raw.api {
            for (raw_protocol, route) in api {
                let Some(protocol) = normalize_protocol(&raw_protocol) else {
                    continue;
                };
                let base_url = route.base_url.unwrap_or_default().trim().to_string();
                if base_url.is_empty() {
                    continue;
                }
                let compat = route.compatibility;
                routes.push(ModelRoute {
                    protocol: protocol.to_string(),
                    base_url,
                    recommended: false,
                    reasoning_field: compat.as_ref().and_then(|c| c.reasoning_field.clone()),
                    max_tokens_field: compat.and_then(|c| c.max_tokens_field),
                });
            }
        }
        recommended_protocol = raw
            .recommended_api
            .as_deref()
            .and_then(normalize_protocol)
            .map(str::to_string);
    } else {
        let provider = raw.provider;
        let npm = provider
            .as_ref()
            .and_then(|p| p.npm.as_deref())
            .or(provider_npm);
        let shape = provider.as_ref().and_then(|p| p.shape.as_deref());
        let protocol = if shape == Some("responses") {
            "responses"
        } else if matches!(
            npm,
            Some("@ai-sdk/openai" | "@ai-sdk/azure" | "@ai-sdk/xai")
        ) {
            "responses"
        } else if npm == Some("@ai-sdk/anthropic") {
            "anthropic"
        } else if matches!(npm, Some("@ai-sdk/google" | "@ai-sdk/google-generative-ai")) {
            "gemini"
        } else {
            "chat-completions"
        };
        let base_url = provider
            .as_ref()
            .and_then(|p| p.api.as_deref())
            .or(provider_api)
            .unwrap_or_default()
            .trim()
            .to_string();
        if !base_url.is_empty() {
            routes.push(ModelRoute {
                protocol: protocol.to_string(),
                base_url,
                recommended: true,
                reasoning_field: shape
                    .filter(|v| v.starts_with("reasoning:"))
                    .map(|v| v.trim_start_matches("reasoning:").to_string()),
                max_tokens_field: None,
            });
            recommended_protocol = Some(protocol.to_string());
        }
    }
    if let Some(protocol) = &recommended_protocol {
        if let Some(route) = routes.iter_mut().find(|route| &route.protocol == protocol) {
            route.recommended = true;
        }
    }
    routes.sort_by_key(|route| !route.recommended);

    let limits = ModelLimits {
        context: raw.limit.as_ref().and_then(|l| positive_u32_f64(l.context)),
        input: raw.limit.as_ref().and_then(|l| positive_u32_f64(l.input)),
        output: raw.limit.as_ref().and_then(|l| positive_u32_f64(l.output)),
    };
    let modalities = raw
        .modalities
        .map(|m| ModelModalities {
            input: m.input,
            output: m.output,
        })
        .unwrap_or_default();
    let capabilities = raw.capabilities;
    let caps_reasoning = capabilities.as_ref().and_then(|c| c.reasoning.as_ref());
    let fallback_reasoning_obj = match raw.reasoning.as_ref() {
        Some(RawReasoningField::Obj(obj)) => Some(obj),
        _ => None,
    };
    let fallback_reasoning_bool = match raw.reasoning.as_ref() {
        Some(RawReasoningField::Bool(b)) => Some(*b),
        _ => None,
    };
    let reasoning_obj = caps_reasoning.or(fallback_reasoning_obj);
    let options = raw.reasoning_options.unwrap_or_default();
    let effort_opt = options.iter().find(|o| o.kind.as_deref() == Some("effort"));
    let budget_opt = options
        .iter()
        .find(|o| o.kind.as_deref() == Some("budget_tokens"));
    let effort = if let Some(r) = reasoning_obj.filter(|r| !r.effort.is_empty()) {
        normalize_lower_sorted_dedup(r.effort.clone())
    } else if let Some(opt) = effort_opt {
        normalize_lower_sorted_dedup(opt.values.clone())
    } else {
        Vec::new()
    };
    let reasoning = ReasoningMetadata {
        supported: caps_reasoning
            .and_then(|r| r.supported)
            .or(fallback_reasoning_bool),
        default_effort: reasoning_obj
            .and_then(|r| r.default.as_ref())
            .and_then(|d| d.value.clone()),
        effort,
        budget_min: budget_opt.and_then(|b| positive_u32_f64(b.min)),
        budget_max: budget_opt.and_then(|b| positive_u32_f64(b.max)),
        toggle: reasoning_obj.and_then(|r| r.toggle),
    };
    let service_tiers = capabilities
        .as_ref()
        .map(|c| normalize_lower_sorted_dedup(c.service_tier.clone()))
        .unwrap_or_default();
    let features = ModelFeatures {
        tools: capabilities
            .as_ref()
            .and_then(|c| c.tools.as_ref())
            .and_then(|t| t.supported)
            .or(raw.tool_call),
        structured_output: capabilities.as_ref().and_then(|c| c.structured_output),
        temperature: capabilities
            .as_ref()
            .and_then(|c| c.temperature)
            .or(raw.temperature),
        top_p: capabilities.as_ref().and_then(|c| c.top_p),
        top_k: capabilities.as_ref().and_then(|c| c.top_k),
        system_updates: capabilities.as_ref().and_then(|c| c.system_updates),
        effort_updates: capabilities.as_ref().and_then(|c| c.effort_updates),
        store: capabilities.as_ref().and_then(|c| c.store),
        prompt_cache_key: capabilities.as_ref().and_then(|c| c.prompt_cache_key),
        batch: capabilities.as_ref().and_then(|c| c.batch),
        service_tiers,
        cache: capabilities.and_then(|c| c.cache),
    };
    let pricing = raw.cost.and_then(|cost| {
        let input = cost
            .text
            .as_ref()
            .and_then(|t| t.input.as_ref())
            .and_then(|i| i.price)
            .or(cost.input)?;
        let output = cost
            .text
            .as_ref()
            .and_then(|t| t.output.as_ref())
            .and_then(|o| o.price)
            .or(cost.output)?;
        if !input.is_finite() || !output.is_finite() {
            return None;
        }
        let cached = cost
            .text
            .as_ref()
            .and_then(|t| t.input.as_ref())
            .and_then(|i| i.cache.as_ref())
            .and_then(|c| c.read)
            .or(cost.cache_read)
            .filter(|v| v.is_finite())
            .unwrap_or(input);
        (input >= 0.0 && output >= 0.0 && cached >= 0.0).then_some(ModelPricing {
            input_per_million: input,
            output_per_million: output,
            cached_input_per_million: cached,
        })
    });
    Some(ModelMetadata {
        id,
        name: non_empty_trimmed(raw.name),
        family: non_empty_trimmed(raw.family),
        release_date: non_empty_trimmed(raw.release_date),
        status: non_empty_trimmed(raw.status),
        canonical_model_id: non_empty_trimmed(raw.canonical_model_id),
        limits,
        modalities,
        features,
        reasoning,
        pricing,
        routes,
        recommended_protocol,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_snapshot_loads_with_model_routes() {
        let catalog = bundled_model_catalog();
        assert!(!catalog.is_empty());
        let model = catalog
            .model("command-code", "gpt-6.1-terra")
            .expect("bundled Command Code model");
        assert!(!model.routes.is_empty());
        assert!(model.recommended_protocol.is_some());
        let claude = catalog
            .model("command-code", "claude-opus-5-5")
            .expect("bundled Command Code Claude model");
        assert_eq!(claude.recommended_protocol.as_deref(), Some("anthropic"));
        assert!(!claude
            .routes
            .iter()
            .any(|route| route.protocol == "responses"));
    }

    #[test]
    fn normalizes_v2_routes_capabilities_and_pricing() {
        let catalog = ModelCatalog::parse_v1_v2(
            br#"{
              "openai": {
                "id": "openai",
                "name": "OpenAI",
                "env": ["OPENAI_API_KEY"],
                "models": {
                  "gpt": {
                    "id": "gpt",
                    "name": "GPT",
                    "limit": {"context": 1000000, "input": 900000, "output": 128000},
                    "modalities": {"input": ["text", "image/png", "audio/wav"], "output": ["text"]},
                    "capabilities": {
                      "tools": {"supported": true},
                      "structured_output": true,
                      "temperature": true,
                      "reasoning": {"supported": true, "effort": ["low", "high"], "default": {"type": "effort", "value": "high"}}
                    },
                    "cost": {"text": {"input": {"price": 1, "cache": {"read": 0.1}}, "output": {"price": 5}}},
                    "api": {
                      "responses": {"base_url": "https://api.openai.com/v1"},
                      "chat-completions": {"base_url": "https://api.openai.com/v1", "compatibility": {"max_tokens_field": "max_completion_tokens"}}
                    },
                    "recommended_api": "responses"
                  }
                }
              }
            }"#,
        )
        .unwrap();
        let model = catalog.model("openai", "gpt").unwrap();
        assert_eq!(model.recommended_protocol.as_deref(), Some("responses"));
        assert!(model.routes[0].recommended);
        assert_eq!(model.routes[0].protocol, "responses");
        assert_eq!(model.limits.context, Some(1_000_000));
        assert!(input_has_modality(&model.modalities.input, "image"));
        assert!(input_has_modality(&model.modalities.input, "audio"));
        assert_eq!(model.reasoning.effort, vec!["high", "low"]);
        assert_eq!(model.features.tools, Some(true));
        assert_eq!(
            model.pricing.as_ref().unwrap().cached_input_per_million,
            0.1
        );
    }

    #[test]
    fn upgrades_v1_to_the_same_model() {
        let catalog = ModelCatalog::parse_v1_v2(
            br#"{
              "deepseek": {
                "id": "deepseek",
                "name": "DeepSeek",
                "npm": "@ai-sdk/openai-compatible",
                "api": "https://api.deepseek.com/v1",
                "models": {
                  "chat": {
                    "id": "chat",
                    "reasoning": true,
                    "reasoning_options": [{"type": "effort", "values": ["low", "high"]}],
                    "tool_call": true,
                    "temperature": true,
                    "limit": {"context": 128000, "output": 8192},
                    "modalities": {"input": ["text", "image"], "output": ["text"]},
                    "cost": {"input": 0.27, "output": 1.1, "cache_read": 0.07}
                  }
                }
              }
            }"#,
        )
        .unwrap();
        let model = catalog.model("deepseek", "chat").unwrap();
        assert_eq!(model.routes[0].protocol, "chat-completions");
        assert_eq!(model.routes[0].base_url, "https://api.deepseek.com/v1");
        assert_eq!(model.pricing.as_ref().unwrap().input_per_million, 0.27);
        assert_eq!(model.reasoning.effort, vec!["high", "low"]);
        assert_eq!(model.features.tools, Some(true));
    }

    #[test]
    fn provider_aliases_and_exact_mime_types_are_supported() {
        let catalog = ModelCatalog::parse_v1_v2(
            br#"{"commandcode":{"id":"commandcode","name":"CommandCode","models":{"m":{"id":"m","modalities":{"input":["video/mp4","application/pdf"]}}}}}"#,
        )
        .unwrap();
        assert!(catalog.provider("command-code").is_some());
        let model = catalog.model("command-code", "m").unwrap();
        assert!(input_has_modality(&model.modalities.input, "video"));
        assert!(input_has_rich_media(&model.modalities.input));
    }
}
