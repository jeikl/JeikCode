# 07 - Project Constraints and Rules Configuration Guide (Project Constraints & Rules)

---

## 1. Two-Tier Project Instruction Hierarchy

The system resolves and injects project instructions as **two independent blocks**: the global tier → `<user_preferences>`, the project tier → `<project_instructions>` (both are frozen synthetic-user blocks placed before the first real query, inside the compaction-protected floor):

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

## 3. Project-Specific Capability Extension Paths

| Extension | Path Location |
| :--- | :--- |
| **Project Skills** | `<workspace>/.skills/<skill-name>/SKILL.md` or `<workspace>/.jeikcode/skills/<skill-name>/SKILL.md` |
| **Prompt Wrap** | `<workspace>/.jeikcode/preferences/user-wrap.md`, `<workspace>/.jeikcode/user-wrap.md`, or `<workspace>/user-wrap.md` |
| **Project MCP** | `<workspace>/.jeikcode/mcp.json` (preferred) or legacy `<workspace>/.mcp.json` |
| **Project Thesaurus** | `<workspace>/.jeikcode/thesaurus/*.txt` |
| **Index/Search Ignore** | `<workspace>/.codegraphignore` (Noise rules for code graph and the default glob/grep filter; `include_ignored=true` opens them) |
| **Sensitive Credential Rules (Graph + Default Search Exclusion)** | `<workspace>/.codegraphignore.graph` (`.env`, secrets, SSH keys are hidden from graph indexing and excluded from glob/grep by default; `include_sensitive=true` enables approved search) |

---

## 4. Recommended Project Directory Layout

```text
my-project/
├── AGENTS.md                 # Project architecture boundaries & development constraints
├── .jeikcode/
│   ├── mcp.json              # Preferred project-specific MCP config (legacy .mcp.json fallback)
│   ├── preferences/
│   │   ├── memory.md         # Project long-term memory
│   │   └── user-wrap.md      # Project-specific prompt wrapper
│   ├── skills/
│   │   └── disabled.json     # Project disabled skills list
│   ├── rules.md              # Business logic & state machine rules
│   ├── glossary.md           # Business terminology glossary
│   ├── dbwords.md            # Database schema dictionary
│   └── thesaurus/
│       └── biz.txt           # Project bilingual thesaurus
└── .skills/
    └── deploy-check/
        └── SKILL.md          # Project-specific deployment skill
```

---

## 5. Reload & Effective Semantics

- **Automatic Hot-Reload**: `AGENTS.md`, `preferences/AGENTS.md`, `JEIKCODE.md`, `rules.md`, `glossary.md`, `dbwords.md`, `preferences/user-wrap.md`, and `thesaurus/*.txt` are read fresh at the start of every turn, **never requiring a restart or reload**.
- **Active Reload Required**: Modifying project-level `.jeikcode/mcp.json`, `.mcp.json`, `skills/disabled.json`, or `.skills/` requires calling `jeikcode_config(action="reload")` or entering `/mcp reload` or `/reload` (WebUI saves reload automatically).
