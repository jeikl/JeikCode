# 02 - 模型与提供商配置指南

配置文件：`~/.jeikcode/config.toml` 或 `$JEIKCODE_HOME/config.toml`。修改后调用 `jeikcode_config(action="reload")` 或输入 `/reload` 生效。

## 提供商、协议、账号与端点

- **提供商（Provider）**：厂商身份。当前仅内置 `custom`；其他提供商由发行版或宿主显式注册。
- **协议（Protocol）**：`chat-completions`、`responses`、`anthropic`、`gemini`，与提供商身份解耦。
- **账号（Account）**：保存 API Key、TLS 与兼容参数，可被多个端点共享。
- **端点（Endpoint）**：`account + protocol + base_url`。同一账号/Key 可同时用于多个协议或地址。
- **模型（Model）**：引用账号，可选具体端点；未选端点时跟随账号默认端点。

TUI、WebUI 与 VS Code 使用同一份后端目录和 Setup 服务，不各自维护厂商列表。切换协议或地址会直接保存，不自动探活；是否可用由用户通过模型探测或实际发消息验证。

## 配置示例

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
# 不写 context_window 时使用模型能力推荐，再回退协议默认值。
reasoning_model = true
reasoning_history = "include"
reasoning_effort = "high"
image_input = true
extra_headers = { "X-Title" = "JeikCode" }
extra_body = { provider = { order = ["openai"] } }
```

## 参数作用

| 参数 | 作用 |
| :--- | :--- |
| `default_model` | 当前默认模型的选择 ID |
| `provider_accounts.*.provider` | 提供商身份；新配置通常为 `custom` |
| `provider_accounts.*.protocol` | 账号默认协议，可被端点覆盖 |
| `provider_accounts.*.default_endpoint` | 账号默认端点 ID |
| `provider_accounts.*.api_key` | 账号 API Key，可被多个端点共享 |
| `provider_endpoints.*.account` | 端点所属账号 |
| `provider_endpoints.*.protocol` | 端点协议 |
| `provider_endpoints.*.base_url` | 端点地址 |
| `models.*.account` | 模型所属账号 |
| `models.*.endpoint` | 可选的具体端点；留空跟随账号默认端点 |
| `context_window` | 显式上下文窗口；省略时按模型能力推荐解析 |
| `max_tokens` | 最大输出 Token 数，默认 `65536` |
| `reasoning_model` | 标记为推理模型 |
| `reasoning_history` | 多轮是否回传前序思考 |
| `reasoning_effort` | 当前推理深度 |
| `reasoning_levels` | TUI `Ctrl+T` 循环切换的档位列表 |
| `thinking_budget` | Claude ≤4.6 与 Gemini 2.5 的思考 Token 预算，`0` 关闭 |
| `thinking_enabled` | 显式思考开关 |
| `image_input` | 允许直接输入图片，别名 `supports_vision` |
| `video_input` | 允许直接输入视频，别名 `supports_video` |
| `audio_input` | 允许直接输入音频，别名 `supports_audio` |
| `rich_media_input` | 允许直接输入 PDF/文档/富媒体，别名 `supports_rich_media` |
| `skip_tls_verify` | 跳过 TLS 证书校验 |
| `vision_preprocessor_provider` | 顶层键，指定纯文本主模型的视觉 OCR 模型 |
| `evaluator_provider` | 顶层键，指定 `/goal` 评估模型 |

## 旧版配置兼容

旧版 `[providers.*]` 配置继续可用，不会自动迁移，也不会改变旧模型选择 ID。读取时通过临时账号/模型投影接入新解析链；只有用户显式编辑或新增端点时才物化为新配置。

## 网关兼容参数

以下字段可放在 `[provider_accounts.*]`、`[provider_endpoints.*]` 或 `[models.*]` 下；模型级覆盖端点级，端点级覆盖账号级：

| 参数 | 作用 |
| :--- | :--- |
| `coalesce_system` | 合并多条 `system` 消息，默认 `false` |
| `supports_strict_mode` | 控制工具定义是否发送 `strict: false` |
| `send_sampling_params` | 控制非思考模式下是否发送采样参数 |
| `stream_usage` | 控制是否发送 `stream_options.include_usage = true`，默认 `true` |
| `max_tokens_field` | 覆盖 `chat-completions` 输出上限字段名，`max_tokens` 或 `max_completion_tokens` |
| `auth_mode` | Anthropic 鉴权头格式，`x-api-key` / `bearer` / `both` / `none` |
| `tool_schema_sanitizer` | 工具参数 Schema 方言，`default` / `gemini` / `moonshot` / `none` |
| `full_url` | 将 `base_url` 作为完整请求 URL 原样使用，不自动补全协议路径或版本前缀（启用后无法拉取上游 `/models` 列表，需手动录入模型 ID） |
| `prompt_cache_ttl` | 可选请求级缓存 TTL（默认不发送）：`"24h"` 写入 `prompt_cache_retention`，其余值（如 `"12h"`）写入 `prompt_cache_options.ttl` |
| `extra_headers` | 附加自定义 HTTP Header |
| `extra_body` | 合并到请求体顶层的自定义字段 |
