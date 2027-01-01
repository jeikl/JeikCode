# 05 - 工具与超时配置指南

配置文件：`~/.jeikcode/config.toml`。修改后调用 `jeikcode_config(action="reload")` 或输入 `/reload` 生效。

## 命令与工具超时

```toml
[tools.bash]
max_timeout_secs = 3600           # 子进程硬上限，默认 3600 秒
pty_pulse_interval_secs = 30      # 交互终端默认巡视间隔，默认 30 秒，范围 5–240

[tools.timeouts]
search_secs = 30                  # grep / glob 超时
web_request_secs = 72             # web_fetch / web_search 单次超时
mcp_secs = 180                    # MCP 单次调用超时
skill_cmd_secs = 40               # Skill 模板命令超时
hook_secs = 30                    # Hook 执行超时
fs_gate_secs = 36                 # 权限校验与路径解析超时

[mcp.session]
idle_ttl_secs = 600               # scope="session" MCP 闲置回收时间，0 关闭
```

## 输出免折叠与联网搜索

```toml
[tools.tool_output]
no_fold_tools = ["code_explore", "web_search"]   # 原样保留输出的工具列表

[web_search]
provider = "exa"                  # "exa" 或 "duckduckgo"
# api_key = ""                    # 可选，EXA_API_KEY 环境变量优先
```

环境变量覆盖：`JEIKCODE_TOOL_OUTPUT_THRESHOLD_BYTES`、`JEIKCODE_TOOL_OUTPUT_TERMINAL_THRESHOLD_BYTES`。

MCP 输出使用通用工具预算，不单独设置阈值。`no_fold_tools` 可填写 `mcp_call` 豁免全部 MCP 输出，也可填写真实工具名（如 `mcp__rea__analyze_function`）只豁免指定工具。

## 流式超时与自动压缩

```toml
[coding]
connect_timeout_secs = 10         # TCP/TLS 建连超时
open_timeout_secs = 240           # 等待 HTTP 响应头超时
ttft_secs = 240                   # 首 token 超时，别名 first_token_timeout_secs
transition_secs = 360             # 阶段切换与长准备超时
streaming_sliding_secs = 360      # 相邻 token 滑动超时
first_token_timeout_retries = 20  # 每轮最大自动重试次数，0 禁用
compact_threshold = 0.88          # 自动压缩比例阈值，>= 1.0 关闭
```

超时项设为 `0` 表示关闭。环境变量覆盖：`JEIKCODE_CONNECT_TIMEOUT_SECS`、`JEIKCODE_OPEN_TIMEOUT_SECS`、`JEIKCODE_TTFT_SECS`、`JEIKCODE_FIRST_TOKEN_TIMEOUT_SECS`、`JEIKCODE_TRANSITION_SECS`、`JEIKCODE_STREAMING_SECS`、`JEIKCODE_STREAM_TIMEOUT_SECS`。

## 子代理、代理与界面

```toml
[subagent]
max_rounds = 300                  # 子代理最大轮次，0 无限制

[network.proxy]
mode = "follow_system"            # "follow_system" | "default_proxy" | "no_proxy"
# http = "http://127.0.0.1:7890"
# https = "http://127.0.0.1:7890"

keep_interrupted_context = true   # Ctrl+C 中断时保留已生成上下文

[ui]
theme = "auto"                    # "auto" | "dark" | "light"
ai_session_naming = true          # 自动生成会话标题
```
