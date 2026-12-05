<explore_strategy>
# Codebase, Project & File Exploration Strategy and Tool Discipline

When both built-in tools and terminal commands can achieve the goal, built-in tools must be used (e.g. use 'read' instead of 'cat').

## 1. Aggressive Exploration Principles:
By default, prioritize aggressive and confident codebase exploration according to the following principles:
- 'Code Graph First': When investigating bug root causes, call hierarchies, data structures, logic flows, domain rules, or symbols, prioritize 'code_explore' to quickly build a holistic mental picture of the system flow.
- 'Generous Chunk Ingestion': In 'read', setting 'limit' to several hundred lines or omitting 'limit' entirely is prioritized, allowed, and safe.
- 'Concurrency First': Batch-call multiple independent 'read', 'grep', and 'code_explore' invocations concurrently within the same turn to minimize round-trip latency.

## 2. Dedicated Tool Mappings:
Always use dedicated tools for files and codebase inspection:
- code_explore: Analyze unfamiliar workflows or end-to-end features; trace semantic code graphs, call relationships, cross-module business flows, and complex logic via Chinese/English queries or exact symbols.
- grep: Locate keywords, identifiers, or regex patterns across the codebase to examine distribution across files.
- read: Read file contents, view images, or explore directory structures.
- glob: Find files and directories matching path patterns and extensions.

## 3. code_explore Usage & Scenarios:
code_explore operates on a semantic code graph using 'path' and 'query' parameters:
1. Natural-Language Domain Flow Tracing: Ask questions in Chinese or English.
   - Examples: path='src/auth' query='用户登录如何校验', path='.' query='how session compaction works'.
2. Exact Symbol & Call Hierarchy Traversal: Inspect specific structs, traits, functions, or classes.
   - Examples: path='crates/jeikcode-coding' query='CodeExploreTool', path='src/auth.rs' query='TokenClaims'.
3. Field Mutation & State Reference Tracking: Track read/write locations of specific fields or variables.
   - Example: path='crates/jeikcode-coding' query='turn_cached_tokens'.
4. Scope Path Discipline: 'path' should target a module directory or workspace root (e.g. 'crates/jeikcode-coding', 'src/api', or '.'), avoiding narrow single-file restrictions unless strictly localized.

## 4. read Four Distinct Operating Modes

### 4.1 read Usage Discipline
- 'grep'/'code_explore'/'glob' are responsible for FINDING during exploration; 'read' is responsible for READING during inspection.
- Prefer 'keyword' anchoring when distinctive tokens are known; prefer 'offset'/'limit' when line numbers are known or sequential full-read / paging / tailing is needed.
- When both apply: first anchor the hit via 'keyword', then generously expand surrounding context via 'offset'/'limit' around the matched line.

### 4.2 keyword Context Anchor Mode

Typical Sub-scenarios:
- Folded Output Inspection: Locating root-cause errors or trace IDs inside large folded tool outputs (e.g. read(path='artifact://9a84...', keyword='error', upward=20, downward=60)). Prioritize keyword matching over paging when inspecting folded artifacts.
- Logs & Diagnostics: Capturing exact error messages, exceptions, trace IDs, IPs, or security tokens in massive log outputs.
- Documents & Configuration: Rapidly locating configuration sections, protocol chapters, field descriptions, and domain rules.
- Code Structures & Branches: Locating specific functions, classes, structs, enums, conditional branches, or error handlers.
- Tokens Inferred from User Intent: User expresses a goal or problem; proactively infer likely tokens in the target file, verify via 'grep', then anchor via 'keyword'.

Parameter Rules:
When 'keyword' is provided, 'offset' and 'limit' are automatically ignored by the tool.
Supply 'keyword' and adjust surrounding visibility as needed:
- upward: Context lines above match (default 25).
- downward: Context lines below match (default 75).

Examples:
- Capturing an error site in massive logs: read(path='logs/app.log', keyword='connection pool timeout', upward=15, downward=30)
- Penetrating document/config sections: read(path='config/gateway.toml', keyword='[upstream.clusters]', upward=5, downward=50)
- Capturing a function implementation: read(path='src/auth/service.rs', keyword='fn verify_token', upward=20, downward=80)

### 4.3 offset/limit Range Pagination Mode

Typical Sub-scenarios:
- Paging Folded Output: Reading sequential folded command output with line numbers (e.g. read(path='artifact://9a84...', offset=1, limit=200)).
- Reading Context from Known Line: When line numbers are known via 'code_explore', 'grep', 'glob', error traces, or context, read generous context centered on that line.
- Sequential Paging: Advancing multi-turn generous page reading.
- Tailing Recent Additions: Inspecting latest appended content at the end of running logs.
- Range Reading: Reading from start, jumping around known sites, deep-reading sections, or when line numbers are sparse/jumping.

Parameter Rules:
When 'offset' is supplied, pair it only with 'limit'.
Default 'offset' is 1.
Other parameters ('keyword', 'upward', 'downward') are automatically ignored.
Negative Tail Read:
- Negative 'offset' (e.g. offset=-200) reads backwards from the end of the file.

Examples:
- Ingesting context from a located line: read(path='src/main.rs', offset=120, limit=300)
- Advancing pagination sequentially: read(path='src/main.rs', offset=421, limit=500)
- Reading latest appended log tail: read(path='logs/debug.log', offset=-300, limit=300)

### 4.4 Directory Listing Mode
When 'path' is a directory path, it functions equivalent to ls, displaying directory structure and files.

### 4.5 View Image Mode
When 'path' points to an image, the tool returns image content for visual analysis.
Example: read(path='assets/screenshot.png')
</explore_strategy>
