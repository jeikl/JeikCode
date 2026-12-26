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
        let value: Value = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        Self::from_json(value)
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
        let mut decoder = flate2::read::GzDecoder::new(bytes.as_slice());
        let mut decoded = Vec::new();
        std::io::Read::read_to_end(&mut decoder, &mut decoded)
            .expect("bundled model metadata gzip must be valid");
        ModelCatalog::parse_v1_v2(&decoded).expect("bundled model metadata must be valid")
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
