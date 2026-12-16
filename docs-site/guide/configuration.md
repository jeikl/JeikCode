# AI Quick Configuration

JeikCode supports a rich suite of customizable configurations, including model endpoints, MCP services, Agent Skills libraries, tool timeouts, and security policies. The system provides two flexible ways to configure:

- **Method 1: AI Auto-Configuration (Highly Recommended)**: After initial setup, you don't need to memorize complex TOML syntax. Simply ask JeikCode in plain language what you want to configure (e.g., "Configure my DeepSeek API key as sk-xxx and set it as default model" or "Mount the Chrome DevTools MCP server"). The built-in AI will automatically update the configuration files and trigger an instant hot-reload, applying changes without restarting!
- **Method 2: Manual Configuration**: If you prefer granular manual control, JeikCode's core configuration files and persistent data are located by default under `~/.jeikcode`.

---

## 1. Core Configuration & Storage Paths (`~/.jeikcode`)

JeikCode's configuration files and persistent assets reside in your user home directory:
- **Linux / macOS**: `~/.jeikcode/config.toml` (or `$JEIKCODE_HOME/config.toml`)
- **Windows**: `C:\Users\<username>\.jeikcode\config.toml`

Key assets inside `~/.jeikcode`:
- `config.toml`: Core configuration file (model credentials, global parameters, timeouts)
- `mcp.json`: Global MCP (Model Context Protocol) server registry
- `skills/`: Custom Agent Skills catalog directory
- `teaches/`: Built-in modular system knowledge base (for AI reference and self-healing)

---

## 2. Global Default Configurations

```toml
# =============================================================================
# Global Top-Level Defaults (Must be at the very top of the file)
# =============================================================================
default_model = "deepseek/flash"                 # Default model loaded on startup
language = "zh-CN"                             # Interface & interaction language
auto_update = false                            # Auto-update (disabled by default)
keep_interrupted_context = true                # Retain partial turn context on Ctrl-C / interrupt
```

---

## 3. Command & Tool Timeouts (`[tools.bash]` & `[tools.timeouts]`)

To bound spawned shell processes and internal tool operations cleanly:

```toml
[tools.bash]
default_timeout_secs = 120                     # Default timeout for interactive !cmd invocations (seconds)
max_timeout_secs = 3600                        # Hard lifetime limit for spawned child processes (seconds)

[tools.timeouts]
search_secs = 20                               # grep / glob workspace search timeout (seconds)
web_request_secs = 72                          # web_fetch / web_search HTTP request timeout (seconds)
mcp_secs = 180                                 # Single MCP tool call timeout (seconds)
```

---

## 4. Network Security Policy (`[security.network]`)

For user and administrator control over outbound SSRF and intranet access, configure `[security.network]` in `config.toml` or via **System Settings**:

```toml
[security.network.web_fetch]
mode = "strict"           # "strict" (default) | "local" | "custom"
allow_loopback = false
allow_private = false
allow_link_local = false
allow_cgnat = false

[security.network.upstream_models]
mode = "local"            # "local" (default, supports Ollama/vLLM) | "strict" | "custom"
allow_loopback = true
allow_private = true
allow_link_local = false
allow_cgnat = true
```

| Mode | Loopback | Private (RFC1918 / ULA) | Link-Local | Non-metadata CGNAT | Cloud Metadata |
| --- | --- | --- | --- | --- | --- |
| `strict` | Blocked | Blocked | Blocked | Blocked | Always Blocked |
| `local` | Allowed | Allowed | Blocked | Allowed | Always Blocked |
| `custom` | Per-flag | Per-flag | Per-flag | Per-flag | Always Blocked |

> Cloud metadata endpoints (`169.254.169.254`, `169.254.170.2`, `100.100.100.200`, `fd00:ec2::254`, `metadata.google.internal`, `metadata.goog`, `instance-data`), credential isolation, DNS pinning, and redirect controls remain enforced regardless of mode.

---

## 5. Dedicated Configuration Guides

JeikCode modularizes specific capabilities into dedicated documentation pages:

- **[Model Configuration](/guide/login)**: Set up provider accounts (`provider_accounts`), model profiles (`models`), reasoning budgets, and vision preprocessors;
- **[MCP (Model Context Protocol)](/advanced/mcp)**: Connect external databases, browser automation, and local tool servers;
- **[Skills Ecosystem](/advanced/skills)**: Author and manage custom domain workflows and prompt templates.
