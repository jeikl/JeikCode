# 03 - MCP and Skills Configuration Guide (MCP & Skills)

---

## 1. MCP (Model Context Protocol) External Tool Integration

### 1.1 Configuration File Locations & Priority
1. **Workspace Project-Level**: `<workspace>/.jeikcode/mcp.json` (preferred when present) or `<workspace>/.mcp.json` (scoped strictly to the current project; CLI `jeikcode mcp add` writes `.jeikcode/mcp.json` when it already exists, otherwise falls back to `.mcp.json`).
2. **User Global-Level**: `~/.jeikcode/mcp.json` (Shared globally, accessible by all projects).
3. **Priority**: For identical server names, project-level configuration overrides global-level configuration.

### 1.2 CLI Quick Management for MCP Tools
Use the `jeikcode mcp` commands to manage tools automatically without manual JSON editing:

```bash
# Add to current project .jeikcode/mcp.json (or legacy root .mcp.json if present alone)
jeikcode mcp add playwright npx @playwright/mcp@latest

# Add HTTP / SSE remote MCP server (supports headers and trust flag)
jeikcode mcp add-http remote-api https://mcp.example.com/sse -H "Authorization: Bearer secret-token" --trust

# Add to global ~/.jeikcode/mcp.json
jeikcode mcp add playwright npx -y @playwright/mcp@latest --global

# List configured MCP servers
jeikcode mcp list
jeikcode mcp ls --json

# Remove an MCP server (safely removes and cleans keys)
jeikcode mcp remove playwright
jeikcode mcp rm remote-api --global

# Specify workspace target directory
jeikcode mcp add playwright npx @playwright/mcp@latest -C /path/to/repo

# GitHub Official OAuth MCP
jeikcode mcp add-github-oauth github --global
jeikcode mcp login github
jeikcode mcp logout github
```

### 1.3 `mcp.json` Standard Schema

```json
{
  "mcpServers": {
    "remote-api": {
      "url": "https://mcp.example.com/sse",
      "headers": {
        "Authorization": "Bearer secret-token"
      },
      "trust": true
    },
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "E:/code"],
      "env": {
        "DEBUG": "false"
      },
      "maxConcurrentCalls": 8,
      "scope": "project",
      "disabled": false
    },
    "playwright": {
      "command": "npx",
      "args": ["-y", "@playwright/mcp@latest"],
      "maxConcurrentCalls": 1,
      "scope": "session"
    }
  }
}
```

### 1.4 Core Parameter Nuances & Behavioral Differences

- **`scope` Lifecycle Mode (`"global"` vs `"project"` vs `"session"`)**:
  - `"global"`: Application-wide shared singleton. Reused across all projects and sessions, with lifecycle spanning the entire application. Best for stateless cloud or public APIs (Brave web search, translation) for maximum resource efficiency.
  - `"project"` (default): Project-shared singleton. All sessions under the same project share one background child process, with lifecycle tied to the project. Best for stateless or workspace tools (filesystem, git, code analysis).
  - `"session"`: Isolated per session. Each session spawns an independent child process, injecting `JEIKCODE_SESSION_ID=<current_session_id>` into the child environment. Best for browsers (Playwright), stateful debuggers, or tools requiring dedicated sandboxes.
  - **Process Idle Reclamation**: Under `scope: "session"`, when switching away from a session and no tool calls occur for longer than `[mcp.session] idle_ttl_secs` (default 600s / 10 minutes), the system automatically reaps the process to free memory; set `idle_ttl_secs = 0` in `config.toml` to disable idle reclamation.
- **`maxConcurrentCalls` Concurrency Cap (Per-Server Concurrency Control)**:
  - **Default Value**: `8` (Unset defaults to 8, allowing up to 8 concurrent requests simultaneously; optimal for stateless read-heavy services like filesystem or web search);
  - **Valid Range**: `1` to `64`;
  - **When to Explicitly Set to `1` (FIFO Queue / Serial Mode)**:
    1. **Stateful Exclusive Tools**: Browser automation (Playwright, Puppeteer), screen control, debuggers; serial execution prevents race conditions and UI collision;
    2. **Single-threaded / Lightweight Scripts**: Custom Python/Bash MCP servers lacking multiplexing support; setting to `1` prevents process overload or packet cross-talk.
- **`disabled` Temporary Disable**:
  - Set to `true` to temporarily disable a server without removing its configuration.

### 1.5 Daemon REST API

The daemon provides programmatic endpoints for MCP management with automatic live-runtime reloading:

- `GET /api/mcp/status`: Query active MCP servers and connection statuses.
- `POST /api/mcp/add`: Dynamically register or update a stdio/http MCP server and reload runtime.
  - Request body example: `{ "name": "remote-api", "url": "https://mcp.example.com/sse", "trust": true }`
- `POST /api/mcp/remove`: Dynamically remove an MCP server from configuration and reload.
  - Request body example: `{ "name": "remote-api", "global": false }`
- `DELETE /api/mcp/:name`: Delete an MCP server by name.
- `POST /api/mcp/reload`: Manually trigger an MCP runtime reload.

### 1.6 Reload & Effective Semantics

Modifying MCP configuration **never requires restarting JeikCode**:

| Action Channel | Command / Gesture | Semantics |
| :--- | :--- | :--- |
| **Agent Tool** | `jeikcode_config(action="reload")` | Invoked after saving files; reloads when turn finishes, available on the next turn. |
| **Terminal Command** | `/mcp reload` | WebUI / TUI rereads configuration and reconnects in background. |
| **WebUI Interface** | Sidebar MCP menu "Refresh button" | Immediate remounting upon click. |
| **Status Inspection** | `/mcp` | Displays status of all configured MCP server connections. |
| **Trust Gate** | `/mcp trust` | Trust gate only decides "can it be loaded": project-level `.jeikcode/mcp.json` / `.mcp.json` is blocked by default in untrusted workspaces, while switches (GLOBAL/PROJECT union-disabled, with Skill toggles stored in `~/.jeikcode/skills/disabled.json` and `.jeikcode/skills/disabled.json`) remain authoritative. WebUI silently trusts when toggling and syncs bidirectionally with the Sidebar over SSE; TUI / CLI requires `/mcp trust`. |

---

## 2. Skills System

Skills allow injecting specialized engineering workflows into the Agent via Markdown + YAML.

### 2.1 Directory Layout & Priority
Searched in order from highest to lowest precedence (higher priority overrides identical names):
1. **Project Specific**: `<workspace>/.jeikcode/skills/<name>/SKILL.md` or `<workspace>/.skills/<name>/SKILL.md`
2. **Global User**: `~/.jeikcode/skills/<name>/SKILL.md`
3. **Plugin Marketplace**: `~/.jeikcode/plugins/marketplaces/...`

### 2.2 `SKILL.md` Standard Structure

Each skill is a standalone directory, with its entrypoint strictly named `SKILL.md`:

```markdown
---
name: feature-reviewer
description: Specialized in code review and architecture rule compliance. Activated when reviewing code or enforcing standards.
---

# Skill Execution Guide

## 1. Core Workflow
1. Use `code_explore` to locate modified files.
2. Run test suites to verify behavioral completeness.

## 2. Constraints & Rules
- Adhere to single responsibility and standard error handling.
```

### 2.3 Progressive Subdirectories (Recommended)
- `SKILL.md`: Core workflow and concise description (100–300 tokens).
- `references/`: Detailed technical documentation and API specifications (Agent reads on demand via `read`).
- `scripts/`: Supporting utility scripts or templates.

### 2.4 Browsing & Reloading
- Enter `/skills` in WebUI or TUI to browse mounted skills.
- After adding or modifying `SKILL.md`, call `jeikcode_config(action="reload")` or enter `/reload` to activate on the next turn.

---

## 3. Plugins Management

- Plugins root directory: `~/.jeikcode/plugins/`.
- Enter `/plugin` in the TUI (or run `jeikcode plugin` in the CLI) to browse, install, and uninstall plugins.
- After installing or updating plugins, invoke `jeikcode_config(action="reload")` to apply changes immediately without restart.
