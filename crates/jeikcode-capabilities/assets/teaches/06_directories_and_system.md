# 06 - 系统目录与全局文件配置指南 (Directories & System)

全局根目录路径：`~/.jeikcode/`（或 `$JEIKCODE_HOME`）。

---

## 1. 核心目录结构

| 目录 | 存放内容 | 热生效属性 |
| :--- | :--- | :--- |
| **`prompts/`** | 纯 Markdown 提示词块（`System Rules.md`、`Command Execution.md`、`Explore Strategy.md`、用户区 `Toolcall Batch.md`、自定义 `<Label>.md` 与 `order.json`） | **自动热生效**（按 mtime 自动重载，WebUI 激活页双向同步） |
| **`teaches/`** | 系统配置指南与知识库文档 | 系统内置/覆盖 |
| **`thesaurus/`** | 中英双语代码检索词林文件（`*.txt`） | **自动热生效**（下次检索自动重载） |
| **`skills/`** | 全局用户技能目录（子目录包含 `SKILL.md`） | 需触发热生效（`jeikcode_config(action="reload")`） |
| **`plugins/`** | 已安装插件市场与扩展 | 需触发热生效（`jeikcode_config(action="reload")`） |
| **`sessions/`** | 会话持久化数据、状态检查点与增量轨迹（`*.trace.jsonl` / `*.toolmetrics.jsonl`） | 历史资产 |
| **`eval/`** | 按 SHA-256 去重归档的上游请求上下文包（`bundles/`，自动配额裁剪） | 可按需清理 |
| **`datalog/`** | 结构化审计日志 | 可定期清理 |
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
| `.codegraphignore` | 符号索引与图谱构建忽略规则（噪声类：构建产物、依赖目录；**同时**作为 glob/grep 默认过滤，`include_ignored=true` 可打开） | 保存后下次建索引/搜索生效 |
| `.codegraphignore.graph` | 敏感凭据规则（`.env`/`.env.*`、`*.pem`、`*.key`、`id_rsa*`、`.ssh/`）：图谱建图与 glob/grep **无条件排除**；查看需使用 `read` 指定显式路径并经审批（Build 弹审核，Auto 自动继续） | 保存后下次建索引/搜索生效 |
| `webui-listen.json` | 桌面端与 WebUI 端口和 Token 配置 | 运行时更新 |
| `builtin-tools.txt` | 当前版本所有内置工具清单摘要 | 只读参考 |

---

## 3. 热生效与维护操作

1. **自动热生效文件**：
   - `prompts/*.md`、`prompts/order.json`、`preferences/user-wrap.md`、`preferences/AGENTS.md`、`thesaurus/*.txt`：编辑保存后无需任何操作，系统自动检测变更并在下一轮生效。
2. **非自动热生效文件**：
   - `config.toml`、`mcp.json`、`skills/`、`skills/disabled.json`：编辑保存后需触发重载（WebUI 设置面板保存/导入会自动触发重载并广播 SSE）：
     - Agent 端调用工具：`jeikcode_config(action="reload")`；
     - 界面输入命令：`/reload`（或 `/mcp reload`）；
     - WebUI 侧栏点击 MCP「刷新按钮」。
3. **磁盘空间清理**：
   - 可随时安全删除 `cache/`、`image-cache/`、`logs/`、`rewind/`、`eval/`，不会丢失任何配置或技能。
