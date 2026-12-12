# 02 - 模型与提供商配置指南 (Models & Providers)

配置文件路径：`~/.jeikcode/config.toml`（或 `$JEIKCODE_HOME/config.toml`）。

---

## 1. 语法规范与顶层标量位置

UI 语言在 CLI/TUI、daemon 与 WebUI 之间统一支持 11 种语言：`en` (English)、`vi-VN` (Tiếng Việt)、`zh_CN` (简体中文)、`zh_TW` (繁體中文)、`ja` (日本語)、`ko` (한국어)、`ru` (Русский)、`fr` (Français)、`es` (Español)、`de` (Deutsch)、`ar` (العربية)。未配置语言的初次启动时，会自动检测操作系统/终端环境语言并匹配；若未识别或不受支持，统一回退至 `en`。用户显式选择将严格保留；输入别名（如 `vi`、`zh`/`zh-CN`、`zh-TW`）在持久化时自动规范化。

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
provider = "deepseek"                       # 内置预设 ID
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

## 4. 内置预设提供商 ID 与通信协议

### 4.1 内置预设 ID (`provider` / `type`)
| 预设 ID | 厂商 / 平台 | 协议类型 | 默认 Base URL | 默认环境变量 Key |
| :--- | :--- | :--- | :--- | :--- |
| `deepseek` | DeepSeek | OpenAI 兼容 | `https://api.deepseek.com/v1` | `DEEPSEEK_API_KEY` |
| `zhipu` | 智谱 AI (GLM) | OpenAI 兼容 | `https://open.bigmodel.cn/api/paas/v4` | `ZHIPUAI_API_KEY` |
| `aliyun` | 阿里百炼 | OpenAI 兼容 | `https://dashscope.aliyuncs.com/compatible-mode/v1` | `DASHSCOPE_API_KEY` |
| `siliconflow` | 硅基流动 | OpenAI 兼容 | `https://api.siliconflow.cn/v1` | `SILICONFLOW_API_KEY` |
| `volcengine` | 火山引擎 | OpenAI 兼容 | `https://ark.cn-beijing.volces.com/api/v3` | `ARK_API_KEY` |
| `moonshot` | 月之暗面 Kimi | OpenAI 兼容 | `https://api.moonshot.cn/v1` | `MOONSHOT_API_KEY` |
| `minimax` | MiniMax | OpenAI 兼容 | `https://api.minimaxi.com/v1` | `MINIMAX_API_KEY` |
| `openrouter` | OpenRouter | OpenAI 兼容 | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` |
| `openai` | OpenAI | OpenAI 兼容 | `https://api.openai.com/v1` | `OPENAI_API_KEY` |
| `anthropic` | Anthropic Claude | Anthropic Messages | `https://api.anthropic.com` | `ANTHROPIC_API_KEY` |
| `gemini` | Google Gemini | Gemini generateContent | `https://generativelanguage.googleapis.com/v1beta` | `GEMINI_API_KEY` |

### 4.2 标准协议类型 (`provider` / `type`，不区分大小写)
新配置默认保存为以下四种标准协议标识，同时继续兼容历史字段与常见别名（均不区分大小写）：
- `chat-completions`（简写 `chat`，兼容旧版 `openai` / `openai-compatible` / `openai-compat` / `completions`）：标准 OpenAI Chat Completions 接口，`base_url` 需含 `/v1`。
- `responses`（兼容旧版 `responses-compatible` / `openai-responses`）：OpenAI Responses 新接口（`POST /v1/responses`）。
- `anthropic`（兼容旧版 `anthropic-compatible` / `anthropic-messages` / `claude`）：Anthropic Messages 接口。
- `gemini`（兼容旧版 `gemini-compatible` / `google-gemini` / `gemini-generatecontent`）：Google Gemini 原生流式接口。

---

## 5. 核心参数与行为差异说明

| 参数名 | 类型 / 取值 | 详细行为与差异说明 |
| :--- | :--- | :--- |
| `context_window` | 整数 | 上下文总窗口 Token 限制（如 64000, 128000）。压缩水位 = 窗口 − 20K 固定缓冲（**输出上限不参与计算**）；自动压缩默认在**水位的 90%**（可在 `[coding]` 中通过 `compact_threshold` / `compact_max_tokens` 或 `/compact threshold` 调整）触发——上下文在窗口内动态增长。 |
| `max_tokens` | 整数 | **模型输出能力声明**（面板档位：32K / 64K / 128K / 256K / 384K / 自定义；未配置时默认 64K），作为各协议的 max budget 原样下发给模型，模型真实输出以实际生成为准。**完全不参与上下文统计与压缩水位计算**。 |
| `reasoning_model` | 布尔值 | 声明是否为深度推理模型（如 DeepSeek R1、o1、GLM-Zero 等）。 |
| **`reasoning_history`** | `"exclude"` \| `"include"` | **思考历史多轮回传控制**：<br>• `"exclude"`（WebUI / TUI 新增模型默认）：多轮对话中不把前序轮次的 `<think>` 内容发回后端，节省 Token 并避免旧模型报错。<br>• `"include"`：保留并原样回传同协议同模型的思考项与签名锚点（`encrypted_content` / `signature` / `thoughtSignature` / `raw_item`）；跨模型/跨协议切换遇 400/422 时会自动瞬态剥离并记住拒绝范围，切回原模型自动无损恢复。未显式配置时，Responses / Gemini 等协议仍按运行时兼容策略处理。 |
| **`reasoning_effort`** | `"low"` \| `"medium"` \| `"high"` \| `"max"` | **推理深度档位**。用于 OpenAI、DeepSeek、Gemini 3+（自动映射为 `thinkingLevel: LOW/MEDIUM/HIGH`），以及 Claude 4.7+（adaptive + `output_config.effort`）。 |
| `reasoning_levels` | 字符串数组 | TUI 界面中通过快捷键 `Ctrl+T` 循环切换思考强度的候选列表（如 `["low", "medium", "high", "max"]`）。 |
| **`thinking_budget`** | 整数 | **数值型思考 Token 预算**。Claude ≤4.6 设置 `thinking.budget_tokens`；Gemini 2.5 映射为 `thinkingBudget`（设为 0 关闭思考）。预算只会向下夹取（始终保留 1024 答案空间），**绝不抬升 `max_tokens`**。Claude 4.7+、Gemini 3+、OpenAI、Responses 不使用该字段。 |
| `thinking_enabled` | 布尔值 | 显式思考开关。Claude 未指定时跟随 budget；Gemini 2.5 与 3+ 默认开启思考。 |
| **`image_input`** | 布尔值 | 别名 `supports_vision`。设为 `true` 允许模型直接输入图片。纯文本模型若设为 `false`，可配置顶层 `vision_preprocessor_provider = "xxx"` 自动调用该视觉模型 OCR 提取文本后代答。 |
| `skip_tls_verify` | 布尔值 | 设为 `true` 在内网自建代理或自签证书网关下跳过 TLS 证书合法性检查。 |

### 5.1 刷新模型时的能力推荐

在 TUI `/provider` 或 WebUI 的模型配置表单中点击“刷新”后，JeikCode 只会为**当前选中的 Model ID**查询一次能力推荐；从候选列表选中模型、手动输入后确认（WebUI 失焦 / TUI Enter）也会触发。查询是纯本地的，不会为能力元数据额外请求网络。

推荐按以下优先级合并：**厂商本次列表声明 → models.dev 跨厂商投票 → ID 归一化命中 → 家族/名称推断 → 未知**。每项都会标注来源；未知字段保持原默认值，不会被伪装成推荐。推荐只用于预填新增表单或展示提示，**不会自动写回配置**；编辑已有模型时只显示推荐值，用户确认保存后才生效。用户手动改过的字段不会被后续查询覆盖。

### 5.2 会话临时请求参数

WebUI 模型选择框中每个模型旁的紧凑上下文编辑器，以及思考强度菜单 `Max` 下方的“思考历史回传”，修改的都是**当前会话 + 当前提供商模型**的临时请求参数：

- 临时参数按会话持久化到会话目录的 `<id>.request.json`，daemon 重启后仍保留；删除会话时一并删除。
- 临时表只记录用户显式修改过的字段，**绝不写回 `config.toml` 或模型默认值**。
- 请求与模型切换统一把临时表合成为不可空的有效参数：上下文窗口未临时设置时使用模型配置；思考历史未临时设置时使用模型配置，仍未设置时由现有协议策略解析为 `include` 或 `exclude`。
- 上下文预设为 `256K / 512K / 1M / 2M / 自定义 Tokens`，与模型设置共用同一控件；`回传 / 不回传` 也与模型设置共用二值控件。
- 不同会话、不同提供商互相隔离；切回原模型恢复该模型的临时值。模型 ID 改变后，旧模型的临时参数不会误套到新模型。
- 修改当前模型参数复用现有热切换：空闲立即重装，运行中在下一小轮生效，无法热切时在下一完整回合生效。Provider 指纹包含有效临时参数，但 `provider_scope` 仍只表示协议、端点和模型身份；强度、窗口与历史策略变化不会改变思考块及签名的模型归属。
- `GET/PATCH /live/session_request_params` 读取或修改临时表；`model_config` 广播携带完整有效参数，其他实例只同步显示，不回写后端。

---

## 6. 通用第三方网关兼容旋钮（无内置预设时）

当直接选用四种标准协议（`chat-completions` / `responses` / `anthropic` / `gemini`）对接未内置的自建代理、聚合网关或本地推理引擎时，可在 `[provider_accounts.*]`、`[models.*]` 或 `[providers.*]` 下直接平铺配置以下可选字段（模型级非空字段覆盖账号级，`extra_headers` / `extra_body` 按键合并）：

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

## 7. 配置重载与生效方式

修改 `config.toml` 后**无需重启 JeikCode**：
1. **Agent 自动重载**：修改配置后直接调用内置工具 `jeikcode_config(action="reload")`。
2. **用户手动重载**：在 WebUI 或 TUI 输入 `/reload` 命令。
重载后，新模型与配置将在当前回合结束后生效，下一轮对话即可直接选用。
