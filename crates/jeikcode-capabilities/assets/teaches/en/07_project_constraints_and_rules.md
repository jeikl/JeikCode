# 07 - Project Rules and Business Knowledge Guide

Reloaded automatically every turn.

## Instruction Layers

| Layer | Candidate Paths, First Match Wins | Purpose |
| :--- | :--- | :--- |
| Global | `~/.jeikcode/preferences/AGENTS.md`, `~/.jeikcode/preferences/JEIKCODE.md` | Cross-project personal preferences |
| Project | `AGENTS.md`, `.jeikcode.md`, `JEIKCODE.md`, `CLAUDE.md` | Project standards and constraints |

## Business Knowledge Packs

First matching file wins per category:

| Category | Candidate Paths | Purpose |
| :--- | :--- | :--- |
| Glossary | `.jeikcode/glossary.md`, `docs/glossary.md`, `glossary.md` | Maps business terms to code symbols |
| Rules | `.jeikcode/rules.md`, `docs/rules.md`, `rules.md` | Workflows and domain constraints |
| Database Dictionary | `.jeikcode/dbwords.md`, `docs/dbwords.md`, `dbwords.md` | Tables, columns, and relationships |

## Recommended Layout

```text
my-project/
├── AGENTS.md
├── .codegraphignore          # Index and search ignore rules
├── .codegraphignore.graph    # Sensitive-file exclusion rules
├── .jeikcode/
│   ├── mcp.json              # Project MCP; falls back to root .mcp.json
│   ├── preferences/
│   │   ├── memory.md         # Project memory
│   │   └── user-wrap.md      # Project prompt wrapper
│   ├── skills/disabled.json  # Disabled project skills
│   ├── rules.md
│   ├── glossary.md
│   ├── dbwords.md
│   └── thesaurus/biz.txt     # Project thesaurus
└── .skills/
    └── deploy-check/SKILL.md # Project skill
```
