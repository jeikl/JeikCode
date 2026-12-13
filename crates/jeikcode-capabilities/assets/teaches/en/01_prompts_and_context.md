# 01 - System Prompts and Context Mechanism (Prompts & Context)

---

## 1. Assembly Order, Files & Hot-Reload

- `Role::System` (`10`–`27+`): Global system prompts + workspace system prompts (appended).
- `Role::User` (`30`–`80+`): Fixed runtime blocks + custom user blocks + first user query.
- Prefix blocks `10`–`70` sit inside `sacred_floor` and stay preserved across compaction.

| Order | Block / Component | Path & Scope (Merge Behavior) | Hot-Reload |
| :--- | :--- | :--- | :--- |
| `10` | Built-in `Environment` | Compiled read-only | Built into binary |
| `20` | `System Rules.md` | Global `~/.jeikcode/prompts/System Rules.md` | Dynamic Hot-Reload by mtime |
| `25` | `Command Execution.md` | Global `~/.jeikcode/prompts/Command Execution.md` | Dynamic Hot-Reload by mtime |
| `26` | `Explore Strategy.md` | Global `~/.jeikcode/prompts/Explore Strategy.md` | Dynamic Hot-Reload by mtime |
| `27+` | Custom system blocks (`role="system"`) | Global `~/.jeikcode/prompts/<Label>.md`<br>Workspace `<workspace>/.jeikcode/prompts/<Label>.md` (**appended**) | Dynamic Hot-Reload by mtime |
| `30` | `<available_skills>` (`synthetic`) | Global `~/.jeikcode/skills/`, `~/.jeikcode/skills/disabled.json`<br>Workspace `<workspace>/.skills/`, `<workspace>/.jeikcode/skills/disabled.json` (filtered) | `jeikcode_config(action="reload")` or `/reload` |
| `40` | `<mcp_server_instructions>` (`synthetic`) | Global `~/.jeikcode/mcp.json`<br>Workspace `<workspace>/.jeikcode/mcp.json` (fallback `.mcp.json`) (merged) | `jeikcode_config(action="reload")` or `/reload` |
| `50` | `<memory>` (`synthetic`) | Global `~/.jeikcode/preferences/memory.md`<br>Workspace `<workspace>/.jeikcode/preferences/memory.md` (**merged**) | Read at session start |
| `55` | `<user_preferences>` (`synthetic`) | Global `~/.jeikcode/preferences/{AGENTS.md,JEIKCODE.md}` | Read by mtime per turn |
| `60` | `<project_instructions>` (`synthetic`) | Workspace `<workspace>/AGENTS.md`, etc. & knowledge packs | Read by mtime per turn |
| `70` | `<user_prompt name="<Label>">` (`synthetic`) | Global `~/.jeikcode/prompts/<Label>.md`<br>Workspace `<workspace>/.jeikcode/prompts/<Label>.md` (**workspace overrides global**)<br>Built-in default: `Toolcall Batch.md` (pinned before the first real user turn) | Dynamic Hot-Reload by mtime |
| `80+` | User input wrapping & first-turn context | `preferences/user-wrap.md` applies on every turn; `order.json` `first_user_query` applies on the first turn of a session (both prefer workspace config and fall back to global `~/.jeikcode/`) | Dynamic Hot-Reload by mtime |

---

## 2. Configuration, Template Variables & UI Isolation

### 2.1 Custom Blocks & `prompts/order.json`

To add or reorder blocks, write the body to `prompts/<Label>.md` and register ordering and toggles in `prompts/order.json` in the same directory:

```json
{
  "version": 1,
  "blocks": [
    {
      "id": "sys-2",
      "label": "System Rules",
      "role": "system",
      "kind": "core_editable",
      "tag": "system_rules",
      "enabled": true
    },
    {
      "id": "user-custom-1",
      "label": "Project Tone",
      "role": "user",
      "kind": "custom",
      "enabled": true
    }
  ],
  "first_user_query": {
    "prefix": "",
    "suffix": ""
  }
}
```

- `label` maps to `<Label>.md` (valid path characters only, excluding `.`, `..`, `\ / : * ? " < > |`, and control chars); setting `tag` on `role="system"` wraps with `<tag>...</tag>` when absent, and `role="user"` wraps with `<user_prompt name="<Label>">` at runtime.
- The built-in user-area asset `Toolcall Batch` (`usr-1`, `kind=core_editable`) ships with the binary and `prompts/Toolcall Batch.md`; it is enabled by default and sits before the first real user turn. The settings pane can edit its body, toggle it, or reset that single block (reset restores the bundled default), while rename and delete stay disabled. Workspace custom user blocks never swallow this built-in asset; only a same-label block explicitly overrides it.
- In WebUI, drag the 6-dot handle to reorder blocks or move custom blocks between System and User areas; `Restore Defaults` resets the editor draft without applying changes until `Save` is clicked.

### 2.2 `preferences/user-wrap.md` & `First User Query`

- **`preferences/user-wrap.md` (every turn)**: Uses `{{input}}` to insert the raw user message (lines starting with `#` are skipped as comments):
  ```markdown
  {{input}}
  ```
- **`First User Query` (first turn only)**: Wraps the `user-wrap.md`-rendered input (`{{user_input_wrap}}`) using `first_user_query.prefix` and `suffix` in `order.json`, followed at runtime by read-only `<system-reminder>` (`{{current_date}}`, `{{current_session_id}}`).
- **UI Visibility vs. Model Payload (`Message.display_text`)**: Kernel stores raw user input in `Message.display_text` before wrapper hooks run. The backend sends full wrapped content and `<system-reminder>` to the model, while frontend chat bubbles, outlines, and auto-titles render `Message.display_text` only. To verify a custom prompt or wrapper works, save it and send a test message to observe the model's response.

---

## 3. Zero-Config Window-Adaptive Context Governance & Tiered Lossless Compaction

JeikCode reads the active model's `context_window` and governs context across tiers using the effective input watermark `W = window - min(20K, window / 4)` (`compact_threshold` / `compact_max_tokens` / `no_fold_tools` remain configurable; legacy `max_bytes` / `terminal_max_bytes` have been superseded by dynamic compaction and are no longer read from `config.toml`):

- **Complete Turn & Steer Merging**: Mid-turn steers (promoted steers and immediate interrupt-and-continue steers) remain part of the same complete turn and never fragment the hot protection window.
- **L0 Entry Governance**: Adapts automatically across 4 window tiers (`<=64K` / `(64K,256K]` / `(256K,500K]` / `>500K`) for general fold thresholds (`16/24/32/40 KiB`), `bash`/`grep` inline lines (`20 KiB`, `16 KiB` on `<=64K`), and per-batch concurrent soft budgets (`48/72/96/128 KiB`). Uses lazy spilling so `ArtifactStore` writes happen only when streamlining shrinks output or folding occurs.
- **Tier-1 Lossless Stubbing Outside Hot 3 Turns (Zero LLM Cost)**: Runs only at complete turn boundaries (never mid-turn), preserving the most recent 3 complete turns and the latest `read` of actively edited files. Fires when either the cache is cold (`>= 5 min` idle and savings `>= 4K` tokens) or all 4 hot-pulse AND locks hold (`used >= min(0.45*W, 250K)`, net savings `>= max(16K, 15%)`, `>= 3` newly cooled turns since the last pulse, and net context growth since the last persisted compaction baseline `>= min(0.18*W, 150K)`, automatically reset upon any drain/summary or `/compact`). Old tool outputs, cold `read`s (including `artifact://` read-backs), and old tool images are collapsed in place with lazy unpinned `artifact_id` snapshots managed by `ArtifactWatchdog` (3-day / LRU eviction).
- **Tier-1.5 Engineering Fallback & Tier-2 Anchored Summary (Default `0.88 * W`)**: On reaching the high-water mark, Tier-1.5 first narrows protection to only the active complete turn for zero-LLM stubbing; if projected usage drops below `Tier2 * 0.85`, LLM summarization is skipped. Otherwise Tier-2 runs an anchored LLM summary, archives the drained span verbatim with `.pin`, and keeps `clamp(0.25*W, 8K, 256K)` plus the active turn. Separate mid-turn latches allow smooth escalation from Tier-1.5 to Tier-2 within the same turn.
- **Tier-3 Overflow Backstop**: Pre-send estimates `>= 1.0 * W` or upstream HTTP 400 overflow errors invoke the emergency overflow ladder.
- **Transient Reminder Convergence**: Behavioral runtime nudges (such as `code_explore` wander reminders) use `LATEST_ONLY` transient injection per request instead of polluting tool results or history, while date, session ID, and per-turn background/long-bash status remain anchored at `turn_start` for prefix stability.

---

## 4. Guide Resolution Order

- When `~/.jeikcode/teaches/` exists on disk, `jeikcode_config(action="guide")` reads from disk first; otherwise it serves the compiled built-in guide.
