# 05 - Tools and Timeouts Configuration Guide

Configuration file path: `~/.jeikcode/config.toml`.

---

## 1. Command Timeouts & Idle Detection (`[tools.bash]`)

```toml
[tools.bash]
max_timeout_secs = 1800         # Hard ceiling for child processes (seconds, default 1800 = 30 mins)
default_timeout_secs = 120      # Default timeout when user omits timeout in !cmd (seconds)
silent_kill_secs = 60           # Short command check interval (seconds; 0 disables)
second_levell_secs = 120        # Idle grace window after auto-promotion to long task (seconds)
long_bash_command_keyword = []  # Command keywords (e.g. ["build", "test"]) exempt from idle checks
```

---

## 2. In-Process Short Timeout Budgets (`[tools.timeouts]` & `[mcp.session]`)

Controls granular timeouts for internal searches, HTTP requests, Skill templates, hooks, and session-scoped MCP processes (isolated from bash hard limits):

```toml
[tools.timeouts]
search_secs = 20            # grep / glob traversal timeout (seconds, default 20 both inside and outside workspace unless explicitly overridden)
web_connect_secs = 12       # HTTP connection timeout (seconds)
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

Configures the tool allowlist whose outputs bypass folding and remain raw; legacy `max_bytes` / `terminal_max_bytes` have been superseded by dynamic governance and are no longer read from `config.toml`:

```toml
[tools.tool_output]
# max_bytes / terminal_max_bytes are deprecated and no longer read from config.toml
no_fold_tools = [               # Allowlist: returned raw and never folded
    "code_explore",
    "web_search"
]
```

- For debugging overrides only, env vars remain supported: `JEIKCODE_TOOL_OUTPUT_THRESHOLD_BYTES` and `JEIKCODE_TOOL_OUTPUT_TERMINAL_THRESHOLD_BYTES`.

---

## 4. Task Checklist Policy (`[tools.todo]`)

```toml
[tools.todo]
enabled = true                  # Enable task checklist mechanism (overridable via JEIKCODE_TODO env)
eager = "auto"                  # Proactivity: "auto" (intent-based) | "preferred" (frequent prompts) | "always" (forced creation on turn 1)
```

---

## 5. Session Turn Caps & Streaming Timeouts (`[coding]`)

```toml
[coding]
max_rounds = 0                  # Maximum model interaction rounds per session (0 = unlimited by default; >0 triggers soft-landing summary)
connect_timeout_secs = 10       # TCP/TLS connection timeout
open_timeout_secs = 180         # HTTP response header (TTFB) timeout; does not truncate streaming body
ttft_secs = 180                 # Time to first thinking/content/tool token (alias first_token_timeout_secs)
transition_secs = 360           # Transition timeout from thinking completion to first content/tool token
streaming_sliding_secs = 360    # Sliding window between consecutive content tokens
first_token_timeout_retries = 6 # Automatic retry attempts upon first token timeout
compact_threshold = 0.88        # Auto high-water compaction fraction (default 0.88; >= 1.0 disables fraction trigger)
# compact_max_tokens = 350000   # Optional hard token cap for auto-compaction (stricter limit wins)
```

Environment variable overrides: `JEIKCODE_CONNECT_TIMEOUT_SECS`, `JEIKCODE_OPEN_TIMEOUT_SECS`, `JEIKCODE_TTFT_SECS` (or `JEIKCODE_FIRST_TOKEN_TIMEOUT_SECS`), `JEIKCODE_TRANSITION_SECS`, `JEIKCODE_STREAMING_SECS` (or `JEIKCODE_STREAM_TIMEOUT_SECS`). Setting a timeout to `0` disables that stage.

---

## 6. Subagent Concurrency (`[subagent]`)

```toml
[subagent]
max_concurrent = 0              # Maximum concurrent subagents (0 = unlimited, the default; >0 caps it)
max_rounds = 300                # Maximum interaction rounds per subagent (default 300; 0 = unlimited)
```

---

## 7. Network Proxy (`[network.proxy]`)

```toml
[network.proxy]
mode = "follow_system"          # Proxy mode: "follow_system" (default) | "default_proxy" | "no_proxy"
# http = "http://127.0.0.1:7890"
# https = "http://127.0.0.1:7890"
```

---

## 8. Interruption Preservation & UI Configuration

```toml
# Top-level scalar configurations (MUST precede all [table] sections)
keep_interrupted_context = true # Preserve generated context upon Ctrl+C interruption for seamless continuation (always on for WebUI/HTTP turns)

[ui]
theme = "auto"                  # Terminal theme: "auto" | "dark" | "light"
ai_session_naming = true        # Asynchronously generate session titles using AI
```

---

> After editing `config.toml`, call `jeikcode_config(action="reload")` or enter `/reload` to apply changes without restarting (see `00`).
