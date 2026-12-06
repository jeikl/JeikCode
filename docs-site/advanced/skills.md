# Agent Skills Ecosystem

JeikCode supports modular Agent Skills. A skill packages domain rules, workflows, API conventions, and prompt templates into a reusable unit that the model can load on demand or the user can insert explicitly.

## 1. What Is an Agent Skill?

A Skill is an independent directory containing **trigger specifications, usage guidance, and workflow templates**. The model matches skills to the task, while users can invoke them from the composer or slash-command menu.

## 2. Skill Directories & Priority

JeikCode scans these directories from low to high priority:

### Global

1. `~/.claude/skills`
2. `~/.agents/skills`
3. `~/.skills`
4. `~/.jeikcode/skills` (or the directory configured by `JEIKCODE_HOME`)

### Workspace

1. `<workspace>/.claude/skills`
2. `<workspace>/.agents/skills`
3. `<workspace>/.skills`
4. `<workspace>/skills`
5. `<workspace>/.jeikcode/skills`

Later same-name skills override earlier ones, so workspace `.jeikcode/skills` has the highest priority. The entry file may be `SKILL.md` or `skill.md`, case-insensitively.

Custom slash commands are not Skills. Files under `~/.jeikcode/commands/`, `<workspace>/.jeikcode/commands/`, `.claude/commands/`, and `.agents/commands/` are user-invoked templates only.

## 3. Visual Management in WebUI

Open **System Settings → MCP & Skills → Skills** to:

- Switch between Global and Workspace scope;
- Create, edit, import, and delete local skills;
- Inspect skill source and description;
- Enable or disable skills;
- Hot-reload changes immediately after saving.

The sidebar **Skills** panel provides quick browsing and toggles. The composer `+` menu inserts `/<skill-name>`. In the terminal, use `/skills` to list active skills or `/reload` to reload them.

## 4. Disabled State

Skill disablement is stored in:

- **Global**: `$JEIKCODE_HOME/skills/disabled.json`
- **Project**: `<workspace>/.jeikcode/skills/disabled.json`

A same-name skill is unavailable when either scope disables it. Remove the entry to re-enable it.

## 5. `SKILL.md` Format

Each skill is a self-contained directory with YAML Frontmatter at the top of its entry file:

```markdown
---
name: code-review-expert
description: Deep security and performance audit for null pointers, concurrency races, and resource leaks.
---

# Code Review Expert Guide

Act as a principal engineer and review the provided code:

1. Concurrency: lock granularity, deadlocks, and shared state;
2. Resource lifecycle: files, connections, and streams;
3. Security: SQL injection, deserialization, and plaintext credentials;
4. Performance: repeated cloning and accidental O(N²) loops.

## Output Requirements
- Lead with the highest-severity findings;
- Include line numbers, fixes, and before/after diffs.
```

## 6. Progressive Structure & Instant Reload

Complex skills should split references and scripts into subdirectories to avoid loading excessive context at cold start:

```text
.skills/my-feature-expert/
├── SKILL.md
├── references/
│   └── api-spec.md
└── scripts/
    └── verify.sh
```

Skill bodies load verbatim through `use_skill`; `$ARGUMENTS`, `$N`, `${SKILL_DIR}`, and `` !`cmd` `` are not expanded at the skill layer. Custom command templates expand these placeholders before sending.

Saving a skill reloads it immediately through the WebUI settings page or `/reload`. The skill becomes available in the next turn without restarting the process.
