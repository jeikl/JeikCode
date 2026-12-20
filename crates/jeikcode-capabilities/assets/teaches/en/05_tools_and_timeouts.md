# 05 - Tools and Timeouts Configuration Guide

Configuration file path: `~/.jeikcode/config.toml`.

---

## 1. Command Timeouts (`[tools.bash]`)

```toml
[tools.bash]
max_timeout_secs = 3600         # Hard ceiling for child processes (seconds, default 3600 = 60 mins)
pty_pulse_interval_secs = 30     # Interactive terminal default check interval (seconds, default 30, range 5-240)
```

---

## 2. In-Process Short Timeout Budgets (`[tools.timeouts]` & `[mcp.session]`)

Controls granular timeouts for internal searches, HTTP requests, Skill templates, hooks, and session-scoped MCP processes (isolated from bash hard limits):

```toml
[tools.timeouts]
search_secs = 30            # grep / glob traversal timeout (seconds, default 30 both inside and outside workspace unless explicitly overridden)
web_request_secs = 72       # web_fetch / web_search request timeout (seconds)
mcp_secs = 180              # Single MCP tool call timeout (seconds)
skill_cmd_secs = 40         # Skill template command timeout (seconds)
hook_secs = 30              # Lifecycle hook execution timeout (seconds)
fs_gate_secs = 36           # Permission check and path resolution timeout (seconds)

[mcp.session]
idle_ttl_secs = 600         # Idle reclamation timeout for scope="session" MCP processes (seconds, default 10 mins; 0 disables)
```

---

## 3. Tool Output Allowlist (`[tools.tool_output]`)

Configures the tool allowlist whose outputs bypass folding and remain raw:

```toml
[tools.tool_output]
no_fold_tools = [               # Allowlist: returned raw and never folded
    "code_explore",
    "web_search"
]

[web_search]
provider = "exa"                # Web search backend: "exa" (default) or "duckduckgo"
# api_key = ""                  # Optional Exa API key (EXA_API_KEY env var takes precedence)
```

- For debugging overrides only, env vars remain supported: `JEIKCODE_TOOL_OUTPUT_THRESHOLD_BYTES` and `JEIKCODE_TOOL_OUTPUT_TERMINAL_THRESHOLD_BYTES`.

---

## 4. Streaming Timeouts & Auto-Compaction (`[coding]`)

```toml
[coding]
connect_timeout_secs = 10       # Shared TCP/TLS connection timeout for model transport, web_fetch, and web_search
open_timeout_secs = 240         # HTTP response header (TTFB) timeout; does not truncate streaming body
ttft_secs = 240                 # Time to first thinking/content/tool token (alias first_token_timeout_secs)
transition_secs = 360           # Max timeout for phase transitions and long preparations (giant tool calls or next output)
streaming_sliding_secs = 360    # Sliding window between consecutive content tokens
first_token_timeout_retries = 20 # Max auto-retry attempts per round (default 20; 0 disables)
compact_threshold = 0.88        # Auto high-water compaction fraction (default 0.88; >= 1.0 disables fraction trigger)
```

Environment variable overrides: `JEIKCODE_CONNECT_TIMEOUT_SECS`, `JEIKCODE_OPEN_TIMEOUT_SECS`, `JEIKCODE_TTFT_SECS` (or `JEIKCODE_FIRST_TOKEN_TIMEOUT_SECS`), `JEIKCODE_TRANSITION_SECS`, `JEIKCODE_STREAMING_SECS` (or `JEIKCODE_STREAM_TIMEOUT_SECS`). Setting a timeout to `0` disables that stage.

---

## 5. Subagent Round Cap (`[subagent]`)

```toml
[subagent]
max_rounds = 300                # Maximum interaction rounds per subagent (default 300; 0 = unlimited)
```

---

## 6. Network Proxy (`[network.proxy]`)

```toml
[network.proxy]
mode = "follow_system"          # Proxy mode: "follow_system" (default) | "default_proxy" | "no_proxy"
# http = "http://127.0.0.1:7890"
# https = "http://127.0.0.1:7890"
```

---

## 7. Interruption Preservation & UI Configuration

```toml
keep_interrupted_context = true # Preserve generated context upon Ctrl+C interruption for seamless continuation (always on for WebUI/HTTP turns)

[ui]
theme = "auto"                  # Terminal theme: "auto" | "dark" | "light"
ai_session_naming = true        # Asynchronously generate session titles using AI
```

---

> After editing `config.toml`, call `jeikcode_config(action="reload")` or enter `/reload` to apply changes without restarting (see `00`).
