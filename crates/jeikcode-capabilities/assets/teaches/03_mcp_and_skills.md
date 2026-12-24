# 03 - MCP 与技能配置指南

---

## 1. MCP 外部工具

### 1.1 配置文件与优先级

1. 项目级：`<workspace>/.jeikcode/mcp.json` 或 `<workspace>/.mcp.json`。
2. 全局级：`~/.jeikcode/mcp.json`。
3. 同名服务下项目级覆盖全局级。

### 1.2 CLI 管理命令

```bash
# 添加到当前项目
jeikcode mcp add playwright npx @playwright/mcp@latest

# 添加 HTTP / SSE 远程服务
jeikcode mcp add-http remote-api https://mcp.example.com/sse -H "Authorization: Bearer secret-token" --trust

# 添加到全局配置
jeikcode mcp add playwright npx -y @playwright/mcp@latest --global

# 查看已配置服务
jeikcode mcp list
jeikcode mcp ls --json

# 移除服务
jeikcode mcp remove playwright
jeikcode mcp rm remote-api --global

# 指定工作区目录
jeikcode mcp add playwright npx @playwright/mcp@latest -C /path/to/repo

# GitHub OAuth MCP
jeikcode mcp add-github-oauth github --global
jeikcode mcp login github
jeikcode mcp logout github
```

### 1.3 `mcp.json` 示例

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

### 1.4 常用字段

- `scope`：进程共享范围。`"global"` 跨项目共用；`"project"` 为默认值，同项目共用；`"session"` 每会话独立进程并注入 `JEIKCODE_SESSION_ID`，闲置回收由 `[mcp.session] idle_ttl_secs` 控制。
- `maxConcurrentCalls`：单服务并发上限，范围 `1 ~ 64`，默认 `8`；有状态或单线程服务设为 `1`。
- `disabled`：设为 `true` 临时停用该服务。

### 1.5 查看、授权与重载

| 操作 | 方式 | 作用 |
| :--- | :--- | :--- |
| 重载 | `jeikcode_config(action="reload")` | 当前回合结束后重新挂载，下一轮生效 |
| 重载 | `/mcp reload` | 重新读取配置并重连 |
| 重载 | WebUI 侧栏 MCP 菜单「刷新按钮」 | 立即重新挂载 |
| 查看 | `/mcp` | 查看各 MCP 服务连接状态 |
| 授权 | `/mcp trust` | 在 TUI / CLI 中信任工作区 MCP 配置 |

Skills 启停状态保存于 `~/.jeikcode/skills/disabled.json` 与 `.jeikcode/skills/disabled.json`。

---

## 2. Skills 技能

### 2.1 搜索优先级

1. 项目级：`<workspace>/.jeikcode/skills/<name>/SKILL.md` 或 `<workspace>/.skills/<name>/SKILL.md`
2. 全局级：`~/.jeikcode/skills/<name>/SKILL.md`
3. 插件市场：`~/.jeikcode/plugins/marketplaces/...`

### 2.2 `SKILL.md` 示例

```markdown
---
name: feature-reviewer
description: 代码审查与架构规范检查。当用户要求审查代码或检查规范时激活。
---

# 技能执行指南

## 1. 核心流程
1. 使用 `code_explore` 定位改动文件。
2. 运行测试验证行为。

## 2. 约束规则
- 遵循单一职责与错误码规范。
```

### 2.3 推荐子目录

- `SKILL.md`：核心流程与描述，建议控制在 100~300 tokens。
- `references/`：详细参考文档，按需读取。
- `scripts/`：辅助脚本或模板。

输入 `/skills` 查看已挂载技能；修改后重载生效。

---

## 3. Plugins 插件

插件目录：`~/.jeikcode/plugins/`。在 TUI 中输入 `/plugin` 或在终端运行 `jeikcode plugin` 管理，变更后重载生效。
