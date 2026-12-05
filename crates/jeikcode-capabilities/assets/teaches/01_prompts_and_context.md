# 01 - 系统提示词与上下文机制 (Prompts & Context)

---

## 1. 挂载顺序、文件与热重载

- `Role::System`（`10`–`27+`）：全局系统提示词 + 工作区系统提示词（追加）。
- `Role::User`（`30`–`80+`）：固定运行块 + 自定义用户块 + 首条真实提问。
- 顺序 `10`–`70` 的前缀块位于 `sacred_floor` 压缩保护区内，上下文压缩期间保持保留。

| 顺序 | 块 / 组件 | 路径与作用域（合并策略） | 热重载 |
| :--- | :--- | :--- | :--- |
| `10` | 内置 `Environment` | 编译内建只读 | 随程序内置 |
| `20` | `System Rules.md` | 全局 `~/.jeikcode/prompts/System Rules.md` | 按 mtime 动态热重载 |
| `25` | `Command Execution.md` | 全局 `~/.jeikcode/prompts/Command Execution.md` | 按 mtime 动态热重载 |
| `26` | `Explore Strategy.md` | 全局 `~/.jeikcode/prompts/Explore Strategy.md` | 按 mtime 动态热重载 |
| `27+` | 自定义系统块（`role="system"`） | 全局 `~/.jeikcode/prompts/<Label>.md`<br>工作区 `<workspace>/.jeikcode/prompts/<Label>.md`（**追加**） | 按 mtime 动态热重载 |
| `30` | `<available_skills>`（`synthetic`） | 全局 `~/.jeikcode/skills/`、`~/.jeikcode/skills/disabled.json`<br>工作区 `<workspace>/.skills/`、`<workspace>/.jeikcode/skills/disabled.json`（过滤） | `jeikcode_config(action="reload")` 或 `/reload` |
| `40` | `<mcp_server_instructions>`（`synthetic`） | 全局 `~/.jeikcode/mcp.json`<br>工作区 `<workspace>/.jeikcode/mcp.json`（回退 `.mcp.json`）（合并） | `jeikcode_config(action="reload")` 或 `/reload` |
| `50` | `<memory>`（`synthetic`） | 全局 `~/.jeikcode/preferences/memory.md`<br>工作区 `<workspace>/.jeikcode/preferences/memory.md`（**合并**） | 会话启动读取 |
| `55` | `<user_preferences>`（`synthetic`） | 全局 `~/.jeikcode/preferences/{AGENTS.md,JEIKCODE.md}` | 每轮按 mtime 读取 |
| `60` | `<project_instructions>`（`synthetic`） | 工作区 `<workspace>/AGENTS.md` 等与知识包 | 每轮按 mtime 读取 |
| `70` | `<user_prompt name="<Label>">`（`synthetic`） | 全局 `~/.jeikcode/prompts/<Label>.md`<br>工作区 `<workspace>/.jeikcode/prompts/<Label>.md`（**工作区覆盖全局**） | 按 mtime 动态热重载 |
| `80+` | 用户提问包装与首轮上下文 | `preferences/user-wrap.md` 每轮生效；`order.json` 中的 `first_user_query` 仅在会话首轮生效（均优先使用工作区配置，否则回退全局 `~/.jeikcode/`） | 按 mtime 动态热重载 |

---

## 2. 配置写法、模板变量与显示隔离

### 2.1 自定义块与 `prompts/order.json`

新增或调整块时，将正文写入 `prompts/<Label>.md` 并在同目录 `prompts/order.json` 注册顺序与开关：

```json
{
  "version": 1,
  "blocks": [
    {
      "id": "sys-2",
      "label": "System Rules",
      "role": "system",
      "kind": "core_editable",
      "tag": "system_rules",
      "enabled": true
    },
    {
      "id": "user-custom-1",
      "label": "Project Tone",
      "role": "user",
      "kind": "custom",
      "enabled": true
    }
  ],
  "first_user_query": {
    "prefix": "",
    "suffix": ""
  }
}
```

- `label` 对应文件名 `<Label>.md`（仅限合法路径字符，排除 `.`、`..`、`\ / : * ? " < > |` 与控制字符）；`role="system"` 设置 `tag` 时自动补全 `<tag>...</tag>`，`role="user"` 运行时自动包裹为 `<user_prompt name="<Label>">`。
- WebUI 中可拖动块左侧 6 点手柄调整顺序或在 System / User 区之间移动；`Restore Defaults` 仅重置编辑器草稿，点击 `Save` 后才写入磁盘生效。

### 2.2 `preferences/user-wrap.md` 与 `First User Query`

- **`preferences/user-wrap.md`（每轮包裹）**：使用 `{{input}}` 嵌入用户原始输入（`#` 开头注释行自动跳过）：
  ```markdown
  {{input}}
  ```
- **`First User Query`（首轮包裹）**：在 `order.json` 中通过 `first_user_query.prefix` 与 `suffix` 包裹经过 `user-wrap.md` 渲染后的首轮输入（对应编辑框中的 `{{user_input_wrap}}`），运行时在其后自动追加只读 `<system-reminder>`（注入 `{{current_date}}` 与 `{{current_session_id}}`）。
- **前后端显示隔离（`Message.display_text`）**：Kernel 在包装前将用户原始输入存为 `Message.display_text`。后端将完整包装与 `<system-reminder>` 发送给模型，前端聊天气泡、大纲与自动命名仅展示 `Message.display_text`；保存自定义提示词或包装后，发送一条测试消息观察模型回复即可验证生效。

---

## 3. 指南读取顺序

- 宿主机存在 `~/.jeikcode/teaches/` 时，`jeikcode_config(action="guide")` 优先读取磁盘目录，否则读取编译内置文档。
