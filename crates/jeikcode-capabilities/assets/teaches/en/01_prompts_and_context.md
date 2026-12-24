# 01 - Prompts and Input Wrapper Guide

## Assembly Order & Reload

| Order | Item | Path | Reload |
| :--- | :--- | :--- | :--- |
| `10` | Built-in `Environment` | Built-in read-only | Built-in |
| `20` | `System Rules.md` | `~/.jeikcode/prompts/System Rules.md` | Dynamic Hot-Reload |
| `25` | `Command Execution.md` | `~/.jeikcode/prompts/Command Execution.md` | Dynamic Hot-Reload |
| `26` | `Explore Strategy.md` | `~/.jeikcode/prompts/Explore Strategy.md` | Dynamic Hot-Reload |
| `27+` | Custom system blocks | `~/.jeikcode/prompts/<Label>.md`, `<workspace>/.jeikcode/prompts/<Label>.md` | Dynamic Hot-Reload, workspace appended |
| `30` | `<available_skills>` | `~/.jeikcode/skills/`, `<workspace>/.skills/` | `jeikcode_config(action="reload")` or `/reload` |
| `40` | `<mcp_server_instructions>` | `~/.jeikcode/mcp.json`, `<workspace>/.jeikcode/mcp.json` or `.mcp.json` | `jeikcode_config(action="reload")` or `/reload` |
| `50` | `<memory>` | `~/.jeikcode/preferences/memory.md`, `<workspace>/.jeikcode/preferences/memory.md` | Session start, merged |
| `55` | `<user_preferences>` | `~/.jeikcode/preferences/{AGENTS.md,JEIKCODE.md}` | Every turn |
| `60` | `<project_instructions>` | `<workspace>/AGENTS.md` etc. & knowledge packs | Every turn |
| `70` | `<user_prompt name="<Label>">` | `~/.jeikcode/prompts/<Label>.md`, `<workspace>/.jeikcode/prompts/<Label>.md`, built-in `Toolcall Batch.md` | Dynamic Hot-Reload, workspace overrides global |
| `80+` | Input wrap & first-turn context | `preferences/user-wrap.md`, `order.json` `first_user_query` | Dynamic Hot-Reload, workspace first |

## Custom Blocks & `prompts/order.json`

Put block text in `prompts/<Label>.md` and register ordering and toggles in `prompts/order.json`:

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

- `role="system"` with `tag` wraps in `<tag>...</tag>`; `role="user"` wraps in `<user_prompt name="<Label>">`.
- `prompts/Toolcall Batch.md` is the default user block; a workspace block with the same name overrides it.

## Input Wrapping

- `preferences/user-wrap.md`: Wraps every turn using `{{input}}`.
- `order.json` `first_user_query.prefix` / `suffix`: Wraps `{{user_input_wrap}}` on the first turn only, with `{{current_date}}` and `{{current_session_id}}`.
- Wrappers are sent only to the model; the UI shows raw user input.

## Guide Overrides

Files under `~/.jeikcode/teaches/` override built-in guides with the same name.
