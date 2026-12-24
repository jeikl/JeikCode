# 02 - 模型与提供商配置指南

配置文件：`~/.jeikcode/config.toml` 或 `$JEIKCODE_HOME/config.toml`。修改后调用 `jeikcode_config(action="reload")` 或输入 `/reload` 生效。

## 配置示例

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

## 参数作用

| 参数 | 作用 |
| :--- | :--- |
| `language` | 全局界面语言；支持 `en`、`vi-VN`、`zh_CN`、`zh_TW`、`ja`、`ko`、`ru`、`fr`、`es`、`de`、`ar` |
| `context_window` | 上下文总窗口 Token 数 |
| `max_tokens` | 最大输出 Token 数，默认 `65536` |
| `reasoning_model` | 标记为推理模型 |
| `reasoning_history` | 多轮是否回传前序思考 |
| `reasoning_effort` | 当前推理深度 |
| `reasoning_levels` | TUI `Ctrl+T` 循环切换的档位列表 |
| `thinking_budget` | Claude ≤4.6 与 Gemini 2.5 的思考 Token 预算，`0` 关闭 |
| `thinking_enabled` | 显式思考开关 |
| `image_input` | 允许直接输入图片，别名 `supports_vision` |
| `skip_tls_verify` | 跳过 TLS 证书校验 |
| `vision_preprocessor_provider` | 顶层键，指定纯文本主模型的视觉 OCR 模型 |
| `evaluator_provider` | 顶层键，指定 `/goal` 评估模型 |

## 网关兼容参数

以下字段可放在 `[provider_accounts.*]` 或 `[models.*]` 下，模型级覆盖账号级：

| 参数 | 作用 |
| :--- | :--- |
| `coalesce_system` | 合并多条 `system` 消息，默认 `false` |
| `supports_strict_mode` | 控制工具定义是否发送 `strict: false` |
| `send_sampling_params` | 控制非思考模式下是否发送采样参数 |
| `stream_usage` | 控制是否发送 `stream_options.include_usage = true`，默认 `true` |
| `max_tokens_field` | 覆盖 `chat-completions` 输出上限字段名，`max_tokens` 或 `max_completion_tokens` |
| `auth_mode` | Anthropic 鉴权头格式，`x-api-key` / `bearer` / `both` / `none` |
| `tool_schema_sanitizer` | 工具参数 Schema 方言，`default` / `gemini` / `moonshot` / `none` |
| `extra_headers` | 附加自定义 HTTP Header |
| `extra_body` | 合并到请求体顶层的自定义字段 |
