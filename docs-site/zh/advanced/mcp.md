# 模型上下文协议

JeikCode 原生支持 **Model Context Protocol (MCP)**，可以把外部数据库、第三方 API、浏览器自动化、文件系统等工具接入 Agent。

## 1. 配置位置与作用域

MCP 配置分为全局和工作区两层：

- **全局**：`$JEIKCODE_HOME/mcp.json`，默认是 `~/.jeikcode/mcp.json`；
- **工作区**：优先读取 `<workspace>/.jeikcode/mcp.json`，不存在时使用 `<workspace>/.mcp.json`。

工作区配置适合随 Git 共享；全局配置用于个人工具和服务。同名服务在工作区中会覆盖全局定义，禁用状态则在两层之间合并。

在 WebUI 的**系统设置 → MCP & Skills**中切换 **Global / Workspace**，可以分别管理两层配置。全局视图不会混入工作区覆盖项。

## 2. WebUI 管理与状态

**系统设置 → MCP & Skills**提供完整配置界面：

- Global / Workspace 作用域切换；
- 表单与 JSON 两种编辑方式；
- 服务启用、停用、信任与重连；
- 连接状态和工具清单查看；
- 保存后热重载，无需重启 JeikCode。

侧栏 **MCP** 面板适合快速查看 Running / Failed / Blocked 状态。项目级配置来自未信任仓库时会被阻止执行；在设置中确认信任，或在终端执行 `/mcp trust` 后即可加载。

## 3. CLI 快速配置

```bash
# 添加到当前工作区：优先 .jeikcode/mcp.json，否则 .mcp.json
jeikcode mcp add playwright npx @playwright/mcp@latest

# 添加到全局 ~/.jeikcode/mcp.json
jeikcode mcp add playwright npx -y @playwright/mcp@latest --global

# 指定工作区
jeikcode mcp add playwright npx @playwright/mcp@latest -C /path/to/repo

# GitHub 官方远程 MCP
jeikcode mcp add-github-oauth github --global
jeikcode mcp login github
```

常用命令：

```bash
jeikcode mcp list
jeikcode mcp reload
jeikcode mcp trust
```

## 4. `scope` 生命周期模式

`scope` 决定连接和进程的共享边界：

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

- **`project`（默认）**：同一工作区内的前台、后台会话和终端共享连接，由项目连接池复用。
- **`session`**：每个会话拥有独立 transport 与进程，适合浏览器登录态、设计器或其他有状态服务。
- **`global`**：在全局配置中声明，跨工作区共享同一服务实例，适合无状态公共工具。

## 5. 进程回收与并发

会话闲置超过 `[mcp.session] idle_ttl_secs`（默认 600 秒）后，JeikCode 会关闭会话级 MCP 进程；下次调用时自动重启。会话删除或 JeikCode 退出会清理全部 MCP 进程。

每个服务可通过 `maxConcurrentCalls` 限制并发调用数，默认 `8`，范围 `1–64`。有状态服务建议设为 `1`，无状态查询服务可以保留默认值。
