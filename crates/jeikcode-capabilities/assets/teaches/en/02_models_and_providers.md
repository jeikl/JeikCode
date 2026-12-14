# 02 - Models and Providers Configuration Guide (Models & Providers)

Configuration file path: `~/.jeikcode/config.toml` (or `$JEIKCODE_HOME/config.toml`).

---

## 1. Syntax Specifications & Top-Level Scalar Placement

UI language is uniformly supported across CLI/TUI, daemon, and WebUI in 11 locales (see `language` values below). When unset, the OS/terminal locale is detected automatically (falling back to `en`); explicit choices and common aliases (such as `vi`, `zh`/`zh-CN`, `zh-TW`) normalize upon persistence.

1. **Top-level scalars MUST be placed at the very top of the file**:
   `default_model`, `default_provider`, `language`, `auto_update`, etc., must precede any `[table]` section.
2. **Incremental editing**: When updating configuration, add or edit incrementally, preserving existing models and API keys.
3. **Encoding**: UTF-8 without BOM.

---

## 2. Recommended Decoupled Architecture (Accounts & Models Separation)

Define credentials and Base URLs in `provider_accounts`, then declare and configure specific models under `models`:

```toml
# =============================================================================
# Top-level global defaults (MUST precede all [table] sections)
# =============================================================================
default_model = "deepseek/v4-pro"
language = "en"                             # Global language: "en" | "vi-VN" | "zh_CN" | "zh_TW" | "ja" | "ko" | "ru" | "fr" | "es" | "de" | "ar" (auto-detected if unset)

# =============================================================================
# 1. Account Connections [provider_accounts.<account_id>]
# =============================================================================
[provider_accounts.deepseek]
provider = "deepseek"                       # Provider identifier
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"

[provider_accounts.custom-proxy]
provider = "chat-completions"               # Standard OpenAI Chat Completions protocol (also accepts chat / openai-compatible)
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
base_url = "https://api.your-proxy.com/v1"

# =============================================================================
# 2. Model Profiles [models."<account_id>/<model_alias>"]
# =============================================================================
[models."deepseek/v4-pro"]
account = "deepseek"                        # Bound provider_accounts
model = "deepseek-v4-pro"                   # Upstream model ID (flagship)
context_window = 1000000                    # Total context window tokens (DeepSeek V4 supports 1M)
max_tokens = 384000                         # Maximum output tokens
reasoning_model = true                      # Declared as reasoning/thinking model
reasoning_history = "include"               # Back-transmit thinking history in turns: "exclude" | "include"
reasoning_effort = "max"                    # Thinking effort: "low" | "high" | "max"
reasoning_levels = ["low", "high", "max"]   # Candidate list for cycling gears

[models."deepseek/flash"]
account = "deepseek"
model = "deepseek-flash"                    # Upstream model ID (cost-efficient fast tier)
context_window = 1000000
max_tokens = 384000
reasoning_model = true
reasoning_history = "include"
reasoning_effort = "high"
reasoning_levels = ["low", "high", "max"]

[models."custom/gpt4o"]
account = "custom-proxy"
model = "gpt-4o"
context_window = 128000
image_input = true                          # Enable direct image input (multimodal vision)
```

---

## 3. Single-Table Direct Configuration (Optional Simple Mode)

```toml
[providers.glm5]
type = "zhipu"
api_key = "xxxxxxxxxxxxxxxx.xxxxxxxx"
model = "glm-5.2"
context_window = 1000000
max_tokens = 131072
reasoning_model = true
reasoning_history = "exclude"
```

---

## 4. Core Parameters & Behavioral Differences

| Parameter | Type / Values | Detailed Behavior & Semantics |
| :--- | :--- | :--- |
| `context_window` | Integer | Total context window token budget (e.g. 64000, 128000). Auto-compaction thresholds can be adjusted via `[coding]` `compact_threshold` / `compact_max_tokens` or `/compact threshold`; `max_tokens` does not count toward context window usage. |
| `max_tokens` | Integer | **Model output limit declaration** (default 64K if unset), sent to the upstream model as its max output budget. **Does not participate in context accounting**. |
| `reasoning_model` | Boolean | Declares whether the model is a deep reasoning/thinking model (such as DeepSeek R1, o1, GLM-Zero). |
| **`reasoning_history`** | `"exclude"` \| `"include"` | **Thinking history transmission across turns**:<br>• `"exclude"` (default when adding models in WebUI / TUI): Prior thinking blocks are omitted in subsequent turns to save tokens and avoid legacy API errors.<br>• `"include"`: Preserves and resends prior thinking items within the same model/protocol scope, filtering them automatically if incompatible across switches. |
| **`reasoning_effort`** | `"low"` \| `"medium"` \| `"high"` \| `"max"` | **Reasoning depth gear**. Supported by OpenAI, DeepSeek, Gemini 3+, and Claude 4.7+. |
| `reasoning_levels` | Array of strings | Candidate list for cycling thinking effort via `Ctrl+T` shortcut in the TUI (e.g. `["low", "medium", "high", "max"]`). |
| **`thinking_budget`** | Integer | **Numeric thinking token budget**. Configures `thinking.budget_tokens` for Claude <= 4.6 and `thinkingBudget` for Gemini 2.5 (set `0` to disable), without inflating `max_tokens`. Unused by Claude 4.7+, Gemini 3+, OpenAI, and Responses. |
| `thinking_enabled` | Boolean | Explicit thinking switch. Claude follows budget when unspecified; Gemini 2.5 and 3+ enable thinking by default. |
| **`image_input`** | Boolean | Alias `supports_vision`. When `true`, passes images directly to the model; for text-only models, set top-level `vision_preprocessor_provider = "xxx"` to invoke a vision OCR model for text extraction. |
| `skip_tls_verify` | Boolean | When `true`, skips TLS certificate validation for self-hosted proxies or internal private gateways with self-signed certs. |

---

## 5. Generic Gateway Compatibility Knobs

When connecting directly to custom proxies, aggregators, or local engines, you can place the optional fields below flatly under `[provider_accounts.*]`, `[models.*]`, or `[providers.*]`. Model-level non-empty scalar fields override account-level ones, while `extra_headers` and `extra_body` merge by key:

| Parameter | Type / Values | Protocol Scope & Behavior |
| :--- | :--- | :--- |
| `coalesce_system` | Boolean | **System prompt merging switch** (`chat-completions`): `false` (default) preserves multiple separate `role: "system"` messages for prefix KV cache hits; `true` merges leading system segments and folds mid-conversation system messages for stricter gateways. |
| `supports_strict_mode` | Boolean | **Tool `strict` field switch** (`chat-completions` / `responses`): Controls whether `strict: false` is sent on tool definitions. Defaults to adapter policy and automatically downgrades within the session if rejected with HTTP 400. |
| `send_sampling_params` | Boolean | **Sampling parameter toggle** (`anthropic` / `gemini`): Controls sending `temperature` and related sampling fields outside thinking modes; Anthropic defaults to `false`. |
| `stream_usage` | Boolean | **Streaming usage toggle** (`chat-completions`): Defaults to `true` (sends `stream_options.include_usage = true`). Automatically disables within the session if a legacy proxy rejects `stream_options`, or can be set to `false` explicitly. |
| `max_tokens_field` | `"max_tokens"` \| `"max_completion_tokens"` | **Output limit field override** (`chat-completions`): Unset auto-selects `max_completion_tokens` for `o1`/`o3`/`o4`/`gpt-5*` reasoning models (auto-swapping on HTTP 400 within the session) and `max_tokens` elsewhere. |
| `auth_mode` | `"x-api-key"` \| `"bearer"` \| `"both"` \| `"none"` | **Anthropic auth header format**: Defaults to `x-api-key`. Use `bearer` or `both` for OpenRouter/third-party Anthropic gateways, or `none` (or omit `api_key`) for unauthenticated local proxies. |
| `tool_schema_sanitizer` | `"default"` \| `"gemini"` \| `"moonshot"` \| `"none"` | **Tool schema dialect projection**: Unset auto-detects by protocol/model family; override when an aggregator routes to a different downstream family, or set `"none"` to keep raw JSON Schema (with `type: "object"` root normalization only). |
| `extra_headers` | TOML inline table / subtable | Custom HTTP headers merged onto every outbound request (e.g. `{ "HTTP-Referer" = "https://example.com", "X-Title" = "JeikCode" }`). |
| `extra_body` | TOML inline table / subtable | Top-level JSON object merged onto outbound request bodies (e.g. `{ provider = { order = ["anthropic"] } }`). **Note**: If using `[...extra_headers]` / `[...extra_body]` subtables in TOML, keep scalar fields of the same section above subtables or use `{ ... }` inline tables. |

---

> After editing `config.toml`, call `jeikcode_config(action="reload")` or enter `/reload` to apply changes without restarting (see `00`).
