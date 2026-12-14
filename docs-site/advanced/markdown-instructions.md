# Project Instructions & Prompt Templates

JeikCode manages system prompts, project rules, user preferences, and persistent memory in separate layers. Global configuration lives under `~/.jeikcode/`; project configuration lives in the workspace root or `.jeikcode/`. Changes hot-reload automatically.

## 1. Prompt Blocks & Scope

System prompts are pure Markdown modules loaded from two scopes:

- **Global**: `~/.jeikcode/prompts/*.md`
- **Workspace**: `<workspace>/.jeikcode/prompts/*.md`
- **Order and toggles**: `order.json` in each directory records module order, enabled state, role, and first-user-query behavior.

Default modules include `System Rules.md`, `Command Execution.md`, and `Explore Strategy.md`, plus the built-in user-area asset `Toolcall Batch.md` injected before the first real user message. `Environment` is built-in read-only runtime information and has no file on disk.

In **System Settings → Prompts**, you can switch between Global and Workspace, edit modules, drag to reorder, enable or disable blocks, and preview `user-wrap` and the first user input.

## 2. Project Instructions & Global Preferences

### Project Instructions

JeikCode selects the first non-empty file from the workspace root in this order, matching case-insensitively:

1. `AGENTS.md`
2. `.jeikcode.md`
3. `JEIKCODE.md`
4. `CLAUDE.md`

Project instructions are injected as `<project_instructions>` and define coding style, branch rules, architecture constraints, and testing requirements. Project rules take precedence over global personal preferences and default system rules.

### Global Personal Preferences

Cross-project personal preferences live in:

- `~/.jeikcode/preferences/AGENTS.md`
- `~/.jeikcode/preferences/JEIKCODE.md`

Legacy root-level files migrate automatically into `preferences/`. Global preferences are injected as `<user_preferences>` and apply only when they do not conflict with project rules.

### Cache Stability

Project instructions, global preferences, and knowledge packs remain stable across a session. Compaction does not discard them, preserving Prompt Caching prefixes.

## 3. User Prompt Wrapper (`user-wrap.md`)

`user-wrap.md` automatically wraps every submitted user input. Resolution order is:

1. `<workspace>/.jeikcode/preferences/user-wrap.md`
2. `<workspace>/user-wrap.md`
3. `~/.jeikcode/preferences/user-wrap.md`

The template must include the <span v-pre><code>{{input}}</code></span> placeholder:

::: v-pre
```markdown
Propose an implementation for the following request:

{{input}}

Requirements:
1. Preserve backward compatibility;
2. Run relevant tests after changes;
3. Explain the result in English.
```
:::

Saved changes apply to the next user input without restarting.

## 4. Persistent Memory (`memory.md`)

Memory stores technical facts, private registries, and personal preferences across sessions:

- **Global**: `~/.jeikcode/preferences/memory.md`
- **Project**: `<workspace>/.jeikcode/preferences/memory.md`

Quick recording from the terminal:

```text
/remember All API responses in this service must wrap in ApiResponse<T>
/remember -g Use Conventional Commits for every commit
```

Memory is injected as a `synthetic User` message under `sacred_floor` protection and remains available after multiple turns and `/compact`.

## 5. Visual Management in WebUI

**System Settings → Prompts** provides:

- Global / Workspace scope switching;
- Markdown module editing, ordering, and toggles;
- `user-wrap` and first-user-input previews;
- Unsaved-change warnings and `Ctrl+S` / `Cmd+S` saving;
- A GitHub co-authorship specification toggle.

You can still use `/init` in the terminal to generate a project `AGENTS.md`, or edit the Markdown files directly.
