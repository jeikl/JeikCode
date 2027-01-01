# 01 - 系统提示词与输入包装配置指南

## 挂载顺序与生效方式

| 顺序 | 内容 | 路径 | 生效方式 |
| :--- | :--- | :--- | :--- |
| `10` | 内置 `Environment` | 内置只读 | 随程序内置 |
| `20` | `System Rules.md` | `~/.jeikcode/prompts/System Rules.md` | 动态热重载 |
| `25` | `Command Execution.md` | `~/.jeikcode/prompts/Command Execution.md` | 动态热重载 |
| `26` | `Explore Strategy.md` | `~/.jeikcode/prompts/Explore Strategy.md` | 动态热重载 |
| `27+` | 自定义系统块 | `~/.jeikcode/prompts/<Label>.md`、`<workspace>/.jeikcode/prompts/<Label>.md` | 动态热重载，工作区追加 |
| `30` | `<available_skills>` | `~/.jeikcode/skills/`、`<workspace>/.skills/` | `jeikcode_config(action="reload")` 或 `/reload` |
| `40` | `<mcp_server_instructions>` | `~/.jeikcode/mcp.json`、`<workspace>/.jeikcode/mcp.json` 或 `.mcp.json` | `jeikcode_config(action="reload")` 或 `/reload` |
| `50` | `<memory>` | `~/.jeikcode/preferences/memory.md`、`<workspace>/.jeikcode/preferences/memory.md` | 会话启动读取，合并 |
| `55` | `<user_preferences>` | `~/.jeikcode/preferences/{AGENTS.md,JEIKCODE.md}` | 每轮读取 |
| `60` | `<project_instructions>` | `<workspace>/AGENTS.md` 等与知识包 | 每轮读取 |
| `70` | `<user_prompt name="<Label>">` | `~/.jeikcode/prompts/<Label>.md`、`<workspace>/.jeikcode/prompts/<Label>.md`、内置 `Toolcall Batch.md` | 动态热重载，工作区覆盖全局 |
| `80+` | 输入包装与首轮上下文 | `preferences/user-wrap.md`、`order.json` 的 `first_user_query` | 动态热重载，工作区优先 |

## 自定义块与 `prompts/order.json`

正文写入 `prompts/<Label>.md`，在 `prompts/order.json` 注册顺序与开关：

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

- `role="system"` 设 `tag` 会包裹 `<tag>...</tag>`；`role="user"` 会包裹 `<user_prompt name="<Label>">`。
- `prompts/Toolcall Batch.md` 为内置默认用户块，可用工作区同名块覆盖。

## 输入包装

- `preferences/user-wrap.md`：每轮包裹用户输入，用 `{{input}}` 嵌入原文。
- `order.json` 的 `first_user_query.prefix` / `suffix`：仅首轮包裹 `{{user_input_wrap}}`，可用 `{{current_date}}` 与 `{{current_session_id}}`。
- 包装内容只发给模型，界面只显示用户输入原文。

## 指南覆盖

`~/.jeikcode/teaches/` 下存在同名文档时优先读取磁盘文件。
