# 05 - Tools and Timeouts Guide

Config file: `~/.jeikcode/config.toml`. Call `jeikcode_config(action="reload")` or run `/reload` after edits.

## Command & Tool Timeouts

```toml
[tools.bash]
max_timeout_secs = 3600           # Child process hard limit in seconds, default 3600
pty_pulse_interval_secs = 30      # Interactive terminal check interval, default 30, range 5-240

[tools.timeouts]
search_secs = 30                  # grep / glob timeout
web_request_secs = 72             # web_fetch / web_search request timeout
mcp_secs = 180                    # Single MCP call timeout
skill_cmd_secs = 40               # Skill template command timeout
hook_secs = 30                    # Hook execution timeout
fs_gate_secs = 36                 # Permission check and path resolution timeout

[mcp.session]
idle_ttl_secs = 600               # Idle timeout for scope="session" MCP, 0 disables
```

## Output Allowlist & Web Search

```toml
[tools.tool_output]
no_fold_tools = ["code_explore", "web_search"]   # Tools returned without folding

[web_search]
provider = "exa"                  # "exa" or "duckduckgo"
# api_key = ""                    # Optional; EXA_API_KEY env var takes precedence
```

Env overrides: `JEIKCODE_TOOL_OUTPUT_THRESHOLD_BYTES`, `JEIKCODE_TOOL_OUTPUT_TERMINAL_THRESHOLD_BYTES`.

MCP output uses the general tool budget and has no separate threshold. Set `no_fold_tools` to `mcp_call` to exempt all MCP output, or use a real tool name such as `mcp__rea__analyze_function` to exempt only that tool.

## Streaming Timeouts & Auto-Compaction

```toml
[coding]
connect_timeout_secs = 10         # TCP/TLS connect timeout
open_timeout_secs = 240           # HTTP response header timeout
ttft_secs = 240                   # First token timeout, alias first_token_timeout_secs
transition_secs = 360             # Phase transition and long preparation timeout
streaming_sliding_secs = 360      # Sliding gap between consecutive tokens
first_token_timeout_retries = 20  # Max retries per round, 0 disables
compact_threshold = 0.88          # Auto-compaction ratio threshold, >= 1.0 disables
```

Set a timeout to `0` to disable it. Env overrides: `JEIKCODE_CONNECT_TIMEOUT_SECS`, `JEIKCODE_OPEN_TIMEOUT_SECS`, `JEIKCODE_TTFT_SECS`, `JEIKCODE_FIRST_TOKEN_TIMEOUT_SECS`, `JEIKCODE_TRANSITION_SECS`, `JEIKCODE_STREAMING_SECS`, `JEIKCODE_STREAM_TIMEOUT_SECS`.

## Subagent, Proxy & UI

```toml
[subagent]
max_rounds = 300                  # Max rounds per subagent, 0 unlimited

[network.proxy]
mode = "follow_system"            # "follow_system" | "default_proxy" | "no_proxy"
# http = "http://127.0.0.1:7890"
# https = "http://127.0.0.1:7890"

keep_interrupted_context = true   # Keep generated context after Ctrl+C

[ui]
theme = "auto"                    # "auto" | "dark" | "light"
ai_session_naming = true          # Auto-generate session titles
```
