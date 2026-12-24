# JeikCode Configuration Knowledge Base Overview Index (Overview Index)

This directory serves as the progressive guide to the JeikCode global and workspace configuration architecture, allowing agents and developers to look up configuration syntax, parameters, and reload semantics.

## 1. Core Module Quick Reference

| No. | Module Category (`topic`) | File Path | Core Coverage |
| :--- | :--- | :--- | :--- |
| **01** | `prompts` | `teaches/01_prompts_and_context.md` | Built-in `Environment`, pure Markdown prompt blocks (`prompts/*.md` + `order.json`), `preferences/user-wrap.md` (hidden in UI bubbles), and hot-reload |
| **02** | `models` / `provider_accounts` | `teaches/02_models_and_providers.md` | Decoupled accounts & models, global language, reasoning gears, reasoning history back-transmission, token limits, generic gateway compatibility knobs |
| **03** | `mcp` / `skills` | `teaches/03_mcp_and_skills.md` | `jeikcode mcp add` CLI, `mcp.json`, WebUI/TUI `/mcp` & reload, `SKILL.md` authoring & `/skills`, plugin management |
| **04** | `thesaurus` / `cilin` | `teaches/04_thesaurus_and_retrieval.md` | Cilin `thesaurus/*.txt` mappings, bilingual code search relevance, domain dictionary tuning |
| **05** | `tools` / `timeouts` | `teaches/05_tools_and_timeouts.md` | `[tools.bash]` command limits, `[tools.timeouts]` short budgets, `[tools.tool_output]` allowlist, `[coding]` streaming timeouts, `[subagent]` round cap, proxy, and UI settings |
| **06** | `directories` / `files` | `teaches/06_directories_and_system.md` | `~/.jeikcode/` directory layout & file catalog, maintenance and cleanup |
| **07** | `project` / `rules` | `teaches/07_project_constraints_and_rules.md` | Two-tier instructions (`~/.jeikcode/preferences/{AGENTS.md,JEIKCODE.md}` → `<user_preferences>`; project `AGENTS.md` → `<project_instructions>`), domain knowledge packs (rules.md, glossary.md, dbwords.md) |
| **08** | `updates` / `upgrade` | `teaches/08_updates_and_releases.md` | Update endpoints (github.com/jeikl/JeikCode / latest.json), self-update commands (/upgrade), environment variable overrides |
| **09** | `session` | `teaches/09_session_diagnostics.md` | Session shard lookup command, core tables/columns, and `zstd` header |

---

## 2. Configuration Reload & Effective Semantics

Modifying configuration **never requires restarting the JeikCode process**. Reload semantics by file type:

| Configuration Type | Target File | Reload Semantics |
| :--- | :--- | :--- |
| **Prompts & Rules** | `prompts/*.md`<br>`prompts/order.json`<br>`preferences/user-wrap.md` | **Dynamic hot-reload**: Automatically reloaded based on file mtime; takes effect on the next turn (`user-wrap.md` and prefix/suffix wraps hide in UI bubbles while reaching the model). |
| **Search Thesaurus** | `thesaurus/*.txt` | **Dynamic hot-reload**: Automatically reloaded upon save; takes effect on next code search. |
| **Project Instructions & Knowledge Packs** | `preferences/AGENTS.md` / `AGENTS.md`<br>`rules.md`, `glossary.md`, `dbwords.md` | **Dynamic hot-reload**: Read fresh at the start of every turn (global preferences and memory live under `preferences/` with auto-migration). |
| **Main Configuration** | `~/.jeikcode/config.toml` | **Active reload**:<br>• Agent invokes tool `jeikcode_config(action="reload")` (takes effect next turn);<br>• WebUI / TUI enter `/reload`. |
| **MCP External Tools** | `~/.jeikcode/mcp.json`<br>`.jeikcode/mcp.json` / `.mcp.json`<br>CLI `jeikcode mcp add` | **Active reload / WebUI live sync**:<br>• Agent invokes tool `jeikcode_config(action="reload")`;<br>• WebUI / TUI enter `/mcp reload`;<br>• WebUI Settings and Sidebar stay live-synced via SSE. |
| **Skills** | `skills/<name>/SKILL.md`<br>`skills/disabled.json` | **Active reload / WebUI live sync**: Invoke `jeikcode_config(action="reload")`, enter `/reload`, or toggle/import in WebUI to broadcast reload immediately. |
