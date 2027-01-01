# 02 - Models and Providers Guide

Config file: `~/.jeikcode/config.toml` or `$JEIKCODE_HOME/config.toml`. Call `jeikcode_config(action="reload")` or run `/reload` after edits.

## Providers, Protocols, Accounts, and Endpoints

- **Provider**: vendor identity. Only `custom` is built in; other providers are registered explicitly by a distribution or host.
- **Protocol**: `chat-completions`, `responses`, `anthropic`, or `gemini`, independent from provider identity.
- **Account**: stores the API key, TLS settings, and compatibility options; multiple endpoints can share it.
- **Endpoint**: `account + protocol + base_url`. One account/key can serve several protocols or addresses.
- **Model**: references an account and optionally a concrete endpoint; otherwise it follows the account default.

TUI, WebUI, and VS Code use the same backend catalog and setup service instead of maintaining separate vendor lists. Protocol or URL changes are saved directly without an automatic probe; users verify availability through model probing or an actual message.

## Example

```toml
default_model = "gateway/responses-model"
language = "en"

[provider_accounts.gateway]
provider = "custom"
protocol = "chat-completions"
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"

[provider_endpoints.gateway-chat]
account = "gateway"
protocol = "chat-completions"
base_url = "https://gateway.example/v1"

[provider_endpoints.gateway-responses]
account = "gateway"
protocol = "responses"
base_url = "https://gateway.example/v1"

[models."gateway/chat-model"]
account = "gateway"
endpoint = "gateway-chat"
model = "chat-model"
context_window = 128000
max_tokens = 65536

[models."gateway/responses-model"]
account = "gateway"
endpoint = "gateway-responses"
model = "responses-model"
# Omitting context_window uses model capability recommendations, then the protocol default.
reasoning_model = true
reasoning_history = "include"
reasoning_effort = "high"
image_input = true
extra_headers = { "X-Title" = "JeikCode" }
extra_body = { provider = { order = ["openai"] } }
```

## Parameters

| Parameter | Purpose |
| :--- | :--- |
| `default_model` | Current default model selection ID |
| `provider_accounts.*.provider` | Provider identity; normally `custom` for new configuration |
| `provider_accounts.*.protocol` | Account default protocol, overridable per endpoint |
| `provider_accounts.*.default_endpoint` | Account default endpoint ID |
| `provider_accounts.*.api_key` | Account API key, shared by multiple endpoints |
| `provider_endpoints.*.account` | Account that owns the endpoint |
| `provider_endpoints.*.protocol` | Endpoint protocol |
| `provider_endpoints.*.base_url` | Endpoint URL |
| `models.*.account` | Account that owns the model |
| `models.*.endpoint` | Optional concrete endpoint; empty follows the account default |
| `context_window` | Explicit context window; omitted values resolve from model capabilities |
| `max_tokens` | Maximum output tokens, default `65536` |
| `reasoning_model` | Marks a reasoning model |
| `reasoning_history` | Sends prior thinking blocks across turns |
| `reasoning_effort` | Current reasoning depth |
| `reasoning_levels` | Levels cycled via `Ctrl+T` in TUI |
| `thinking_budget` | Thinking token budget for Claude <= 4.6 and Gemini 2.5; `0` disables |
| `thinking_enabled` | Explicit thinking toggle |
| `image_input` | Enables direct image input, alias `supports_vision` |
| `video_input` | Enables direct video input, alias `supports_video` |
| `audio_input` | Enables direct audio input, alias `supports_audio` |
| `rich_media_input` | Enables direct PDF/document/rich-media input, alias `supports_rich_media` |
| `skip_tls_verify` | Skips TLS certificate verification |
| `vision_preprocessor_provider` | Top-level key specifying an OCR model for text-only primary models |
| `evaluator_provider` | Top-level key specifying the `/goal` evaluation model |

## Legacy Configuration Compatibility

Legacy `[providers.*]` entries remain supported without automatic migration or changes to existing selection IDs. Reads use temporary account/model projections; new-schema configuration is materialized only when the user explicitly edits the entry or adds an endpoint.

## Gateway Compatibility

Place these fields under `[provider_accounts.*]`, `[provider_endpoints.*]`, or `[models.*]`. Model values override endpoint values, and endpoint values override account values:

| Parameter | Purpose |
| :--- | :--- |
| `coalesce_system` | Merges multiple `system` messages, default `false` |
| `supports_strict_mode` | Controls sending `strict: false` on tool schemas |
| `send_sampling_params` | Controls sending sampling parameters outside thinking mode |
| `stream_usage` | Controls sending `stream_options.include_usage = true`, default `true` |
| `max_tokens_field` | Overrides the `chat-completions` output-limit field: `max_tokens` or `max_completion_tokens` |
| `auth_mode` | Anthropic auth header format: `x-api-key` / `bearer` / `both` / `none` |
| `tool_schema_sanitizer` | Tool-schema dialect: `default` / `gemini` / `moonshot` / `none` |
| `full_url` | Uses `base_url` verbatim as the complete request URL without appending protocol paths or version prefixes (disables upstream `/models` discovery; add model IDs manually) |
| `prompt_cache_ttl` | Optional request-level prompt cache TTL (omitted by default): `"24h"` sends `prompt_cache_retention`, other values (e.g. `"12h"`) send `prompt_cache_options.ttl` |
| `extra_headers` | Adds custom HTTP headers |
| `extra_body` | Merges custom top-level request body fields |
