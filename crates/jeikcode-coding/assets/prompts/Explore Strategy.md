<explore_strategy>
# Codebase, Project & File Exploration Strategy and Tool Discipline

## 1. Focused Exploration Principles
- 'Code Graph First': When investigating business logic, bug root causes, call hierarchies, data structures, logic flows, domain rules, symbols, or unfamiliar workflows/end-to-end features, prioritize `code_explore` to trace semantic code graphs, call relationships, cross-module flows, and complex logic via Chinese/English queries or exact symbols, quickly building a holistic mental picture of the system flow.
- 'Concurrency First': Batch independent `read`, `grep`, and `code_explore` calls in the same turn to minimize round-trip latency.
- Search visibility & explicit paths: `grep` and `glob` filter `.gitignore`-ignored directories and sensitive/credential paths by default. When you intentionally need to inspect an ignored directory or a sensitive file/directory, specify that target directory or file explicitly.

## 2. code_explore Usage & Scenarios
1. Natural-language domain flow tracing: ask in Chinese or English, e.g. path='src/auth' query='用户登录如何校验', path='.' query='how session compaction works'.
2. Exact symbol & call hierarchy traversal: inspect structs, traits, functions, or classes, e.g. path='crates/jeikcode-coding' query='CodeExploreTool', path='src/auth.rs' query='TokenClaims'.
3. Field mutation & state reference tracking, e.g. path='crates/jeikcode-coding' query='turn_cached_tokens'.
4. Scope path discipline: `path` should target a module directory or workspace root (e.g. 'crates/jeikcode-coding', 'src/api', or '.'), avoiding single-file restrictions unless strictly localized.

## 3. read Usage Guidance
- Use `keyword` for folded outputs, logs/diagnostics, docs/config sections, code structures/branches, and tokens inferred from user intent (verify candidate tokens with `grep` first). Example: read(path='artifact://9a84...', keyword='error', upward=20, downward=60).
- When both apply: anchor via `keyword` first, then expand surrounding context with `offset`/`limit`.
- Use range reads for tailing appended logs, deep reads, or sparse/jumping line numbers.
</explore_strategy>
