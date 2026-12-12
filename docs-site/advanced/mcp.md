# Model Context Protocol

JeikCode natively supports **Model Context Protocol (MCP)**, allowing external databases, third-party APIs, browser automation, file systems, and other tools to connect to the agent.

## 1. Configuration Locations & Scope

MCP configuration has two layers:

- **Global**: `$JEIKCODE_HOME/mcp.json`, defaulting to `~/.jeikcode/mcp.json`;
- **Workspace**: `<workspace>/.jeikcode/mcp.json` when present, otherwise `<workspace>/.mcp.json`.

Workspace configuration is suitable for Git sharing; global configuration is for personal tools and services. A workspace definition overrides a same-name global definition, while disabled state is merged across both layers.

Use **System Settings → MCP & Skills** and switch between **Global / Workspace** to manage each layer. The global view does not mix in workspace overrides.

## 2. WebUI Management & Status

**System Settings → MCP & Skills** provides:

- Global / Workspace scope switching;
- Form and JSON editing;
- Enable, disable, trust, and reconnect controls;
- Connection status and tool catalog inspection;
- Hot reload after saving without restarting JeikCode.

The sidebar **MCP** panel is useful for quick Running / Failed / Blocked status checks. Project configuration from an untrusted repository is blocked; trust it in Settings or run `/mcp trust` in the terminal.

## 3. CLI Quick Setup

```bash
# Add to the current workspace: .jeikcode/mcp.json first, otherwise .mcp.json
jeikcode mcp add playwright npx @playwright/mcp@latest

# Add to global ~/.jeikcode/mcp.json
jeikcode mcp add playwright npx -y @playwright/mcp@latest --global

# Target a specific workspace
jeikcode mcp add playwright npx @playwright/mcp@latest -C /path/to/repo

# GitHub official remote MCP
jeikcode mcp add-github-oauth github --global
jeikcode mcp login github
```

Common commands:

```bash
jeikcode mcp list
jeikcode mcp reload
jeikcode mcp trust
```

## 4. `scope` Lifecycle Modes

`scope` controls the connection and process boundary:

```json
{
  "mcpServers": {
    "playwright": {
      "command": "npx",
      "args": ["-y", "@playwright/mcp@latest"],
      "scope": "session"
    },
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/workspace"],
      "scope": "project"
    },
    "shared-search": {
      "url": "https://mcp.example.com/mcp",
      "scope": "global"
    }
  }
}
```

- **`project` (default)**: foreground sessions, background sessions, and terminals in one workspace share connections through the project pool.
- **`session`**: each session gets an independent transport and process, suitable for browser login state, designers, and other stateful services.
- **`global`**: declared in global configuration and shared across workspaces, suitable for stateless public tools.

## 5. Process Lifecycle & Concurrency

After a session remains idle beyond `[mcp.session] idle_ttl_secs` (600 seconds by default), JeikCode closes session-scoped MCP processes and restarts them on the next call. Deleting a session or exiting JeikCode cleans up all MCP processes.

Each server can limit concurrent calls with `maxConcurrentCalls`, which defaults to `8` and accepts `1–64`. Use `1` for stateful services and keep the default for stateless queries.
