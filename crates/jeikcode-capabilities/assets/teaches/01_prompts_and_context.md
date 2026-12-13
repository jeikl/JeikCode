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
| `70` | `<user_prompt name="<Label>">`（`synthetic`） | 全局 `~/.jeikcode/prompts/<Label>.md`<br>工作区 `<workspace>/.jeikcode/prompts/<Label>.md`（**工作区覆盖全局**）<br>内置默认：`Toolcall Batch.md`（固定于首条真实提问前） | 按 mtime 动态热重载 |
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
- 内置用户区资产 `Toolcall Batch`（`usr-1`，`kind=core_editable`）随二进制与 `prompts/Toolcall Batch.md` 下发，默认启用并位于首条真实提问之前；可在设置页编辑正文、启停或单块重置（恢复默认即恢复随包内置正文），不可重命名或删除。工作区自定义用户块不会吞掉该内置资产，仅同名块可显式覆盖。
- WebUI 中可拖动块左侧 6 点手柄调整顺序或在 System / User 区之间移动；`Restore Defaults` 仅重置编辑器草稿，点击 `Save` 后才写入磁盘生效。

### 2.2 `preferences/user-wrap.md` 与 `First User Query`

- **`preferences/user-wrap.md`（每轮包裹）**：使用 `{{input}}` 嵌入用户原始输入（`#` 开头注释行自动跳过）：
  ```markdown
  {{input}}
  ```
- **`First User Query`（首轮包裹）**：在 `order.json` 中通过 `first_user_query.prefix` 与 `suffix` 包裹经过 `user-wrap.md` 渲染后的首轮输入（对应编辑框中的 `{{user_input_wrap}}`），运行时在其后自动追加只读 `<system-reminder>`（注入 `{{current_date}}` 与 `{{current_session_id}}`）。
- **前后端显示隔离（`Message.display_text`）**：Kernel 在包装前将用户原始输入存为 `Message.display_text`。后端将完整包装与 `<system-reminder>` 发送给模型，前端聊天气泡、大纲与自动命名仅展示 `Message.display_text`；保存自定义提示词或包装后，发送一条测试消息观察模型回复即可验证生效。

---

## 3. 零配置全窗口自适应上下文治理与分层无损压缩

JeikCode 自动读取当前模型的 `context_window`，按有效输入水印 $W = \text{window} - \min(20\text{K}, \text{window}/4)$ 分层治理上下文（`compact_threshold` / `compact_max_tokens` / `no_fold_tools` 仍支持显式配置；旧版 `max_bytes` / `terminal_max_bytes` 已由动态压缩取代、不再从 `config.toml` 读取）：

- **完整 Turn 与 Steer 归并**：中途转向（Steer 转出成功或立即发出中断续接）与原请求归为同一个完整 Turn，绝不切碎热保护窗口。
- **L0 入口治理**：按有效输入预算连续自适应缩放工具输出：通用工具折叠线在 `16～42 KiB`（`256K` 基准 `26 KiB`），`read` 本地源码与目录单页在 `< 256K` 小窗缩放在 `500～850 行 / 28～46 KiB`、`>= 256K` 封顶 `900 行 / 50 KiB`，`bash` 与 `grep` 目录直通线保持保守双档（`<= 64K` 为 `16 KiB`，其余 `20 KiB`），已移除单批并发软预算；采用懒落盘，仅在确实去噪缩减或折叠时写入 `ArtifactStore`。
- **Tier-1 热 3 轮外无损脱脂（0 LLM 费用）**：仅在完整 Turn 边界触发（中回合绝不破热缓存），保护最近 3 个完整 Turn 与活跃编辑文件的最新一次 `read`。满足「冷缓存闲置 `>= 5` 分钟且可省 `>= 4K` tokens」或「热脉冲四锁 `AND`：使用量 `>= min(0.45*W, 250K)` 且可省 `>= max(16K, 15%)` 且距上次脉冲 `>= 3` 个新冷轮 且 距上次已提交压缩边界净增量 `>= min(0.18*W, 150K)`（大压缩或手动 `/compact` 提交时基线持久化重置）」时，将旧工具输出、冷 `read`（含 `artifact://` 回读）与旧工具产图原地折叠为单行存根并懒落盘生成 `artifact_id`（不打 `.pin`，纳入 `ArtifactWatchdog` 3 天/LRU 清洁工体系）。
- **Tier-1.5 工程降级与 Tier-2 锚定摘要（默认 `0.88 * W`）**：达到大压缩水位时，先临时收窄保护至仅当前完整 Turn 做无 LLM 存根抢救；若压回 `< Tier2 * 0.85` 则跳过 LLM 摘要，否则执行 Tier-2 锚定 LLM 摘要并将原文归档打 `.pin`，同时保留 `clamp(0.25*W, 8K, 256K)` + 当前 Turn 的尾窗。中回合采用双闩锁，允许 Tier-1.5 抢救后同 Turn 再涨到线时平滑升级 Tier-2。
- **Tier-3 兜底**：预发送估算 `>= 1.0 * W` 或上游返回 HTTP 400 Overflow 时自动触发紧急阶梯压缩。
- **瞬态提醒收敛**：运行期行为纠偏提醒（如 `code_explore` 游荡提醒）采用 `LATEST_ONLY` 瞬态追加发包，不写入持久工具结果或对话历史堆积；日期、会话 ID 与回合头后台状态继续在 `turn_start` 锚定于用户提问尾部以保前缀稳定。

---

## 4. 指南读取顺序

- 宿主机存在 `~/.jeikcode/teaches/` 时，`jeikcode_config(action="guide")` 优先读取磁盘目录，否则读取编译内置文档。
