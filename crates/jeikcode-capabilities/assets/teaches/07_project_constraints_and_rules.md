# 07 - 项目约束与业务规则配置指南 (Project Constraints & Rules)

---

## 1. 两层项目指令配置

系统自动匹配并把两层指令注入为**相互独立的块**：全局层 → `<user_preferences>` 块，项目层 → `<project_instructions>` 块：

| 层级 | 配置文件路径（按顺序匹配首个命中项） | 注入块 | 适用场景与差异说明 |
| :--- | :--- | :--- | :--- |
| **1. 全局层** | `~/.jeikcode/preferences/AGENTS.md`<br>`~/.jeikcode/preferences/JEIKCODE.md`（自动迁移旧版根目录文件） | `<user_preferences>` | 全局跨项目个人偏好。 |
| **2. 项目层** | `1. AGENTS.md`<br>`2. .jeikcode.md`<br>`3. JEIKCODE.md`<br>`4. CLAUDE.md`<br>（跨平台大小写不敏感匹配，创建时推荐使用 `AGENTS.md`） | `<project_instructions>` | **项目核心开发规范**（架构边界、代码风格、提交规范）。建议提交至 Git 仓库，团队共享。 |

> 核心安全网关与破坏性操作确认门不可被覆盖。

---

## 2. 三大业务知识包配置

系统支持在项目内放置 3 类专属知识文件，每轮对话前自动检测读取：

| 知识包类型 | 候选文件路径（按顺序首个命中即停） | 作用 |
| :--- | :--- | :--- |
| **业务名词表 (Glossary)** | `.jeikcode/glossary.md`<br>`docs/glossary.md`<br>`glossary.md` | 业务黑话与专业名词映射到代码符号/类名。 |
| **业务规则 (Rules)** | `.jeikcode/rules.md`<br>`docs/rules.md`<br>`rules.md` | 业务逻辑、审批流与状态机等硬性规则约束。 |
| **数据库字典 (DB Words)** | `.jeikcode/dbwords.md`<br>`docs/dbwords.md`<br>`dbwords.md` | 数据表名、字段含义与关联关系说明。 |

- **命中规则差异**：知识包按表格顺序**首个匹配即停**。例如找到 `.jeikcode/glossary.md` 后即停止检索，不会合并 `docs/glossary.md`。

---

## 3. 推荐项目配置结构

```text
my-project/
├── AGENTS.md                 # 项目架构边界与开发约束（详情见 §1）
├── .codegraphignore          # 项目索引/检索噪声忽略规则（补充全局 06）
├── .codegraphignore.graph    # 项目敏感凭据排除规则（补充全局 06）
├── .jeikcode/
│   ├── mcp.json              # 项目专属 MCP 配置（详情见 03；兼容根目录 .mcp.json）
│   ├── preferences/
│   │   ├── memory.md         # 项目长期记忆（详情见 01）
│   │   └── user-wrap.md      # 专属提问包装（详情见 01）
│   ├── skills/
│   │   └── disabled.json     # 项目级禁用技能清单
│   ├── rules.md              # 业务规则与状态机约束
│   ├── glossary.md           # 业务术语表
│   ├── dbwords.md            # 数据库表与字段说明
│   └── thesaurus/
│       └── biz.txt           # 业务双语词林（详情见 04）
└── .skills/
    └── deploy-check/
        └── SKILL.md          # 项目专属技能（详情见 03）
```

> 生效规则：`AGENTS.md`、`rules.md` / `glossary.md` / `dbwords.md`、`user-wrap.md` 与词林每轮自动读取生效；`mcp.json` 与 `skills/` 变更需重载（详情见 `00`）。
