# 05 - 工具与超时配置指南

配置文件路径：`~/.jeikcode/config.toml`。

---

## 1. 命令工具超时与空闲探测配置 (`[tools.bash]`)

```toml
[tools.bash]
max_timeout_secs = 1800         # 子进程硬上限（秒，默认 1800 = 30 分钟），到期强制终止
default_timeout_secs = 120      # 终端 !cmd 省略超时参数时的默认超时（秒）
silent_kill_secs = 60           # 短命令复查间隔（秒，0 为关闭复查）
second_levell_secs = 120        # 升档长任务后的空闲等待窗口（秒）
long_bash_command_keyword = []  # 长任务关键词列表（如 ["build", "test"]），匹配后豁免空闲复查
```

---

## 2. 进程内短超时预算 (`[tools.timeouts]` & `[mcp.session]`)

控制内部检索、HTTP、Skill 模板、钩子与会话级 MCP 的超时预算（与 bash 硬寿命隔离）：

```toml
[tools.timeouts]
search_secs = 20            # grep / glob 遍历超时（秒，默认 20；工作区内外统一默认 20，显式配置优先）
web_connect_secs = 12       # HTTP 连接超时（秒）
web_request_secs = 72       # web_fetch / web_search 请求单次超时（秒）
mcp_secs = 180              # MCP 单次工具调用超时（秒）
skill_cmd_secs = 40         # Skill 模板命令超时（秒）
hook_secs = 30              # Hook 钩子执行超时（秒）
fs_gate_secs = 36           # 权限校验与路径解析超时（秒）

[mcp.session]
idle_ttl_secs = 600         # scope="session" 的 MCP 进程闲置回收超时（秒，默认 10 分钟；0 为关闭回收）
```

---

## 3. 工具输出白名单配置 (`[tools.tool_output]`)

配置免折叠的工具白名单（输出直接完整保留）；旧版 `max_bytes` / `terminal_max_bytes` 已由动态治理取代，不再从 `config.toml` 读取：

```toml
[tools.tool_output]
# max_bytes / terminal_max_bytes 已废弃，不再从 config.toml 读取
no_fold_tools = [               # 白名单工具列表：输出原样保留，不参与折叠
    "code_explore",
    "web_search"
]
```

- 仅用于临时调试覆盖时，仍支持环境变量：`JEIKCODE_TOOL_OUTPUT_THRESHOLD_BYTES`、`JEIKCODE_TOOL_OUTPUT_TERMINAL_THRESHOLD_BYTES`。

---

## 4. 任务清单策略 (`[tools.todo]`)

```toml
[tools.todo]
enabled = true                  # 是否开启任务清单机制（支持环境变量 JEIKCODE_TODO 覆盖）
eager = "auto"                  # 积极度："auto" (按需识别) | "preferred" (高频提醒) | "always" (首轮强制创建)
```

---

## 5. 会话轮次与流式超时 (`[coding]`)

```toml
[coding]
max_rounds = 0                  # 单会话模型思考交互最大轮次（0 表示无限制，默认；>0 触限时进入软着陆总结）
connect_timeout_secs = 10       # TCP/TLS 建连
open_timeout_secs = 180         # 等 HTTP 响应头（TTFB），不截断流式 body
ttft_secs = 180                 # 首个思考/正文/工具 token（别名 first_token_timeout_secs）
transition_secs = 360           # 思考结束到正文/工具首字
streaming_sliding_secs = 360    # 相邻业务 token 滑动窗口
first_token_timeout_retries = 6 # 首 Token 超时后自动重试次数
compact_threshold = 0.88        # 自动大压缩水位比例（默认 0.88；>= 1.0 关闭按比例触发）
# compact_max_tokens = 350000   # 可选固定自动压缩 Token 上限（取与比例换算值中更严格的一方）
```

环境变量覆盖：`JEIKCODE_CONNECT_TIMEOUT_SECS`、`JEIKCODE_OPEN_TIMEOUT_SECS`、`JEIKCODE_TTFT_SECS`（或 `JEIKCODE_FIRST_TOKEN_TIMEOUT_SECS`）、`JEIKCODE_TRANSITION_SECS`、`JEIKCODE_STREAMING_SECS`（或 `JEIKCODE_STREAM_TIMEOUT_SECS`）。超时项设为 `0` 表示关闭该档计时。

---

## 6. 子代理并发控制 (`[subagent]`)

```toml
[subagent]
max_concurrent = 0              # 最大并发子代理数（0 表示不限制，默认；>0 表示上限）
max_rounds = 300                # 每个子代理最大交互轮次（默认 300；0 表示无限制）
```

---

## 7. 网络代理 (`[network.proxy]`)

```toml
[network.proxy]
mode = "follow_system"          # 模式："follow_system" (跟随系统) | "default_proxy" | "no_proxy"
# http = "http://127.0.0.1:7890"
# https = "http://127.0.0.1:7890"
```

---

## 8. 中断保护与界面配置

```toml
# 顶层标量配置（必须在所有 [table] 之前）
keep_interrupted_context = true # 按 Ctrl+C 中断时保留已生成上下文，方便无缝续接（WebUI / HTTP 回合始终开启）

[ui]
theme = "auto"                  # 终端主题："auto" | "dark" | "light"
ai_session_naming = true        # 异步通过 AI 自动生成会话标题
```

---

> 修改 `config.toml` 后调用 `jeikcode_config(action="reload")` 或输入 `/reload` 生效，无需重启进程（热重载总览详见 `00`）。
