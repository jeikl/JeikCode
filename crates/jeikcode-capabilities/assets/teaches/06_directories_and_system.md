# 06 - 系统目录与全局文件配置指南 (Directories & System)

全局根目录路径：`~/.jeikcode/`（或 `$JEIKCODE_HOME`）。

---

## 1. 核心目录结构

| 目录 | 存放内容 | 热生效属性 |
| :--- | :--- | :--- |
| **`prompts/`** | 提示词块与 `order.json`（详情与内置文件名见 `01`） | **自动热生效**（按 mtime 自动重载，WebUI 激活页双向同步） |
| **`teaches/`** | 用户自定义配置指南覆盖目录 | 存在时优先于程序内置文档 |
| **`thesaurus/`** | 中英双语代码检索词林文件（`*.txt`） | **自动热生效**（下次检索自动重载） |
| **`skills/`** | 全局用户技能目录（子目录包含 `SKILL.md`） | 需触发热生效（`jeikcode_config(action="reload")`） |
| **`plugins/`** | 已安装插件市场与扩展 | 需触发热生效（`jeikcode_config(action="reload")`） |
| **`data/`** | 会话 SQLite 数据库（`catalog.db`、`shards/`、`telemetry.db`、`blobs/`；表与字段见 `09`） | 核心数据 |
| **`sessions/`** | 旧版扁平会话文件（迁移后仅作兼容或归档） | 历史资产 |
| **`eval/`** | 按 SHA-256 去重归档的上游请求上下文包（`bundles/`，自动配额裁剪） | 可按需清理 |
| **`cache/`** | AST 语法树与符号索引临时缓存 | 可安全删除（自动重建） |
| **`image-cache/`** | 视觉模型图片预处理临时缓存 | 可安全删除 |
| **`logs/`** | 运行时输出日志与错误记录 | 可安全删除 |
| **`rewind/`** | 代码与对话回滚检查点 | 可安全删除 |

---

## 2. 根级配置文件与状态文件

| 文件名 | 用途 | 热生效属性 |
| :--- | :--- | :--- |
| **`config.toml`** | 主配置文件（模型、API Key、超时、UI、代理） | 需触发热生效（调用 `jeikcode_config(action="reload")` 或 `/reload`） |
| **`auth.toml`** | OAuth Token 与敏感凭据 | 运行时动态读取 |
| **`mcp.json`** | 全局外部 MCP 工具配置 | 需触发热生效（调用 `jeikcode_config(action="reload")` 或 `/mcp reload`） |
| **`preferences/memory.md`** | 跨会话长期记忆文件（从根目录旧 `memory.md` 自动迁移） | 启动会话时读取 |
| **`preferences/user-wrap.md`** | 用户提问外层包装模板（从根目录旧 `user-wrap.md` 自动迁移；前端隐藏） | **自动热生效**（下一轮对话生效） |
| **`preferences/AGENTS.md`** | 全局个人偏好指令（从根目录旧 `AGENTS.md` / `JEIKCODE.md` 自动迁移） | **自动热生效**（每轮开始读取） |
| `.codegraphignore` | 全局默认忽略规则（构建产物、依赖目录等噪声；项目可同名扩展） | 保存后下次建索引/检索生效 |
| `.codegraphignore.graph` | 全局敏感凭据排除规则（`.env`/`.env.*`、`*.pem`、`*.key`、`id_rsa*`、`.ssh/`；项目可同名扩展） | 保存后下次建索引/检索生效 |
| `runtime/webui-listen.json` | 桌面端与 WebUI 端口和 Token 配置 | 运行时更新 |

---

## 3. 磁盘空间清理

- 可随时安全删除 `cache/`、`image-cache/`、`logs/`、`rewind/`、`eval/`，不会丢失任何配置或技能；各目录与文件的热重载方式见上方表格或 `00` 导航总表。
