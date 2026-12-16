# AI快速配置

JeikCode 支持非常丰富的自定义配置，包括模型配置、MCP 服务、Agent Skills 技能库、工具超时控制及安全策略等。系统同时支持 **AI 自动配置** 与 **手动配置** 两种方式：

- **方式一：AI 自动配置（强烈推荐）**：在系统初始化完成后，你完全不需要死记硬背复杂的 TOML 语法，直接在终端或 WebUI 中向 JeikCode 用自然语言说明你的配置需求即可（例如：“帮我配置 DeepSeek 的 API Key 为 sk-xxx，并设为默认模型” 或 “帮我挂载 Chrome DevTools MCP 服务”）。AI 会调用底层能力自动帮你写入配置文件，并执行即时热重载（Hot-Reload），无需重启即可生效！
- **方式二：手动配置**：如果你更喜欢手动精细控制，以下是 JeikCode 的核心配置文件与数据存储位置：`~/.jeikcode`。

---

## 1. 核心配置与数据存储位置 (`~/.jeikcode`)

JeikCode 的核心配置文件与持久化数据统一保存在用户主目录下：
- **Linux / macOS**: `~/.jeikcode/config.toml`（或 `$JEIKCODE_HOME/config.toml`）
- **Windows**: `C:\Users\<用户名>\.jeikcode\config.toml`

`~/.jeikcode` 目录的主要资产包括：
- `config.toml`：核心配置文件（模型凭据、全局默认参数、超时控制）
- `mcp.json`：全局 MCP (Model Context Protocol) 服务挂载配置
- `skills/`：全局自定义 Agent Skills 技能库
- `teaches/`：内置系统指南知识库（供 AI 查阅与自愈）

---

## 2. 全局通用配置项

```toml
# =============================================================================
# 顶层全局默认配置（必须在文件最顶部）
# =============================================================================
default_model = "deepseek/flash"                 # 默认启动时加载的模型
language = "zh-CN"                             # 界面与交互语言
auto_update = false                            # 自动更新，默认为关闭
keep_interrupted_context = true                # 中断/取消回合时是否保留已产生的部分上下文
```

---

## 3. 命令与工具超时配置（`[tools.bash]` & `[tools.timeouts]`）

用于控制子进程生命周期与内置工具的精细超时预算：

```toml
[tools.bash]
default_timeout_secs = 120                     # 终端 !cmd 省略超时参数时的默认超时（秒）
max_timeout_secs = 3600                        # 所有派生子进程的硬寿命上限（秒）

[tools.timeouts]
search_secs = 20                               # grep / glob 检索遍历超时（秒）
web_request_secs = 72                          # web_fetch / web_search 网络请求超时（秒）
mcp_secs = 180                                 # MCP 工具单次调用超时（秒）
```

---

## 4. 网络安全策略（`[security.network]`）

用户与管理员可在 `config.toml` 或 **系统设置** 界面中配置 `[security.network]`，精细控制出站 SSRF 防护与内网访问边界：

```toml
[security.network.web_fetch]
mode = "strict"           # "strict"（默认）| "local" | "custom"
allow_loopback = false
allow_private = false
allow_link_local = false
allow_cgnat = false

[security.network.upstream_models]
mode = "local"            # "local"（默认，支持 Ollama/vLLM）| "strict" | "custom"
allow_loopback = true
allow_private = true
allow_link_local = false
allow_cgnat = true
```

| 模式 | 回环地址 | 私有内网（RFC1918 / ULA） | 链路本地 | 非元数据 CGNAT | 云元数据端点 |
| --- | --- | --- | --- | --- | --- |
| `strict` | 拦截 | 拦截 | 拦截 | 拦截 | 始终拦截 |
| `local` | 允许 | 允许 | 拦截 | 允许 | 始终拦截 |
| `custom` | 按开关 | 按开关 | 按开关 | 按开关 | 始终拦截 |

> 无论选择何种模式，云元数据端点（`169.254.169.254`、`169.254.170.2`、`100.100.100.200`、`fd00:ec2::254`、`metadata.google.internal`、`metadata.goog`、`instance-data`）、凭据隔离、DNS 固定（Pinning）与重定向拦截都会始终强制生效。

---

## 5. 更多专项配置指引

JeikCode 将各项能力的配置进行了模块化解耦，你可以前往专门的配置板块深入了解：

- **[模型配置](/zh/guide/login)**：配置供应商账号 (`provider_accounts`) 与模型档案 (`models`)、推理思考参数与视觉代答；
- **[MCP (模型上下文协议)](/zh/advanced/mcp)**：连接外部数据库、浏览器自动化与本地工具服务；
- **[Skills 技能系统](/zh/advanced/skills)**：编写与管理专有业务工作流与 Prompt 模板。
