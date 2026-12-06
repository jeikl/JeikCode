# 05 - Tools and Timeouts Configuration Guide (Tools & Timeouts)

Configuration file path: `~/.jeikcode/config.toml`.

---

## 1. Command Tool Hard Lifespans & Idle Detection (`[tools.bash]`)

Controls execution timeouts and idle detection for subprocess-spawning tools such as `run_command`:

```toml
[tools.bash]
max_timeout_secs = 1800         # Hard ceiling for child processes (seconds, default 1800 = 30 mins). Non-overridable by models
default_timeout_secs = 120      # Default timeout when user omits timeout parameter in !cmd (seconds)
silent_kill_secs = 60           # Short command check interval (seconds): checks health at interval; does not kill silent waits (0 disables)
second_levell_secs = 120        # Idle grace window after auto-promotion to batch job (seconds)
long_bash_command_keyword = []  # Whitelisted long-running command tokens (e.g. ["build", "test"]). Exempt from idle checks, runs up to hard cap
```

Short commands undergo health checks at every `silent_kill_secs`: pager/REPL/full-screen TUI fingerprints and foreground resident services are terminated; CPU-busy tasks are promoted to long tasks; alive processes that are CPU-idle with no new bytes and no interactive fingerprints are treated as waits, continuing until self-exit or `max_timeout_secs`.

### 1.1 `run_command` Invocation Nuances
- **Background Daemon Services (`"background": true`)**:
  - Running resident services in foreground (`npm run dev`, `uvicorn`, etc.) is intercepted and killed by idle checks.
  - Pass `"background": true` (optional `"settle_secs": 3` sets initial observation grace window, default 3s): If the process does not immediately crash during observation, PID and listening ports are returned, completing the current Turn while detaching the process to background supervision. Startup reports conduct **readiness checks**: probing `127.0.0.1` port availability (`Port: 8899 (accepting on 127.0.0.1)` / `(not reachable on 127.0.0.1 yet)`); when "no output and no listening port" occurs, readiness is explicitly marked **UNVERIFIED**—preventing "process is still alive" from being mistaken for "started successfully".
  - Subsequent turns automatically report alive status in `<system-reminder>` under `[Active Background Tasks]` (including `pid` and stop commands); non-zero exits trigger a one-shot `[Background Task Alert]` in the next turn.
  - Terminating background tasks: **Startup notices directly provide copy-paste stop commands**. Windows reports both the workload's `WinPID` (for `taskkill /F /T /PID <WinPID>`) and Git Bash PID (for `kill <GitBashPID>`); both are real process IDs, but `kill` only recognizes the latter. We recommend `taskkill /F /T /PID <WinPID>` (`/T` required to prevent orphaned children) or `kill <GitBashPID>`. If only `WinPID <wrapper shell>` is reported, use `taskkill /F /T /PID <WinPID>` to terminate the entire tree. On Unix use `kill -TERM -<pid>` (negative sign = whole process group).
- **Windows PowerShell Mode (`"shell": "powershell"`)**:
  - `"shell": "default"` (default): Executes via Git Bash / CMD.
  - `"shell": "powershell"`: Executes via 64-bit native PowerShell (UTF-16LE EncodedCommand), bypassing Bash path mangling, optimal for UNC network shares (e.g. `\\192.168.1.10\share$`) or native PowerShell cmdlets.

### 1.2 Path Resolution & Environment Variables (Built-in Tools)

- Built-in tools (`read` / `grep` / `glob` / `edit` / `write` / `code_explore`, etc.) share the **exact same path resolver** as `run_command`: supporting `~`, `$VAR` / `${VAR}` (Windows additionally supports `%VAR%`), as well as paired quote wrapping (e.g. `"$TMPDIR/x"`).
- Use `"$TMPDIR"` (or `"$TMP"` / `"$TEMP"`) instead of hardcoded `/tmp`, and `"$DESKTOP"` instead of assuming `~/Desktop`: both work identically inside the shell and as **arguments passed to native Windows programs** (python / node / curl). `"$TMPDIR_WIN"` / `"$DESKTOP_WIN"` are aliases for nested non-bash shell scenarios.
- Undefined environment variables are **preserved verbatim** (never silently stripped); a typo in a variable name stays relative within the workspace and is exposed in error diagnostics rather than escaping to the filesystem drive root.

### 1.3 grep / glob Search Visibility, Anti-Blind-Scan & Compact Schemas

- **Three-Layer Search Visibility**:
  1. **Privacy Layer Unchanged**: `.codegraphignore.graph` and hard sensitive baselines (`.env*`, private keys, `.ssh`, `.jeikcode/auth.toml`, etc.) are always blocked during ambient walks; explicit path access goes through `SensitivePathGate`. During a walk, up to 5 skipped sensitive paths are collected with zero extra I/O (never reading file contents) and surfaced in a single trailing line `[Skipped sensitive paths (not searched): ...]` regardless of whether non-sensitive matches were found.
  2. **Noise Layer Restores `.gitignore` + `.codegraphignore`**: Respects repository `.gitignore` and `.codegraphignore` by default to eliminate ignored clutter (e.g. `.jeik/`). Explicitly targeting an ignored directory (`path=".jeik"`, `path="logs"`) or `glob="*.log"` penetrates automatically. `.jeikcode_store` is scanned only when explicitly targeted or on a zero-match fallback.
  3. **Zero-Match Hints**: Includes `.gitignore` and `.codegraphignore` candidates and suggests `include_ignored=true`.
- **Streamlined Schemas & Smart Defaults**:
  - `glob` (4 params): `pattern`, `path`, `limit` (default `100`, `16 KiB` byte cap), `include_ignored`.
  - `grep` (8 params): `pattern` (smart-case by default: lowercase is case-insensitive, any uppercase is case-sensitive), `path`, `glob`, `output_mode`, `context`, `max_results`, `is_regex`, `include_ignored` (includes log access; explicit log paths or `glob="*.log"` also penetrate automatically).
  - Adaptive `grep` Dual-Mode Output: Content matches `<= 20 KiB` (`16 KiB` on `<= 64K` windows) return full content inline; larger results spill verbatim to `artifact://` and return a per-file match count table + sample matches + `artifact://` handle (single-file `path` or explicit `context` always uses the inline content window).
- **Cross-Platform Anti-Blind-Scan (Three Lines of Defense)**:
  - Prompt anchors inject resolved `{user_home}` and `{jeikcode_data_dir}` paths;
  - `HARD_SKIP_DIRS` (`.git`, `.jeikcode`, `.jeik`, `.claude`) pattern conflicts fast-redirect in 0ms; `load_deep` is disabled outside `working_dir` and bounded to `500ms / 5,000 dirs` inside; traversal checks `cancel` and enforces `MAX_WALK_ENTRIES` (`100,000` inside / `50,000` outside);
  - Exact-match (`==`, skipping `working_dir`) OS mega-roots on Windows / macOS / Linux (`C:\Users`, `/`, `$HOME`, etc.) reject unbounded `**` / recursive `grep` in 1ms with a depth-1 directory listing (up to 30 entries), while sibling project directories and concrete subdirectories (`$TMPDIR`, `~/Downloads`) pass through untouched.
- `read` Default Page Windows: Local source files default to **`900 lines / 50 KiB`**; `artifact://` read-backs default to **`250 lines / 24 KiB`** (prefer `keyword` anchoring).

---

## 2. In-Process Short Timeout Budgets (`[tools.timeouts]`)

Controls granular timeouts for internal searches, HTTP requests, Skill templates, and lifecycle hooks (isolated from bash hard limits):

```toml
[tools.timeouts]
search_secs = 20            # grep / glob in-workspace traversal timeout (seconds, default 20; 10 outside workspace unless explicitly overridden)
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

## 3. Tool Output Compression Policy (`[tools.tool_output]`)

Prevents massive tool outputs from exhausting context windows. Non-exempt tools exceeding the threshold are folded and saved as an `artifact`; full output is saved to disk, retrieved on demand via `read(path="artifact://<id>")`:

```toml
[tools.tool_output]
# max_bytes and terminal_max_bytes default to unset (zero-config 4-tier adaptation by model context_window; explicit config wins):
#   <= 64K:       general 16 KiB / terminal 16 KiB / per-batch soft budget 48 KiB
#   (64K, 256K]:  general 24 KiB / terminal 20 KiB / per-batch soft budget 72 KiB
#   (256K, 500K]: general 32 KiB / terminal 20 KiB / per-batch soft budget 96 KiB
#   > 500K:       general 40 KiB / terminal 20 KiB / per-batch soft budget 128 KiB
# max_bytes = 24576             # Explicit general fold override (bytes; 0 disables)
# terminal_max_bytes = 20480    # Explicit terminal fold override (bytes; 0 follows max_bytes)
no_fold_tools = [               # Whitelist tools: returned raw and never folded
    "code_explore",
    "web_search"
]
```

- Lazy spilling: writes to `ArtifactStore` only when streamlining shrinks output, single-tool folding occurs, per-batch budget folding runs, or Tier-1/1.5 stubbing retires old outputs.
- Folded previews keep head `2 KiB` + tail `4 KiB` on success, and head `2 KiB` + tail `6 KiB` on failure so stack traces remain intact.
- Effective threshold for terminal tools = `min(max_bytes, terminal_max_bytes)`.
- Exempt tools (`no_fold_tools` list + tools declaring `never_truncate_result()`) completely bypass folding.
- Both thresholds support environment variable overrides: `JEIKCODE_TOOL_OUTPUT_THRESHOLD_BYTES` / `JEIKCODE_TOOL_OUTPUT_TERMINAL_THRESHOLD_BYTES` (environment variables take precedence over config.toml).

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
compact_threshold = 0.88        # Auto high-water compaction (Tier-1.5 / Tier-2) fraction (default 0.88; >= 1.0 disables; Tier-1 runs independently below)
# compact_max_tokens = 350000   # Optional hard token cap for auto-compaction (stricter limit wins)
```

Environment variable overrides: `JEIKCODE_CONNECT_TIMEOUT_SECS`, `JEIKCODE_OPEN_TIMEOUT_SECS`, `JEIKCODE_TTFT_SECS` (or `JEIKCODE_FIRST_TOKEN_TIMEOUT_SECS`), `JEIKCODE_TRANSITION_SECS`, `JEIKCODE_STREAMING_SECS` (or `JEIKCODE_STREAM_TIMEOUT_SECS`). Setting to `0` disables that specific timeout stage. SSE ping, `ResponseId`, and `Usage` do not reset the content sliding window.

### Automatic retries (unified ladder)

Every transient failure shares one backoff ladder: `0, 2, 5, 10, 15, 30, 45, 60, 90` seconds (up to 9 attempts, 257 seconds cumulative). The failure kind only decides the cap and the action:

| Failure | Cap | Action |
| :--- | :---: | :--- |
| Connect / response-header failure (5xx, 408, 425, transport) | 9 | Resend the whole request |
| Mid-stream drop (text/reasoning already emitted) | 9 | Keep the output and continue in a new bubble |
| Mid-stream drop while a tool call is being assembled | 9 | Drop the unfinished call, keep the complete prefix, continue |
| Stream idle timeout | 9 | Continue when output exists, otherwise resend |
| First-token timeout | `first_token_timeout_retries` (default 6) | Resend the whole request |
| Empty response / reasoning-only / malformed | 6 | Resend the whole request |
| Rate limit 429 | 5 | Wait for the server reset window |
| Context overflow | 3 | Compact, then resend |
| Output truncated by length cap | 2 | Continue generating (not a failure) |

One card per incident: every attempt overwrites the progress in place (`retry x/9`), and the card is rewritten with the terminal state once the budget is exhausted or the stream recovers; different incidents get their own cards. 401/403, 400, balance/moderation/model-not-found, decode failures, user cancellation, and policy denials are never retried.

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

## 9. Reload Semantics & Triggering

- **No automatic reload**: Saving edits to `~/.jeikcode/config.toml` does not trigger automatic reload.
- **Reload Triggers**:
  1. **Agent Side**: Invoke the built-in tool `jeikcode_config(action="reload")`; takes effect on the next turn immediately after the current turn completes.
  2. **User Side**: Enter `/reload` in WebUI or TUI terminal to reread configuration immediately.
- Neither method **requires restarting the JeikCode process**.
