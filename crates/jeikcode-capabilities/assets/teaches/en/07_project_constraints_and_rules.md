# 07 - Project Constraints and Rules Configuration Guide (Project Constraints & Rules)

---

## 1. Two-Tier Project Instruction Hierarchy

The system resolves and injects project instructions as **two independent blocks**: the global tier → `<user_preferences>`, the project tier → `<project_instructions>`:

| Tier | File Path (First matching hit in order) | Inject Block | Purpose & Nuances |
| :--- | :--- | :--- | :--- |
| **1. Global Tier** | `~/.jeikcode/preferences/AGENTS.md`<br>`~/.jeikcode/preferences/JEIKCODE.md` (auto-migrated from root) | `<user_preferences>` | Universal cross-project personal preferences. |
| **2. Project Tier** | `1. AGENTS.md`<br>`2. .jeikcode.md`<br>`3. JEIKCODE.md`<br>`4. CLAUDE.md`<br>(matched case-insensitively across all platforms; `AGENTS.md` recommended) | `<project_instructions>` | **Core project standards** (architecture boundaries, coding style, commit rules). Recommended to commit to Git for team sharing. |

> Core safety gates and destructive-operation confirmation gates remain non-overridable.

---

## 2. Three Domain Business Knowledge Packs

The system supports 3 specialized domain knowledge files within the project, checked and read at the start of every turn:

| Knowledge Pack | Candidate File Paths (First matching hit stops search) | Purpose |
| :--- | :--- | :--- |
| **Domain Glossary (`glossary.md`)** | `.jeikcode/glossary.md`<br>`docs/glossary.md`<br>`glossary.md` | Maps business jargon and domain concepts to code symbols and classes. |
| **Business Rules (`rules.md`)** | `.jeikcode/rules.md`<br>`docs/rules.md`<br>`rules.md` | Business logic, approval workflows, and state machine constraints. |
| **Database Dictionary (`dbwords.md`)** | `.jeikcode/dbwords.md`<br>`docs/dbwords.md`<br>`dbwords.md` | Table names, column definitions, and entity relationship mappings. |

- **Search Semantics**: Knowledge packs stop at the **first hit** in the candidate order. For example, finding `.jeikcode/glossary.md` immediately stops searching and does not merge with `docs/glossary.md`.

---

## 3. Recommended Project Directory Layout

```text
my-project/
├── AGENTS.md                 # Project architecture boundaries & standards (details in §1)
├── .codegraphignore          # Project index/search noise ignore rules (extends global 06)
├── .codegraphignore.graph    # Project sensitive-credential exclusion rules (extends global 06)
├── .jeikcode/
│   ├── mcp.json              # Project MCP config (details in 03; legacy .mcp.json fallback)
│   ├── preferences/
│   │   ├── memory.md         # Project long-term memory (details in 01)
│   │   └── user-wrap.md      # Project prompt wrapper (details in 01)
│   ├── skills/
│   │   └── disabled.json     # Project disabled skills list
│   ├── rules.md              # Business logic & state machine rules
│   ├── glossary.md           # Business terminology glossary
│   ├── dbwords.md            # Database schema dictionary
│   └── thesaurus/
│       └── biz.txt           # Project bilingual thesaurus (details in 04)
└── .skills/
    └── deploy-check/
        └── SKILL.md          # Project deployment skill (details in 03)
```

> Reload semantics: `AGENTS.md`, `rules.md` / `glossary.md` / `dbwords.md`, `user-wrap.md`, and thesaurus files reload automatically every turn; `mcp.json` and `skills/` require a reload (see `00`).
