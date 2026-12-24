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

### 1.4 Common Fields

- `scope`: Process sharing scope. `"global"` shares across all projects; `"project"` is the default and shares within a project; `"session"` spawns one process per session with `JEIKCODE_SESSION_ID` injected and idle cleanup controlled by `[mcp.session] idle_ttl_secs`.
- `maxConcurrentCalls`: Concurrency cap per server, range `1 ~ 64`, default `8`; set `1` for stateful or single-threaded servers.
- `disabled`: Set `true` to disable a server without deleting it.

### 1.5 Status, Trust & Reload

| Action | Trigger | Effect |
| :--- | :--- | :--- |
| Reload | `jeikcode_config(action="reload")` | Remounts after this turn; active next turn |
| Reload | `/mcp reload` | Rereads config and reconnects |
| Reload | WebUI sidebar MCP "Refresh button" | Remounts immediately |
| Status | `/mcp` | Lists connection status of MCP servers |
| Trust | `/mcp trust` | Authorizes workspace MCP config in TUI / CLI |

Skill enablement persists in `~/.jeikcode/skills/disabled.json` and `.jeikcode/skills/disabled.json`.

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
