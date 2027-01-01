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

### 1.4 常用字段

- `description`：可选。用一句简短、精炼的话概括这个 MCP 的整体用途，让 Agent 更容易理解服务用途并正确配置；只写用途，不堆砌内部实现细节。省略时只显示服务名，服务下会列出全部已发现的工具名。
- `scope`：进程共享范围。省略时的默认值随配置文件位置变化：
  - `"global"`：跨项目共享单个进程，是全局配置 `~/.jeikcode/mcp.json` 的默认值。适合无状态、与工作区路径无关的通用工具（如搜索、文档查询、通用分析工具）。若某服务写在 `~/.jeikcode/mcp.json` 中但依赖当前项目目录、相对路径或仓库专属环境变量，必须显式设为 `"project"`。
  - `"project"`：按项目隔离，同项目内多会话共享，是项目配置 `<workspace>/.jeikcode/mcp.json` 或 `<workspace>/.mcp.json` 的默认值。适合绑定仓库路径或项目专属上下文的工具。
  - `"session"`：每会话独立进程并注入 `JEIKCODE_SESSION_ID`，必须显式声明。适合浏览器自动化等有状态、不能跨会话串状态的 MCP 服务。
  - 提示：各作用域均支持闲置自动回收（由 `config.toml` 的 `[mcp.session] idle_ttl_secs` 统一控制，默认 `600` 秒，`0` 禁用），并在首次实际调用工具时按需启动；首次冷启动发现等待上限由 `[mcp.session] initial_connect_wait_secs` 控制（默认 `20` 秒，支持调大至 `300` 秒，低于 `20` 秒的值会被强制抬升到 `20` 秒，可在 WebUI 运行时设置中同步修改）。若从旧版升级（旧版全局配置省略 `scope` 时默认为 `"project"`），请检查 `~/.jeikcode/mcp.json` 中依赖工作目录的服务并显式补充 `"scope": "project"`。
- `maxConcurrentCalls`：单服务并发上限，范围 `1 ~ 64`，默认 `8`；有状态或单线程服务设为 `1`。
- `disabled`：设为 `true` 临时停用该服务。启停优先级遵循「项目级优先于全局级」：项目配置声明 `{ "disabled": false }` 可覆盖全局禁用，声明 `{ "disabled": true }` 可覆盖全局启用；项目级未声明时继承全局状态。

### 1.5 自定义词表

MCP 工具发现复用代码图谱的词表配置。可在以下目录添加 `.txt`、`.dict` 或 `.md` 文件：

1. `~/.jeikcode/thesaurus/`（用户级）
2. `<workspace>/.jeikcode/thesaurus/`（项目级，后加载并覆盖用户级）

每行格式为 `中文词1, 中文词2 = english_term1, english_term2`，例如：

```text
压力验证, 压测 = stresscheck, loadcheck
```

修改后执行 `/mcp reload` 生效。

### 1.6 查看、授权与重载

| 操作 | 方式 | 作用 |
| :--- | :--- | :--- |
| 重载 | `jeikcode_config(action="reload")` | 当前回合结束后重新挂载，下一轮生效 |
| 重载 | `/mcp reload` | 重新读取配置并重连 |
| 重载 | WebUI 侧栏 MCP 菜单「刷新按钮」 | 立即重新挂载 |
| 查看 | `/mcp` | 查看各 MCP 服务连接状态 |
| 授权 | `/mcp trust` | 在 TUI / CLI 中信任工作区 MCP 配置 |

Skills 启停状态保存于 `~/.jeikcode/skills/disabled.json` 与 `.jeikcode/skills/disabled.json`（同样遵循项目级优先于全局级：项目文件可在 `enabled` 列表中显式开启全局禁用的技能，在 `disabled` 列表中显式禁用全局启用的技能）。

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
