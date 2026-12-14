# 项目指令与提示词规范

JeikCode 将系统提示词、项目规则、用户偏好和永久记忆分层管理。全局配置位于 `~/.jeikcode/`，项目配置位于工作区根目录或 `.jeikcode/` 下；修改后会自动热重载。

## 1. 提示词块与作用域

系统提示词采用纯 Markdown 模块，按全局与工作区两层加载：

- **全局**：`~/.jeikcode/prompts/*.md`
- **工作区**：`<workspace>/.jeikcode/prompts/*.md`
- **顺序与开关**：对应目录下的 `order.json`，记录模块顺序、启用状态、角色与首次提问配置。

默认模块包括 `System Rules.md`、`Command Execution.md` 和 `Explore Strategy.md`，以及内置用户区资产 `Toolcall Batch.md`（注入于首条真实用户提问之前）。`Environment` 是内置只读运行时信息，不对应磁盘文件。

在 WebUI 的**系统设置 → 提示词**中，可以切换 Global / Workspace，直接编辑模块、拖拽排序、启停模块，并预览 `user-wrap` 与首次用户输入。

## 2. 项目指令与全局偏好

### 项目指令

项目规则从工作区根目录按以下顺序选择第一个非空文件，匹配不区分大小写：

1. `AGENTS.md`
2. `.jeikcode.md`
3. `JEIKCODE.md`
4. `CLAUDE.md`

项目指令会注入 `<project_instructions>`，用于编码风格、分支规范、架构约束和测试流程。项目规则优先于全局个人偏好与默认系统规则。

### 全局个人偏好

跨项目的个人偏好位于：

- `~/.jeikcode/preferences/AGENTS.md`
- `~/.jeikcode/preferences/JEIKCODE.md`

旧版根目录文件会自动迁移到 `preferences/`。全局偏好注入 `<user_preferences>`，只在不与项目规则冲突时生效。

### 缓存稳定性

项目指令、全局偏好和知识包在会话中保持稳定；上下文压缩不会丢弃这些规则，从而保护 Prompt Caching 前缀。

## 3. 用户提问包装（`user-wrap.md`）

`user-wrap.md` 会在每次提交用户输入时自动包装内容。读取优先级为：

1. `<workspace>/.jeikcode/preferences/user-wrap.md`
2. `<workspace>/user-wrap.md`
3. `~/.jeikcode/preferences/user-wrap.md`

模板必须包含 <span v-pre><code>{{input}}</code></span> 占位符：

::: v-pre
```markdown
请针对以下需求给出实现方案：

{{input}}

要求：
1. 保持向后兼容；
2. 修改后运行相关测试；
3. 用简体中文说明结果。
```
:::

保存后下一条用户输入立即使用新模板，无需重启。

## 4. 永久记忆（`memory.md`）

记忆用于跨会话保存技术事实、私有镜像源和个人偏好：

- **全局**：`~/.jeikcode/preferences/memory.md`
- **项目**：`<workspace>/.jeikcode/preferences/memory.md`

在终端中快速记录：

```text
/remember 本项目所有 API 响应统一包装为 ApiResponse<T>
/remember -g 所有提交信息使用 Conventional Commits
```

记忆以 `synthetic User` 消息注入，受 `sacred_floor` 保护，多轮对话和 `/compact` 后仍然保留。

## 5. WebUI 可视化管理

**系统设置 → 提示词**提供完整的管理界面：

- Global / Workspace 作用域切换；
- Markdown 模块编辑、排序与启停；
- `user-wrap` 和首次用户输入预览；
- 未保存提醒与 `Ctrl+S` / `Cmd+S` 保存；
- GitHub 共同署名规范开关。

终端中仍可使用 `/init` 生成项目 `AGENTS.md`，或直接编辑对应 Markdown 文件。
