# 06 - Directories and System Files Configuration Guide (Directories & System)

Global root directory path: `~/.jeikcode/` (or `$JEIKCODE_HOME`).

---

## 1. Core Directory Layout

| Directory | Content Description | Reload Semantics |
| :--- | :--- | :--- |
| **`prompts/`** | Pure Markdown prompt blocks and `order.json` (details in `01`) | **Automatic hot-reload** (Reloaded based on file mtime with WebUI active-tab sync) |
| **`teaches/`** | User custom configuration guide overrides | Overrides compiled guides when present |
| **`thesaurus/`** | Bilingual code search thesaurus files (`*.txt`) | **Automatic hot-reload** (Reloaded on next code search) |
| **`skills/`** | Global user skills directory (subdirectories containing `SKILL.md`) | Requires manual reload trigger (`jeikcode_config(action="reload")`) |
| **`plugins/`** | Installed plugin marketplaces and extensions | Requires manual reload trigger (`jeikcode_config(action="reload")`) |
| **`data/`** | Session SQLite databases (`catalog.db`, `shards/`, `telemetry.db`, `blobs/`; tables and columns in `09`) | Core data |
| **`sessions/`** | Legacy flat session files (compatibility or archived after migration) | Historical assets |
| **`eval/`** | SHA-256 deduplicated upstream request context bundles (`bundles/`, auto-pruned) | Safe to prune |
| **`cache/`** | AST syntax tree and symbol index temporary caches | Safe to delete (automatically rebuilt) |
| **`image-cache/`** | Temporary image preprocessing cache for vision models | Safe to delete |
| **`logs/`** | Runtime daemon/CLI logs and diagnostics | Safe to delete |
| **`rewind/`** | Code and conversation rewind checkpoints | Safe to delete |

---

## 2. Root Configuration & State Files

| File Name | Purpose | Reload Semantics |
| :--- | :--- | :--- |
| **`config.toml`** | Main configuration (models, API keys, timeouts, UI, proxy) | Requires active reload (call `jeikcode_config(action="reload")` or `/reload`) |
| **`auth.toml`** | OAuth tokens and sensitive credentials | Dynamically read at runtime |
| **`mcp.json`** | Global external MCP tool configurations | Requires active reload (call `jeikcode_config(action="reload")` or `/mcp reload`) |
| **`preferences/memory.md`** | Cross-session long-term memory (auto-migrated from root `memory.md`) | Read at session startup |
| **`preferences/user-wrap.md`** | User prompt outer wrapping template (auto-migrated from root `user-wrap.md`; hidden in UI bubbles) | **Automatic hot-reload** (Takes effect on next turn) |
| **`preferences/AGENTS.md`** | Global personal preference instructions (auto-migrated from root `AGENTS.md` / `JEIKCODE.md`) | **Automatic hot-reload** (Read each turn) |
| `.codegraphignore` | Global default ignore patterns (build artifacts, dependencies; project files extend/override) | Takes effect on the next index build/search |
| `.codegraphignore.graph` | Global sensitive-credential exclusion rules (`.env`/`.env.*`, `*.pem`, `*.key`, `id_rsa*`, `.ssh/`; project files extend/override) | Takes effect on the next index build/search |
| `runtime/webui-listen.json` | Desktop and WebUI port and token registry | Updated at runtime |

---

## 3. Disk Space Cleanup

- Safely prune `cache/`, `image-cache/`, `logs/`, `rewind/`, and `eval/` at any time without losing configurations or skills; see the tables above or `00` for reload behavior.
