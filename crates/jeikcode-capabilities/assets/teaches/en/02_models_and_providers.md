# 02 - Models and Providers Configuration Guide (Models & Providers)

Configuration file path: `~/.jeikcode/config.toml` (or `$JEIKCODE_HOME/config.toml`).

---

## 1. Syntax Specifications & Top-Level Scalar Placement

UI language is uniformly supported across CLI/TUI, daemon, and WebUI in 11 locales: `en` (English), `vi-VN` (Tiếng Việt), `zh_CN` (Simplified Chinese), `zh_TW` (Traditional Chinese), `ja` (日本語), `ko` (한국어), `ru` (Русский), `fr` (Français), `es` (Español), `de` (Deutsch), and `ar` (العربية). On first run without a configured language, the system detects the OS/terminal locale automatically; unmapped locales fall back to `en`. Explicit choices are preserved, and aliases (e.g. `vi`, `zh`/`zh-CN`, `zh-TW`) normalize upon persistence.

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
provider = "deepseek"                       # Built-in preset ID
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

## 4. Built-in Preset Provider IDs & Communication Protocols

### 4.1 Built-in Preset IDs (`provider` / `type`)
| Preset ID | Vendor / Platform | Protocol Type | Default Base URL | Default Env Key |
| :--- | :--- | :--- | :--- | :--- |
| `deepseek` | DeepSeek | OpenAI Compatible | `https://api.deepseek.com/v1` | `DEEPSEEK_API_KEY` |
| `zhipu` | Zhipu AI (GLM) | OpenAI Compatible | `https://open.bigmodel.cn/api/paas/v4` | `ZHIPUAI_API_KEY` |
| `aliyun` | Alibaba Bailian | OpenAI Compatible | `https://dashscope.aliyuncs.com/compatible-mode/v1` | `DASHSCOPE_API_KEY` |
| `siliconflow` | SiliconFlow | OpenAI Compatible | `https://api.siliconflow.cn/v1` | `SILICONFLOW_API_KEY` |
| `volcengine` | Volcengine | OpenAI Compatible | `https://ark.cn-beijing.volces.com/api/v3` | `ARK_API_KEY` |
| `moonshot` | Moonshot Kimi | OpenAI Compatible | `https://api.moonshot.cn/v1` | `MOONSHOT_API_KEY` |
| `minimax` | MiniMax | OpenAI Compatible | `https://api.minimaxi.com/v1` | `MINIMAX_API_KEY` |
| `openrouter` | OpenRouter | OpenAI Compatible | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` |
| `openai` | OpenAI | OpenAI Compatible | `https://api.openai.com/v1` | `OPENAI_API_KEY` |
| `anthropic` | Anthropic Claude | Anthropic Messages | `https://api.anthropic.com` | `ANTHROPIC_API_KEY` |
| `gemini` | Google Gemini | Gemini generateContent | `https://generativelanguage.googleapis.com/v1beta` | `GEMINI_API_KEY` |

### 4.2 Standard Protocol Types (`provider` / `type`, case-insensitive)
New configurations default to the four standard protocol identifiers below, while legacy fields and aliases remain supported (all case-insensitive):
- `chat-completions` (alias `chat`; legacy `openai` / `openai-compatible` / `openai-compat` / `completions`): Standard OpenAI Chat Completions endpoints; `base_url` requires `/v1`.
- `responses` (legacy `responses-compatible` / `openai-responses`): Modern OpenAI Responses endpoint (`POST /v1/responses`).
- `anthropic` (legacy `anthropic-compatible` / `anthropic-messages` / `claude`): Anthropic Messages endpoints.
- `gemini` (legacy `gemini-compatible` / `google-gemini` / `gemini-generatecontent`): Google Gemini native streaming endpoints.

---

## 5. Core Parameters & Behavioral Differences

| Parameter | Type / Values | Detailed Behavior & Semantics |
| :--- | :--- | :--- |
| `context_window` | Integer | Total context window token budget (e.g. 64000, 128000). Compaction watermark = window − 20K fixed buffer (**output max does not participate in computation**); automatic compaction triggers at **90% of the watermark** by default (configurable via `[coding]` `compact_threshold` / `compact_max_tokens` or `/compact threshold`) — context grows dynamically within the window. |
| `max_tokens` | Integer | **Model output capacity declaration** (UI presets: 32K / 64K / 128K / 256K / 384K / custom; default 64K if unset), dispatched as protocol max budget to upstream models; actual output depends on generation. **Does not participate in context accounting or compaction watermark calculations**. |
| `reasoning_model` | Boolean | Declares whether the model is a deep reasoning/thinking model (such as DeepSeek R1, o1, GLM-Zero). |
| **`reasoning_history`** | `"exclude"` \| `"include"` | **Thinking history transmission across turns**:<br>• `"exclude"` (default when adding models in WebUI / TUI): Prior `<think>` blocks are stripped in subsequent turns to save tokens and avoid legacy API errors.<br>• `"include"`: Preserves and passes back native thinking items and signature anchors (`encrypted_content` / `signature` / `thoughtSignature` / `raw_item`) verbatim when targeting the same provider/model scope; on cross-model/cross-protocol switches returning 400/422, JeikCode transiently strips foreign items, remembers rejection per target scope, and restores the lossless payload when switching back. When unset, protocols such as Responses / Gemini still follow their runtime compatibility policy. |
| **`reasoning_effort`** | `"low"` \| `"medium"` \| `"high"` \| `"max"` | **Reasoning depth gear**. Supported by OpenAI, DeepSeek, Gemini 3+ (automatically mapped to `thinkingLevel: LOW/MEDIUM/HIGH`), and Claude 4.7+ (adaptive + `output_config.effort`). |
| `reasoning_levels` | Array of strings | Candidate list for cycling thinking effort via `Ctrl+T` shortcut in the TUI (e.g. `["low", "medium", "high", "max"]`). |
| **`thinking_budget`** | Integer | **Numeric thinking token budget**. Configures `thinking.budget_tokens` for Claude <= 4.6; maps to `thinkingBudget` for Gemini 2.5 (set to 0 to disable thinking). The budget only shrinks (always reserving 1024 answer tokens) and **never inflates `max_tokens`**. Claude 4.7+, Gemini 3+, OpenAI, and Responses do not use this field. |
| `thinking_enabled` | Boolean | Explicit thinking switch. Claude follows budget when unspecified; Gemini 2.5 and 3+ enable thinking by default. |
| **`image_input`** | Boolean | Alias `supports_vision`. When `true`, passes images directly to the model. For text-only models (`false`), set top-level `vision_preprocessor_provider = "xxx"` to automatically invoke a visual OCR model for text extraction. |
| `skip_tls_verify` | Boolean | When `true`, skips TLS certificate validation for self-hosted proxies or internal private gateways with self-signed certs. |

### 5.1 Capability Recommendations on Refresh

After clicking Refresh in the TUI `/provider` or WebUI model form, JeikCode queries capabilities only for the **currently selected Model ID**. Selecting a candidate or confirming a typed id (blur in WebUI / Enter in TUI) also triggers a query. Lookups are local and never send extra network requests for capability metadata.

Recommendations are merged in this order: **vendor catalog declaration → models.dev cross-provider consensus → normalized-id match → family/name inference → unknown**. Unknown fields keep their existing defaults and are never presented as recommendations. Recommendations only prefill untouched add-model fields or appear as hints; they **never write back to configuration automatically**. When editing an existing model, only hints are shown and the saved values remain unchanged until the user confirms the save. Fields the user edited are not overwritten by later queries.

### 5.2 Session-Local Request Parameters

The compact context editor beside each model in the WebUI model picker and the Thinking History control below `Max` modify **current-session + current-provider-model** request parameters:

- Parameters persist per session in `<id>.request.json`, survive daemon restarts, and are deleted with the session.
- Only explicitly changed fields are stored. They **never write back to `config.toml` or model defaults**.
- Requests and model switches resolve the sparse table into complete, non-empty effective parameters. An unset context inherits the model configuration; unset thinking history inherits the model configuration and then the existing protocol policy, resolving to `include` or `exclude`.
- Context presets are `256K / 512K / 1M / 2M / Custom Tokens`, shared with model settings. Include/Exclude uses the same two-state control as model settings.
- Sessions and providers are isolated. Switching back restores that model's temporary values. After a model-id change, old overrides never leak onto the new model.
- Current-model edits reuse hot switching: immediate while idle, next model round while running, or next full turn when queuing is unavailable. Effective parameters participate in the provider fingerprint, while `provider_scope` remains protocol + endpoint + model identity; effort, window, and history changes do not change thinking-block or signature ownership.
- `GET/PATCH /live/session_request_params` reads or updates the table. `model_config` broadcasts carry complete effective parameters; other instances synchronize display without writing back.

---

## 6. Generic Gateway Compatibility Knobs (Without Built-in Presets)

When connecting directly to custom proxies, aggregators, or local engines using the four standard protocol types (`chat-completions`, `responses`, `anthropic`, `gemini`), you can place the optional fields below flatly under `[provider_accounts.*]`, `[models.*]`, or `[providers.*]`. Model-level non-empty scalar fields override account-level ones, while `extra_headers` and `extra_body` merge by key:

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

## 7. Reload & Effective Semantics

Modifying `config.toml` **never requires restarting JeikCode**:
1. **Agent Auto-Reload**: Invoke the built-in tool `jeikcode_config(action="reload")` after saving edits.
2. **User Manual Reload**: Enter the `/reload` command in WebUI or TUI.
Reloaded models and configurations take effect immediately after the current turn completes and can be selected on the next turn.
