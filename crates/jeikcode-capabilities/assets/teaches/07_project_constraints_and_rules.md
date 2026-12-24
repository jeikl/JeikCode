# 07 - 项目约束与业务规则配置指南

每轮对话自动读取生效。

## 指令层级

| 层级 | 候选路径，按顺序命中首个 | 作用 |
| :--- | :--- | :--- |
| 全局 | `~/.jeikcode/preferences/AGENTS.md`、`~/.jeikcode/preferences/JEIKCODE.md` | 跨项目个人偏好 |
| 项目 | `AGENTS.md`、`.jeikcode.md`、`JEIKCODE.md`、`CLAUDE.md` | 项目规范与约束 |

## 业务知识包

每类按顺序命中首个文件：

| 类别 | 候选路径 | 作用 |
| :--- | :--- | :--- |
| 名词表 | `.jeikcode/glossary.md`、`docs/glossary.md`、`glossary.md` | 业务名词映射到代码符号 |
| 业务规则 | `.jeikcode/rules.md`、`docs/rules.md`、`rules.md` | 业务流程与硬性约束 |
| 数据库字典 | `.jeikcode/dbwords.md`、`docs/dbwords.md`、`dbwords.md` | 表名、字段与关联说明 |

## 推荐项目结构

```text
my-project/
├── AGENTS.md
├── .codegraphignore          # 索引与检索忽略规则
├── .codegraphignore.graph    # 敏感文件排除规则
├── .jeikcode/
│   ├── mcp.json              # 项目 MCP，兼容根目录 .mcp.json
│   ├── preferences/
│   │   ├── memory.md         # 项目长期记忆
│   │   └── user-wrap.md      # 项目提问包装
│   ├── skills/disabled.json  # 项目禁用技能
│   ├── rules.md
│   ├── glossary.md
│   ├── dbwords.md
│   └── thesaurus/biz.txt     # 项目词林
└── .skills/
    └── deploy-check/SKILL.md # 项目技能
```
