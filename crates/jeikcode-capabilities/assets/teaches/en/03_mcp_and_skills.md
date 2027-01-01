# 03 - MCP and Skills Configuration Guide

---

## 1. MCP External Tools

### 1.1 Config Files & Priority

1. Project: `<workspace>/.jeikcode/mcp.json` or `<workspace>/.mcp.json`.
2. Global: `~/.jeikcode/mcp.json`.
3. Project overrides global on identical server names.

### 1.2 CLI Commands

```bash
# Add to current project
jeikcode mcp add playwright npx @playwright/mcp@latest

# Add HTTP / SSE remote server
jeikcode mcp add-http remote-api https://mcp.example.com/sse -H "Authorization: Bearer secret-token" --trust

# Add globally
jeikcode mcp add playwright npx -y @playwright/mcp@latest --global

# List configured servers
jeikcode mcp list
jeikcode mcp ls --json

# Remove a server
jeikcode mcp remove playwright
jeikcode mcp rm remote-api --global

# Target a workspace directory
jeikcode mcp add playwright npx @playwright/mcp@latest -C /path/to/repo

# GitHub OAuth MCP
jeikcode mcp add-github-oauth github --global
jeikcode mcp login github
jeikcode mcp logout github
```

### 1.3 `mcp.json` Example

```json
{
  "mcpServers": {
    "remote-api": {
      "url": "https://mcp.example.com/sse",
      "headers": {
        "Authorization": "Bearer secret-token"
      },
      "trust": true,
      "description": "Remote API integration"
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

### 1.4 Common Fields

- `description`: Optional. Summarize the MCP server's overall purpose in one short, concise sentence so the agent can understand and configure it correctly; describe only its purpose, not internal implementation details. When omitted, only the server name is shown, followed by all discovered tool names.
- `scope`: Process sharing boundary. The default when omitted depends on which config file declares the server:
  - `"global"`: Shares one process across all projects; default in `~/.jeikcode/mcp.json`. Best for stateless, workspace-independent tools (such as search, docs lookup, or general analysis utilities). If a server in `~/.jeikcode/mcp.json` depends on the workspace working directory, relative paths, or repository-specific environment variables, set `"scope": "project"` explicitly.
  - `"project"`: Isolated per workspace and shared across sessions within that project; default in `<workspace>/.jeikcode/mcp.json` or `<workspace>/.mcp.json`. Best for tools bound to a repository path or workspace context.
  - `"session"`: Spawns one isolated process per session with `JEIKCODE_SESSION_ID` injected; must be set explicitly. Best for stateful tools (such as browser automation) whose state must not leak across sessions.
  - Note: All scopes support idle reclamation controlled by `[mcp.session] idle_ttl_secs` in `config.toml` (default `600` seconds; `0` disables it) and start on demand on the first tool call. Initial cold-start discovery wait is controlled by `[mcp.session] initial_connect_wait_secs` (default `20` seconds, customizable up to `300` seconds; values below `20` are enforced to `20`, also editable in WebUI runtime settings). If upgrading from earlier versions (where omitting `scope` in `~/.jeikcode/mcp.json` defaulted to `"project"`), review any workspace-dependent servers there and set `"scope": "project"` explicitly.
- `maxConcurrentCalls`: Concurrency cap per server, range `1 ~ 64`, default `8`; set `1` for stateful or single-threaded servers.
- `disabled`: Set `true` to disable a server without deleting it. Enable/disable precedence is project over global: `{ "disabled": false }` at project scope overrides a global disable, `{ "disabled": true }` overrides a global enable, and omitting it inherits the global state.

### 1.5 Custom Thesaurus

MCP tool discovery reuses the code graph's thesaurus configuration. Add `.txt`, `.dict`, or `.md` files to either directory:

1. `~/.jeikcode/thesaurus/` (user-level)
2. `<workspace>/.jeikcode/thesaurus/` (project-level; loaded later overrides user terms)

Each line uses `Chinese term 1, Chinese term 2 = english_term1, english_term2`, for example:

```text
压力验证, 压测 = stresscheck, loadcheck
```

Run `/mcp reload` after editing.

### 1.6 Status, Trust & Reload

| Action | Trigger | Effect |
| :--- | :--- | :--- |
| Reload | `jeikcode_config(action="reload")` | Remounts after this turn; active next turn |
| Reload | `/mcp reload` | Rereads config and reconnects |
| Reload | WebUI sidebar MCP "Refresh button" | Remounts immediately |
| Status | `/mcp` | Lists connection status of MCP servers |
| Trust | `/mcp trust` | Authorizes workspace MCP config in TUI / CLI |

Skill enablement persists in `~/.jeikcode/skills/disabled.json` and `.jeikcode/skills/disabled.json` (using the same project-over-global precedence: the project file may list globally-disabled skill IDs under `enabled` to re-enable them, or list skill IDs under `disabled` to disable them locally).

---

## 2. Skills

### 2.1 Search Priority

1. Project: `<workspace>/.jeikcode/skills/<name>/SKILL.md` or `<workspace>/.skills/<name>/SKILL.md`
2. Global: `~/.jeikcode/skills/<name>/SKILL.md`
3. Plugin marketplace: `~/.jeikcode/plugins/marketplaces/...`

### 2.2 `SKILL.md` Example

```markdown
---
name: feature-reviewer
description: Code review and architecture compliance. Activates when reviewing code or checking standards.
---

# Skill Execution Guide

## 1. Core Workflow
1. Use `code_explore` to locate changed files.
2. Run tests to verify behavior.

## 2. Constraints
- Follow single responsibility and error-handling standards.
```

### 2.3 Recommended Subdirectories

- `SKILL.md`: Core workflow and description, keeping around 100–300 tokens.
- `references/`: Detailed references read on demand.
- `scripts/`: Helper scripts or templates.

Enter `/skills` to browse mounted skills; reload after editing.

---

## 3. Plugins

Plugins directory: `~/.jeikcode/plugins/`. Manage with `/plugin` in TUI or `jeikcode plugin` in CLI, then reload.
