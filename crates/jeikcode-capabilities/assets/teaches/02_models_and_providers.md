# 02 - 模型与提供商配置指南 (Models & Providers)

配置文件路径：`~/.jeikcode/config.toml`（或 `$JEIKCODE_HOME/config.toml`）。

---

## 1. 语法规范与顶层标量位置

UI 语言在 CLI/TUI、daemon 与 WebUI 之间统一支持 11 种 locale（详见下方 `language` 可选值）。未配置语言时自动检测操作系统/终端语言并匹配（未识别回退 `en`）；显式选择与常见别名（如 `vi`、`zh`/`zh-CN`、`zh-TW`）在持久化时自动规范化。

1. **顶层标量必须置于文件最顶部**：
   `default_model`、`default_provider`、`language`、`auto_update` 等必须位于文件最开头，处于任何 `[table]` 表段之前。
2. **增量更新**：修改配置时请增量添加或编辑，保留用户现有的其他模型和 API Key。
3. **编码格式**：UTF-8（无 BOM）。

---

## 2. 推荐解耦配置架构（账号与模型分离）

通过 `provider_accounts` 定义凭据与 Base URL，在 `models` 中复用并声明具体模型参数：

```toml
# =============================================================================
# 顶层全局默认项（必须位于所有 [table] 之前）
# =============================================================================
default_model = "deepseek/v4-pro"
language = "en"                             # 全局语言："en" | "vi-VN" | "zh_CN" | "zh_TW" | "ja" | "ko" | "ru" | "fr" | "es" | "de" | "ar"（未配置自动检测，回退 en）

# =============================================================================
# 1. 账号连接 [provider_accounts.<account_id>]
# =============================================================================
[provider_accounts.deepseek]
provider = "deepseek"                       # 提供商标识
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"

[provider_accounts.custom-proxy]
provider = "chat-completions"               # 标准 OpenAI Chat Completions 协议（亦兼容 chat / openai-compatible 等历史写法）
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
base_url = "https://api.your-proxy.com/v1"

# =============================================================================
# 2. 模型档案 [models."<account_id>/<model_alias>"]
# =============================================================================
[models."deepseek/v4-pro"]
account = "deepseek"                        # 关联 provider_accounts
model = "deepseek-v4-pro"                   # 实际模型 ID（旗舰）
context_window = 1000000                    # 上下文窗口 Token 数（DeepSeek V4 支持 1M）
max_tokens = 384000                         # 最大输出 Token
reasoning_model = true                      # 声明为推理/深度思考模型
reasoning_history = "include"               # 思考历史是否在多轮中回传："exclude" | "include"
reasoning_effort = "max"                    # 思考强度："low" | "high" | "max"
reasoning_levels = ["low", "high", "max"]   # 循环切换档位列表

[models."deepseek/flash"]
account = "deepseek"
model = "deepseek-flash"                    # 实际模型 ID（高性价比快速档）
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
image_input = true                          # 开启图片直接输入（多模态视觉）
```

---

## 3. 单表直连配置（可选简易模式）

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

## 4. 核心参数与行为差异说明

| 参数名 | 类型 / 取值 | 详细行为与差异说明 |
| :--- | :--- | :--- |
| `context_window` | 整数 | 上下文总窗口 Token 预算（如 64000, 128000）。自动压缩阈值可在 `[coding]` 中通过 `compact_threshold` / `compact_max_tokens` 或 `/compact threshold` 调整；`max_tokens` 不参与上下文窗口统计。 |
| `max_tokens` | 整数 | **模型输出上限声明**（未配置时默认 64K），作为各协议的最大输出预算下发给上游模型，**不参与上下文统计**。 |
| `reasoning_model` | 布尔值 | 声明是否为深度推理模型（如 DeepSeek R1、o1、GLM-Zero 等）。 |
| **`reasoning_history`** | `"exclude"` \| `"include"` | **思考历史多轮回传控制**：<br>• `"exclude"`（WebUI / TUI 新增模型默认）：多轮对话中不把前序轮次的思考内容发回后端，节省 Token 并避免旧模型报错。<br>• `"include"`：在同协议同模型范围内保留并回传前序思考项；跨模型/协议不兼容时自动回退过滤。 |
| **`reasoning_effort`** | `"low"` \| `"medium"` \| `"high"` \| `"max"` | **推理深度档位**。用于 OpenAI、DeepSeek、Gemini 3+ 与 Claude 4.7+。 |
| `reasoning_levels` | 字符串数组 | TUI 界面中通过快捷键 `Ctrl+T` 循环切换思考强度的候选列表（如 `["low", "medium", "high", "max"]`）。 |
| **`thinking_budget`** | 整数 | **数值型思考 Token 预算**。Claude ≤4.6 设置 `thinking.budget_tokens`；Gemini 2.5 映射为 `thinkingBudget`（设为 `0` 关闭思考），**绝不抬升 `max_tokens`**。Claude 4.7+、Gemini 3+、OpenAI、Responses 不使用该字段。 |
| `thinking_enabled` | 布尔值 | 显式思考开关。Claude 未指定时跟随 budget；Gemini 2.5 与 3+ 默认开启思考。 |
| **`image_input`** | 布尔值 | 别名 `supports_vision`。设为 `true` 允许模型直接输入图片；纯文本模型可配合顶层 `vision_preprocessor_provider = "xxx"` 自动调用视觉模型 OCR 提取文本后代答。 |
| `skip_tls_verify` | 布尔值 | 设为 `true` 在内网自建代理或自签证书网关下跳过 TLS 证书合法性检查。 |

---

## 5. 通用第三方网关兼容旋钮

对接自建代理、聚合网关或本地推理引擎时，可在 `[provider_accounts.*]`、`[models.*]` 或 `[providers.*]` 下直接平铺配置以下可选字段（模型级非空字段覆盖账号级，`extra_headers` / `extra_body` 按键合并）：

| 参数名 | 类型 / 取值 | 适用协议与行为说明 |
| :--- | :--- | :--- |
| `coalesce_system` | 布尔值 | **系统提示词合并开关**（`chat-completions`）：`false`（默认）保留多条独立 `system` 消息以命中前缀 KV 缓存；`true` 合并连续首部 `system` 消息并折叠中间 `system` 消息，兼容不支持多 `system` 的网关。 |
| `supports_strict_mode` | 布尔值 | **工具 `strict` 字段开关**（`chat-completions` / `responses`）：是否在工具定义上发送 `strict: false`。默认遵循协议适配并在遇到 `strict` 400 拒收时会话内自动降级重发。 |
| `send_sampling_params` | 布尔值 | **采样参数开关**（`anthropic` / `gemini`）：控制是否在非思考模式下发送 `temperature` 等采样参数；Anthropic 默认 `false`，部分兼容网关需要显式开启或关闭。 |
| `stream_usage` | 布尔值 | **流式用量统计开关**（`chat-completions`）：默认 `true`（发送 `stream_options.include_usage = true`）；老旧代理不识别 `stream_options` 时会自适应关闭，也可直接设为 `false`。 |
| `max_tokens_field` | `"max_tokens"` \| `"max_completion_tokens"` | **输出上限字段名覆盖**（`chat-completions`）：未设置时对 `o1`/`o3`/`o4`/`gpt-5*` 系列自动用 `max_completion_tokens`（遇 400 会话内自动互换重试），其它模型用 `max_tokens`。 |
| `auth_mode` | `"x-api-key"` \| `"bearer"` \| `"both"` \| `"none"` | **Anthropic 协议鉴权头格式**：默认为 `x-api-key`（OpenRouter / 部分第三方 Anthropic 网关需 `bearer` 或 `both`；本地免密代理可设 `none` 或留空 `api_key`）。 |
| `tool_schema_sanitizer` | `"default"` \| `"gemini"` \| `"moonshot"` \| `"none"` | **工具参数 Schema 投影方言**：未设置时按协议/模型族自动选择；代理转发跨模型后端时可手动指定或设为 `"none"`（仅归一化顶层 `object`）。 |
| `extra_headers` | TOML 内联表或子表 | 附加到每条出站 HTTP 请求的自定义 Header（如 `{ "HTTP-Referer" = "https://example.com", "X-Title" = "JeikCode" }`）。 |
| `extra_body` | TOML 内联表或子表 | 合并到请求体顶层的自定义 JSON 对象（如 `{ provider = { order = ["anthropic"] } }`）。**注意**：若在同一配置段内同时使用表格式 `[...extra_headers]` / `[...extra_body]`，请把同段其余标量字段写在子表之前，或使用 `{ ... }` 内联表语法。 |

---

> 修改 `config.toml` 后调用 `jeikcode_config(action="reload")` 或输入 `/reload` 生效，无需重启进程（热重载总览详见 `00`）。
