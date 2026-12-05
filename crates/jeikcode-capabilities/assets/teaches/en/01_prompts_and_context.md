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
| `70` | `<user_prompt name="<Label>">` (`synthetic`) | Global `~/.jeikcode/prompts/<Label>.md`<br>Workspace `<workspace>/.jeikcode/prompts/<Label>.md` (**workspace overrides global**) | Dynamic Hot-Reload by mtime |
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
- In WebUI, drag the 6-dot handle to reorder blocks or move custom blocks between System and User areas; `Restore Defaults` resets the editor draft without applying changes until `Save` is clicked.

### 2.2 `preferences/user-wrap.md` & `First User Query`

- **`preferences/user-wrap.md` (every turn)**: Uses `{{input}}` to insert the raw user message (lines starting with `#` are skipped as comments):
  ```markdown
  {{input}}
  ```
- **`First User Query` (first turn only)**: Wraps the `user-wrap.md`-rendered input (`{{user_input_wrap}}`) using `first_user_query.prefix` and `suffix` in `order.json`, followed at runtime by read-only `<system-reminder>` (`{{current_date}}`, `{{current_session_id}}`).
- **UI Visibility vs. Model Payload (`Message.display_text`)**: Kernel stores raw user input in `Message.display_text` before wrapper hooks run. The backend sends full wrapped content and `<system-reminder>` to the model, while frontend chat bubbles, outlines, and auto-titles render `Message.display_text` only. To verify a custom prompt or wrapper works, save it and send a test message to observe the model's response.

---

## 3. Guide Resolution Order

- When `~/.jeikcode/teaches/` exists on disk, `jeikcode_config(action="guide")` reads from disk first; otherwise it serves the compiled built-in guide.
