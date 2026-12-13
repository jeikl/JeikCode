# 06 - Directories and System Files Configuration Guide (Directories & System)

Global root directory path: `~/.jeikcode/` (or `$JEIKCODE_HOME`).

---

## 1. Core Directory Layout

| Directory | Content Description | Reload Semantics |
| :--- | :--- | :--- |
| **`prompts/`** | Pure Markdown prompt blocks (`System Rules.md`, `Command Execution.md`, `Explore Strategy.md`, user-area `Toolcall Batch.md`, custom `<Label>.md`, and `order.json`) | **Automatic hot-reload** (Reloaded based on file mtime with WebUI active-tab sync) |
| **`teaches/`** | System configuration guides and knowledge base documents | System built-in / host override |
| **`thesaurus/`** | Bilingual code search thesaurus files (`*.txt`) | **Automatic hot-reload** (Reloaded on next code search) |
| **`skills/`** | Global user skills directory (subdirectories containing `SKILL.md`) | Requires manual reload trigger (`jeikcode_config(action="reload")`) |
| **`plugins/`** | Installed plugin marketplaces and extensions | Requires manual reload trigger (`jeikcode_config(action="reload")`) |
| **`sessions/`** | Persisted session state, checkpoints, and incremental traces (`*.trace.jsonl` / `*.toolmetrics.jsonl`) | Historical session transcripts |
| **`eval/`** | SHA-256 deduplicated upstream request context bundles (`bundles/`, auto-pruned) | Safe to prune |
| **`datalog/`** | Structured audit logs | Can be pruned periodically |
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
| `.codegraphignore` | Symbol index and graph ignore patterns (Noise: build artifacts, dependencies; **also the default** glob/grep filter, opened by `include_ignored=true`) | Takes effect on the next index build/search |
| `.codegraphignore.graph` | Sensitive-credential rules (`.env`/`.env.*`, `*.pem`, `*.key`, `id_rsa*`, `.ssh/`): **unconditionally excluded** from graph indexing and glob/grep; use `read` with an explicit path for approval-gated access (Build prompts, Auto continues) | Takes effect on the next index build/search |
| `webui-listen.json` | Desktop and WebUI port and token registry | Updated at runtime |
| `builtin-tools.txt` | Read-only summary catalog of all built-in tools | Read-only reference |

---

## 3. Reload & Maintenance Operations

1. **Automatic Hot-Reload Files**:
   - `prompts/*.md`, `prompts/order.json`, `preferences/user-wrap.md`, `preferences/AGENTS.md`, `thesaurus/*.txt`: Saving edits requires zero user action; the system detects changes and applies them on the next turn.
2. **Non-Automatic Hot-Reload Files**:
   - `config.toml`, `mcp.json`, `skills/`, `skills/disabled.json`: Editing requires triggering a reload (WebUI Settings save/import automatically triggers live reload & SSE broadcast):
     - Agent side: Invoke tool `jeikcode_config(action="reload")`;
     - UI side: Enter command `/reload` (or `/mcp reload`);
     - WebUI side: Click the "Refresh button" in sidebar MCP menu.
3. **Disk Space Cleanup**:
   - Safely prune `cache/`, `image-cache/`, `logs/`, `rewind/`, and `eval/` at any time without losing configurations or skills.
