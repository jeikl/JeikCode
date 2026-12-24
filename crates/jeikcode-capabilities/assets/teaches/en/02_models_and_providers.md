# 02 - Models and Providers Guide

Config file: `~/.jeikcode/config.toml` or `$JEIKCODE_HOME/config.toml`. Call `jeikcode_config(action="reload")` or run `/reload` after edits.

## Example

```toml
default_model = "deepseek/v4-pro"
language = "en"

[provider_accounts.deepseek]
provider = "deepseek"
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"

[provider_accounts.custom-proxy]
provider = "chat-completions"
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
base_url = "https://api.your-proxy.com/v1"

[models."deepseek/v4-pro"]
account = "deepseek"
model = "deepseek-v4-pro"
context_window = 1000000
max_tokens = 384000
reasoning_model = true
reasoning_history = "include"
reasoning_effort = "max"
reasoning_levels = ["low", "medium", "high", "max"]

[models."custom/gpt4o"]
account = "custom-proxy"
model = "gpt-4o"
context_window = 128000
reasoning_history = "exclude"
image_input = true
extra_headers = { "X-Title" = "JeikCode" }
extra_body = { provider = { order = ["openai"] } }
```

## Parameters

| Parameter | Purpose |
| :--- | :--- |
| `language` | Global UI language: `en`, `vi-VN`, `zh_CN`, `zh_TW`, `ja`, `ko`, `ru`, `fr`, `es`, `de`, `ar` |
| `context_window` | Total context window token count |
| `max_tokens` | Maximum output tokens, default `65536` |
| `reasoning_model` | Marks a reasoning model |
| `reasoning_history` | Sends prior thinking blocks across turns |
| `reasoning_effort` | Current reasoning depth |
| `reasoning_levels` | Levels cycled via `Ctrl+T` in TUI |
| `thinking_budget` | Thinking token budget for Claude <= 4.6 and Gemini 2.5; `0` disables |
| `thinking_enabled` | Explicit thinking toggle |
| `image_input` | Enables direct image input, alias `supports_vision` |
| `skip_tls_verify` | Skips TLS certificate verification |
| `vision_preprocessor_provider` | Top-level key specifying an OCR model for text-only primary models |
| `evaluator_provider` | Top-level key specifying the `/goal` evaluation model |

## Gateway Compatibility

Place under `[provider_accounts.*]` or `[models.*]`; model values override account values:

| Parameter | Purpose |
| :--- | :--- |
| `coalesce_system` | Merges multiple `system` messages, default `false` |
| `supports_strict_mode` | Controls sending `strict: false` on tool schemas |
| `send_sampling_params` | Controls sending sampling parameters outside thinking mode |
| `stream_usage` | Controls sending `stream_options.include_usage = true`, default `true` |
| `max_tokens_field` | Overrides the `chat-completions` output-limit field: `max_tokens` or `max_completion_tokens` |
| `auth_mode` | Anthropic auth header format: `x-api-key` / `bearer` / `both` / `none` |
| `tool_schema_sanitizer` | Tool-schema dialect: `default` / `gemini` / `moonshot` / `none` |
| `extra_headers` | Adds custom HTTP headers |
| `extra_body` | Merges custom top-level request body fields |
