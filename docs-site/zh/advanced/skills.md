# Skills 技能系统

JeikCode 支持模块化 Agent Skills。技能把领域规范、工作流、API 约定和提示词模板封装成可复用单元，可以由模型按需调用，也可以由用户显式插入。

## 1. 什么是 Agent Skill？

Skill 是包含**触发规则、使用说明与工作流模板**的独立目录。模型根据任务描述匹配技能，用户也可以通过输入框或斜杠命令主动调用。

## 2. 技能目录与优先级

JeikCode 按从低到高的顺序扫描以下目录：

### 全局

1. `~/.claude/skills`
2. `~/.agents/skills`
3. `~/.skills`
4. `~/.jeikcode/skills`（设置 `JEIKCODE_HOME` 时使用对应目录）

### 工作区

1. `<workspace>/.claude/skills`
2. `<workspace>/.agents/skills`
3. `<workspace>/.skills`
4. `<workspace>/skills`
5. `<workspace>/.jeikcode/skills`

后扫描的同名技能覆盖先扫描的技能，因此工作区 `.jeikcode/skills` 优先级最高。入口文件可命名为 `SKILL.md` 或 `skill.md`，大小写不敏感。

自定义斜杠命令不是 Skill：`~/.jeikcode/commands/`、`<workspace>/.jeikcode/commands/`、`.claude/commands/` 和 `.agents/commands/` 下的 `*.md` 只作为用户主动调用的模板。

## 3. WebUI 可视化管理

打开**系统设置 → MCP & Skills → Skills**，可以：

- 切换 Global / Workspace 作用域；
- 新建、编辑、导入和删除本地技能；
- 查看技能来源与功能介绍；
- 启用或停用技能；
- 保存后立即热重载。

侧栏**技能**面板用于快速浏览和启停；输入框 `+` 菜单可以插入 `/<skill-name>`。终端中可执行 `/skills` 查看当前技能，或执行 `/reload` 重载。

## 4. 停用状态

技能停用记录保存在：

- **全局**：`$JEIKCODE_HOME/skills/disabled.json`
- **项目**：`<workspace>/.jeikcode/skills/disabled.json`

任一作用域停用同名技能时，该技能都不会加载。删除对应记录即可重新启用。

## 5. `SKILL.md` 标准格式

每个技能是独立目录，入口文件顶部包含 YAML Frontmatter：

```markdown
---
name: code-review-expert
description: 对提交的代码进行深度安全与性能审计，检查空指针、并发竞态与资源泄露。
---

# 代码审计专家指南

你现在扮演核心架构师角色，针对用户提供的代码执行审查：

1. 并发与竞态：锁粒度、死锁和共享状态；
2. 资源生命周期：文件句柄、连接和流是否释放；
3. 安全：SQL 注入、反序列化和明文凭据；
4. 性能：重复对象克隆与意外 O(N²) 循环。

## 输出要求
- 优先列出严重级别最高的问题；
- 提供行号、修复建议和前后 Diff。
```

## 6. 渐进式目录与即时生效

复杂技能建议把参考资料和脚本拆到子目录，避免冷启动加载过多上下文：

```text
.skills/my-feature-expert/
├── SKILL.md
├── references/
│   └── api-spec.md
└── scripts/
    └── verify.sh
```

技能正文通过 `use_skill` 原样加载，`$ARGUMENTS`、`$N`、`${SKILL_DIR}` 与 `` !`cmd` `` 不会在技能层展开。自定义命令模板才会在发送前展开这些占位符。

保存技能后，WebUI 设置页或 `/reload` 会立即重载，新技能在下一轮对话中生效，无需重启进程。
