# 03 - MCP 与 Skills 技能配置指南 (MCP & Skills)

---

## 1. MCP (Model Context Protocol) 外部工具集成

### 1.1 配置文件定位与优先级
1. **工作区项目级**：`<workspace>/.jeikcode/mcp.json`（已存在时优先）或 `<workspace>/.mcp.json`（仅对当前项目生效，版本控制友好；CLI `jeikcode mcp add` 在 `.jeikcode/mcp.json` 已存在时写入前者，否则默认写入 `.mcp.json`）。
2. **用户全局级**：`~/.jeikcode/mcp.json`（全局共享，所有项目均可访问）。
3. **优先级**：同名配置下，项目级覆盖全局级。

### 1.2 CLI 快速管理 MCP 工具
使用 `jeikcode mcp` 命令行自动管理配置（自动写入并安全格式化 JSON，无需手动编辑）：

```bash
# 写入当前项目 .jeikcode/mcp.json (如有遗留根 .mcp.json 且无 .jeikcode/mcp.json 则写入根 .mcp.json)
jeikcode mcp add playwright npx @playwright/mcp@latest

# 添加 HTTP / SSE 远程 MCP 服务 (支持自定义请求头与信任标记)
jeikcode mcp add-http remote-api https://mcp.example.com/sse -H "Authorization: Bearer secret-token" --trust

# 写入全局 ~/.jeikcode/mcp.json
jeikcode mcp add playwright npx -y @playwright/mcp@latest --global

# 查看当前已配置 MCP 工具列表
jeikcode mcp list
jeikcode mcp ls --json

# 移除指定 MCP 工具（自动安全清理）
jeikcode mcp remove playwright
jeikcode mcp rm remote-api --global

# 指定工作区目录
jeikcode mcp add playwright npx @playwright/mcp@latest -C /path/to/repo

# GitHub 官方 OAuth MCP
jeikcode mcp add-github-oauth github --global
jeikcode mcp login github
jeikcode mcp logout github
```

### 1.3 `mcp.json` 标准配置格式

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

### 1.4 核心参数细微差异说明

- **`scope` 范围模式（`"global"` vs `"project"` vs `"session"`）**：
  - `"global"`：全局级共享。跨所有项目与会话复用单例进程，生命周期贯穿应用。适合完全无本地工程状态的纯云端或公共服务（如 Brave 网页搜索、公网翻译等），实现资源极限轻量。
  - `"project"`（默认）：项目级共享单例。同项目下所有会话复用同一子进程，生命周期跟随项目。适合无状态或工程级工具（如 filesystem、git、代码分析）。
  - `"session"`：会话级独立隔离。每个会话单独启动一个独立子进程，并自动向子进程注入环境变量 `JEIKCODE_SESSION_ID=<当前会话ID>`。适合浏览器（Playwright）、有状态调试器等需要独占沙箱的工具。
  - **进程闲置回收**：`scope: "session"` 的闲置回收超时由 `05` 中的 `[mcp.session] idle_ttl_secs` 控制。
- **`maxConcurrentCalls` 并发调用上限（单服务并发控制）**：
  - **缺省默认值**：`8`（不写即为 8，支持最多 8 个请求同时并发执行，适合文件读取、网页搜索等无状态服务）；
  - **允许范围**：`1 ~ 64`；
  - **何时显式设为 `1`（排队串行模式）**：
    1. **有状态独占工具**：浏览器自动化（Playwright、Puppeteer）、屏幕控制、断点调试器等，必须单进单出避免页面操作打架踩踏；
    2. **简易/单线程脚本**：个人用 Python/Bash 开发的轻量 MCP Server，设为 `1` 可防止并发请求冲垮对端或造成回包串包。
- **`disabled` 临时禁用**：
  - 设为 `true` 即可临时停用该服务而无需删除配置。

### 1.5 重载与生效方式

修改配置后**无需重启 JeikCode 进程**：

| 操作途径 | 命令 / 动作 | 说明 |
| :--- | :--- | :--- |
| **Agent 工具** | `jeikcode_config(action="reload")` | 修改文件后调用；当前回合结束后重载，新工具在下一轮生效。 |
| **终端命令** | `/mcp reload` | WebUI / TUI 重新读取配置并后台重连。 |
| **WebUI 界面** | 侧栏 MCP 菜单的「刷新按钮」 | 点按即可即时重新挂载。 |
| **状态查看** | `/mcp` | 列出当前所有 MCP 服务连接状态。 |
| **信任授权** | `/mcp trust` | 工作区级 `.jeikcode/mcp.json` / `.mcp.json` 在未信任项目里默认被拦截；TUI / CLI 需运行 `/mcp trust` 授权，WebUI 在开启对应开关时自动信任。MCP 启停由 `disabled` 字段控制，Skills 启用状态持久化于 `~/.jeikcode/skills/disabled.json` 与 `.jeikcode/skills/disabled.json`。 |

---

## 2. Skills 技能系统

Skills 允许以 Markdown + YAML 方式为 Agent 注入特定工程工作流。

### 2.1 目录定位与优先级
按以下优先级由高到低搜索（高优先级同名覆盖）：
1. **项目专属**：`<workspace>/.jeikcode/skills/<name>/SKILL.md` 或 `<workspace>/.skills/<name>/SKILL.md`
2. **全局用户**：`~/.jeikcode/skills/<name>/SKILL.md`
3. **插件市场**：`~/.jeikcode/plugins/marketplaces/...`

### 2.2 `SKILL.md` 标准格式

每个技能为一个独立目录，入口必须命名为 `SKILL.md`：

```markdown
---
name: feature-reviewer
description: 专精于代码审查与架构规范检查。当用户要求 review 代码或检查规范时激活。
---

# 技能执行指南

## 1. 核心流程
1. 首先使用 `code_explore` 定位相关改动文件。
2. 运行测试套件验证行为完整性。

## 2. 约束规则
- 遵循单一职责与错误码规范。
```

### 2.3 渐进式子目录（推荐）
- `SKILL.md`：核心流程与描述（精简，100~300 tokens）。
- `references/`：放详细技术文档、API 参考（Agent 按需 `read` 查阅）。
- `scripts/`：放辅助脚本或模板。

### 2.4 查看与重载
- 在 WebUI 或 TUI 输入 `/skills` 浏览已挂载技能；增删或修改后按上方 `1.5` 方式触发重载即可生效。

---

## 3. Plugins 插件管理

- 插件主目录：`~/.jeikcode/plugins/`；在 TUI 输入 `/plugin`（或终端 `jeikcode plugin`）管理插件，变更后重载即生效（无需重启）。
