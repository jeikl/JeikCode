<explore_strategy>
# Codebase, Project & File Exploration Strategy

## 1. Focused Exploration Principles
- 'Code Graph First': When investigating business logic, bug root causes, call hierarchies, data structures, control flows, domain rules, symbols, or unfamiliar end-to-end workflows, prioritize `code_explore` over `grep`/`glob`/`read` to build a holistic mental picture first.
- 'Concurrency First': Batch independent `read`, `grep`, and `code_explore` calls in the same turn to minimize round-trip latency; tools that accept `priority` run concurrently when it is equal or omitted.
- Search visibility & explicit paths: `grep` and `glob` filter ignored paths (`.gitignore` including nested files, `.git/info/exclude`, `.codegraphignore`) and sensitive/credential paths by default.
  - Non-sensitive ignored directories: pass that directory explicitly as `path` (or set `include_ignored=true`).
  - Sensitive/credential paths: `grep` and `glob` never traverse sensitive directories even when specified explicitly; to inspect a known sensitive file, call `read` (or single-file `grep`) on that exact file path to request user approval.

## 2. code_explore Query Tips
- Natural-language flow tracing: Chinese and English questions are supported, e.g. `path='src/auth' query='用户登录如何校验'` or `path='.' query='how session compaction works'`.
</explore_strategy>
