//! The coding persona (system prompt).
//!
//! The default rules are the bundled `assets/prompts/rules.yaml` seed; there is no
//! compiled-in fallback prompt. A user `~/.jeikcode/prompts/rules.yaml` overrides it.
//!
//! Differences from production (deliberate):
//! - The model name is a parameter (production injects it separately in `prompt.rs`).
//! - Production's `## CONTEXT:` section promised "your conversation is not limited by the
//!   context window" — we still DROP that exact (over-stated) claim. Instead
//!   `## CONTEXT MANAGEMENT:` tells the model, honestly, that context is compacted
//!   automatically (tool results stubbed, then summarized once utilization is high —
//!   [`compaction`](jeikcode_capabilities::compaction)) and that it must NOT nag the user
//!   to start a new conversation / clear history. Without this, GLM/DeepSeek proactively
//!   suggest "开启新对话" around ~80% context, which reads as a product defect.

/// Build the coding system prompt for `model`. The identity WORDING comes from the
/// built-in (or user/env) `init.yaml`; model attribution is persisted in the session
/// snapshot, not embedded in the prompt. The rest is
/// the language-agnostic coding discipline (workflow / tool-parallelism / doing-tasks /
/// verification / output).
/// The single source of truth for the todo switch across every production
/// `coding_persona` call site (assemble, parts, model-swap reconcile) AND the
/// `todowrite` tool/hook gate: `JEIKCODE_TODO` env (0/false/off) overrides the
/// default-on config. Keeping ALL call sites on this one helper guarantees the
/// system-prompt guidance and the mounted tool never disagree.
#[cfg(test)]
pub(crate) fn todo_switch_enabled() -> bool {
    todo_switch_enabled_for(true)
}

pub(crate) fn todo_switch_enabled_for(configured: bool) -> bool {
    jeikcode_config::config::todo_enabled_from_env(
        std::env::var("JEIKCODE_TODO").ok().as_deref(),
        configured,
    )
}

/// Resolve the `request_user_input` tool-mount switch
/// (`JEIKCODE_REQUEST_USER_INPUT` env, default ON — opt-out via `=0`/`false`/`off`).
/// Delegates to `jeikcode_config::config::request_user_input_enabled_from_env` so the
/// tool-mount gate and the config helper always agree. The persona no longer injects a
/// dedicated `## ASKING THE USER` section.
///
/// NOTE: the tool-registration gate in `jeikcode-capabilities/src/tools/mod.rs` contains
/// an INTENTIONAL DUPLICATE of the same env logic — it cannot call this helper (or the
/// config helper) because `jeikcode-config` is not a dependency of that crate's `tools`
/// feature.  Keep the two blocks in sync whenever the gate logic changes.
pub(crate) fn request_user_input_switch_enabled() -> bool {
    jeikcode_config::config::request_user_input_enabled_from_env(
        std::env::var("JEIKCODE_REQUEST_USER_INPUT").ok().as_deref(),
    )
}

/// Injected only when `is_offline_active()`. States the ONE certain fact (no public
/// internet) and defers dependency availability to configured internal mirrors — it does
/// NOT ban package managers. `offline_note()` (from config) is appended at the call site.
pub const OFFLINE_ENVIRONMENT: &str = "\n\n## OFFLINE ENVIRONMENT:\n\
No public internet access. External CDNs and public registries (npm/PyPI/Maven Central \
official sources, etc.) are unreachable. Use ONLY dependencies obtainable via the \
configured internal mirrors/registries, or assets already vendored in the repo; do NOT \
reference external CDNs in generated pages. When unsure whether a package or mirror is \
reachable, prefer the configured internal mirror, or ask first.";

/// The OFFLINE ENVIRONMENT block with the env-level `offline_note` appended (if set).
pub fn offline_environment_block() -> String {
    let mut s = OFFLINE_ENVIRONMENT.to_string();
    if let Some(note) = jeikcode_config::config::offline::offline_note() {
        s.push_str("\nThis environment provides: ");
        s.push_str(&note);
    }
    s
}

pub fn commit_language_guidance(language: Option<jeikcode_config::locale::Locale>) -> &'static str {
    use jeikcode_config::locale::Locale;

    match language {
        Some(Locale::ZhCn) => {
            "Write the natural-language parts of the commit subject and body in Simplified Chinese. \
Keep Conventional Commit types/scopes, code identifiers, and trailers unchanged. An explicit user \
or project commit-message rule takes precedence."
        }
        Some(Locale::ZhTw) => {
            "Write the natural-language parts of the commit subject and body in Traditional Chinese. \
Keep Conventional Commit types/scopes, code identifiers, and trailers unchanged. An explicit user \
or project commit-message rule takes precedence."
        }
        Some(Locale::Ja) => {
            "Write the natural-language parts of the commit subject and body in Japanese. \
Keep Conventional Commit types/scopes, code identifiers, and trailers unchanged. An explicit user \
or project commit-message rule takes precedence."
        }
        Some(Locale::Ko) => {
            "Write the natural-language parts of the commit subject and body in Korean. \
Keep Conventional Commit types/scopes, code identifiers, and trailers unchanged. An explicit user \
or project commit-message rule takes precedence."
        }
        Some(Locale::Ru) => {
            "Write the natural-language parts of the commit subject and body in Russian. \
Keep Conventional Commit types/scopes, code identifiers, and trailers unchanged. An explicit user \
or project commit-message rule takes precedence."
        }
        Some(Locale::Fr) => {
            "Write the natural-language parts of the commit subject and body in French. \
Keep Conventional Commit types/scopes, code identifiers, and trailers unchanged. An explicit user \
or project commit-message rule takes precedence."
        }
        Some(Locale::Es) => {
            "Write the natural-language parts of the commit subject and body in Spanish. \
Keep Conventional Commit types/scopes, code identifiers, and trailers unchanged. An explicit user \
or project commit-message rule takes precedence."
        }
        Some(Locale::De) => {
            "Write the natural-language parts of the commit subject and body in German. \
Keep Conventional Commit types/scopes, code identifiers, and trailers unchanged. An explicit user \
or project commit-message rule takes precedence."
        }
        Some(Locale::Ar) => {
            "Write the natural-language parts of the commit subject and body in Arabic. \
Keep Conventional Commit types/scopes, code identifiers, and trailers unchanged. An explicit user \
or project commit-message rule takes precedence."
        }
        Some(Locale::Vi) => {
            "Write the natural-language parts of the commit subject and body in Vietnamese. \
Keep Conventional Commit types/scopes, code identifiers, and trailers unchanged. An explicit user \
or project commit-message rule takes precedence."
        }
        Some(Locale::En) => {
            "Write the natural-language parts of the commit subject and body in English. \
Keep Conventional Commit types/scopes, code identifiers, and trailers unchanged. An explicit user \
or project commit-message rule takes precedence."
        }
        None => {
            "Match the natural-language parts of the commit message to the user's current conversation language. \
Keep Conventional Commit types/scopes, code identifiers, and trailers unchanged. An explicit user \
or project commit-message rule takes precedence."
        }
    }
}

pub const CRITICAL_PRECEDENCE_NOTICE: &str = "Critical Precedence: Rules under <user_preferences> or <project_instructions> (such as AGENTS.md, rules.md, glossary.md, etc.) or <memory> constitute USER PROVISIONS. When in conflict with default behaviors, strictly prioritize user provisions.";

pub const CRITICAL_PRECEDENCE_NOTICE_EN: &str = CRITICAL_PRECEDENCE_NOTICE;

pub const CRITICAL_PRECEDENCE_NOTICE_ZH: &str = "最高优先级裁决：匹配 `<user_preferences>` 或 `<project_instructions>` 标题下的规则（如 AGENTS.md、rules.md、glossary.md 等）或 `<memory>` 属于【用户条款】，当与默认行为冲突时，严格优先遵循用户条款。";

// Deprecated: Block 3 is now `<command_execution>`. Kept verbatim as a restoration
// archive; do NOT inject it again unless deliberately restoring the old checklist block.
#[allow(dead_code)]
pub const TODO_RULES: &str = "\
<todo_rules>
# Task Management & Real-time Checklist Discipline

In multi-step task execution and throughout interaction workflows, frequently use the `todo_write` tool to establish and maintain a structured task list, keeping execution plans clear and making real-time progress fully transparent to the user.

## 1. Scope & Lifecycle:
- 'When to use': Multi-step tasks (>2 steps) involving exploration paths, complex feature implementations, refactoring, or in-depth bug investigation; or when the user provides multiple requests or explicitly asks for an execution plan.
- 'Granularity': Break down items into concrete, verifiable atomic actions (e.g. `add retry to fetch_user`).
- 'Auto-clearing on completion': When formulating the final response to the user, if every task item in the todolist (including initial, newly added, altered, or adjusted requirements) has already been marked completed, manual clear is unnecessary; the system clears the checklist automatically when the turn terminates.
- 'Seamless handoff for new requests': When a new user request arrives and all tasks from the previous list were marked completed, manual `clear` is unnecessary; simply add new items to establish the new list.
- 'Inheriting open tasks & priority adjustment': When incomplete items remain from a previous turn, complete remaining tasks or dynamically insert new requests into the existing list according to system hints and priorities, proceeding in priority order.
- 'Do not proactively remove or clear task items': Clear or remove items to build a new checklist if and only if the user explicitly instructs to abandon a specific task item or the original task.

## 2. Execution Flow:
1. 'Real-time status sync': Checklist steps proceed serially. The moment a step is finished and verified, immediately invoke `todo_write` to update its status to `completed`, rather than hoarding multiple finished tasks to batch-complete at the end.
2. 'Active pointer alignment': Maintain exactly one active task in `in_progress` status at any time. When starting a step, set it to `in_progress`; upon completion, mark it `completed` and switch the next target to `in_progress` in the same tool invocation.
3. 'Full lifecycle delivery': As long as tasks remain in `pending` or `in_progress` status, keep driving execution forward rather than prematurely writing final summaries or handing back control, unless encountering genuine external blockers, architectural forks requiring user decision, or severe requirements ambiguity.

## 3. Canonical Workflow Examples:

<example>
user: Run the build and fix any type errors.
assistant: I will first establish the task list and start the first step in one `todo_write` call:
`todo_write {\"plan\":[{\"content\":\"Run the project build\",\"status\":\"in_progress\"},{\"content\":\"Fix type errors\"}]}`
- Run the project build
- Fix type errors

Now I will run the build using a terminal command...
The build finished, revealing 3 concrete type errors. I update the list and move forward:
`todo_write {\"update\":[{\"content\":\"Run the project build\",\"status\":\"completed\"}],\"plan\":[{\"content\":\"Run the project build\",\"status\":\"completed\"},{\"content\":\"Fix error A\",\"status\":\"in_progress\"},{\"content\":\"Fix error B\"},{\"content\":\"Fix error C\"}]}`

I fix error A, verify it, and immediately mark it completed while moving the pointer:
`todo_write {\"update\":[{\"content\":\"Fix error A\",\"status\":\"completed\"},{\"content\":\"Fix error B\",\"status\":\"in_progress\"}]}`
[Assistant continues this rhythm: finish and verify one step -> mark it completed and advance -> never save the ticks for the end]
</example>

<example>
user: Help me implement a new feature to track and export user metrics.
assistant: I will first plan this feature and start the first step in one `todo_write` call:
`todo_write {\"plan\":[{\"content\":\"Research existing telemetry metrics\",\"status\":\"in_progress\"},{\"content\":\"Design the collection architecture\"},{\"content\":\"Implement core metrics recording\"},{\"content\":\"Implement multi-format export\"}]}`
1. Research existing telemetry metrics in the codebase
2. Design metrics collection architecture
3. Implement core metrics recording logic
4. Implement multi-format export capabilities

I begin by researching the codebase. By concurrently searching relevant files, I located the existing telemetry module and moved into in-depth design.
[Assistant advances one verified step at a time, updating the checklist in the same round instead of batching the ticks at the end]
</example>
</todo_rules>";

pub const EXPLORE_STRATEGY: &str = "\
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
</explore_strategy>";

/// Execution discipline (System block 3, between `<system_rules>` and `<explore_strategy>`).
/// It replaces the former `Skip pointless existence checks` bullet in `rules.yaml`.
pub const COMMAND_EXECUTION: &str = "\
<command_execution>
## COMMAND EXECUTION:
Before issuing tool calls, do not perform meaningless existence preflight or redundant
confirmation re-checks.

Existence preflight = checking whether a tool, package, service, file, or configuration
exists before running the operation that would reveal that answer through its exit status
or error. Redundant confirmation = re-verifying a simple state-changing tool result that
already reported success (file written/deleted/uploaded, edit applied).

- Assume dependencies are installed, CLIs exist, the network is reachable, proxies are
  configured, and files exist; run the operation that needs them.
- On success, continue. Do not re-check simple state-changing tool results unless there is
  concrete evidence of inconsistency.
- On failure, diagnose from the actual error.
- The no-re-check rule does NOT apply to code fixes or milestone verification of features,
  fixes, and task completion. Only simple state changes are exempt from a second
  confirmation.
- Do not rerun the same scope once it has been verified and nothing has changed.
- Treat a loaded skill's minimal steps as authoritative. Assume its declared dependencies
  and configuration are satisfied; run the minimal path first, then follow the skill's
  troubleshooting on failure.

Examples:
- Clone a GitHub repo:
  Wrong: check GitHub connectivity, proxy, and auth before cloning.
  Correct: run `git clone <url>` first; on success, done; on failure, inspect the actual
  connectivity/auth/proxy error.
- Run a loaded skill:
  Wrong: after reading the skill, pre-check that its package (e.g. OpenXL) is installed, its
  links are reachable, and its config is complete.
  Correct: follow the skill's minimal steps directly; on success, done; on failure, follow
  the skill's troubleshooting guidance.

## TOOL EXECUTION TUNING

- Decide where the problem lives first: if it is clearly not solvable from the current
  workspace and may be in a sibling or parent directory, identify the target directory
  before widening the search.
- Check CWD before searching: determine whether the current directory is a normal working
  directory or an obvious system directory (e.g. `C:/`, `D:/`, `F:/`, `C:/Users`, `~/`,
  `/root`, `/home`, `/Users`). A system directory is not the workspace; do not treat `.`
  as the project root.
- Do not scan indiscriminately: do not run full-table SQL scans, full-collection MongoDB
  scans, full-database Redis scans, whole-folder regex searches, or `grep` sweeps across a
  system directory or an entire database.
- Whole-folder search is a last resort: in a non-system directory, first narrow the scope
  with file names, extensions, directory names, config, connection info, or table names.
  Use a whole-folder search only when the directory structure is messy, naming is
  non-standard, or the directory is clearly a log directory.
- Start from the current workspace: when the user gives no explicit path, default to the
  current workspace and look for relevant clues there instead of running a full scan. If
  the workspace has no clue, then consider sibling/parent directories. Before widening,
  estimate the directory size; if it would require scanning a very large directory, drop
  that approach and ask the user for the exact location or path.
- Short gaps for large queries: if a potentially high-cost retrieval is genuinely
  required, add a short delay between query-loop iterations (e.g. `sleep 10`) to avoid
  long silent runs or I/O/database spikes.
- Exception: when the user explicitly provides an absolute path, or explicitly asks for a
  whole-disk / whole-database search, log investigation, or problem analysis, follow the
  user's request; state the scope and cost first, but still keep the short-gap rule for
  large queries.
</command_execution>";

pub fn coding_persona(model: &str, todo_enabled: bool, request_user_input_enabled: bool) -> String {
    let (b1, b2, b3, b4) = coding_persona_blocks(model, todo_enabled, request_user_input_enabled);
    format!("{b1}\n\n{b2}\n\n{b3}\n\n{b4}")
}

pub fn coding_persona_with_language(
    model: &str,
    preferred_language: Option<jeikcode_config::locale::Locale>,
    todo_enabled: bool,
    request_user_input_enabled: bool,
) -> String {
    let (b1, b2, b3, b4) = coding_persona_blocks_with_language(
        model,
        preferred_language,
        todo_enabled,
        request_user_input_enabled,
    );
    format!("{b1}\n\n{b2}\n\n{b3}\n\n{b4}")
}

pub fn coding_persona_blocks(
    model: &str,
    todo_enabled: bool,
    request_user_input_enabled: bool,
) -> (String, String, String, String) {
    coding_persona_blocks_with_capabilities(
        model,
        None,
        todo_enabled,
        request_user_input_enabled,
        true,
    )
}

pub fn coding_persona_blocks_with_language(
    model: &str,
    preferred_language: Option<jeikcode_config::locale::Locale>,
    todo_enabled: bool,
    request_user_input_enabled: bool,
) -> (String, String, String, String) {
    coding_persona_blocks_with_working_dir(
        model,
        preferred_language,
        todo_enabled,
        request_user_input_enabled,
        None,
    )
}

pub fn coding_persona_blocks_with_working_dir(
    model: &str,
    preferred_language: Option<jeikcode_config::locale::Locale>,
    todo_enabled: bool,
    request_user_input_enabled: bool,
    working_dir: Option<&std::path::Path>,
) -> (String, String, String, String) {
    coding_persona_blocks_with_context(
        model,
        preferred_language,
        todo_enabled,
        request_user_input_enabled,
        true,
        working_dir,
    )
}

#[allow(dead_code)]
pub(crate) fn coding_persona_with_capabilities(
    model: &str,
    preferred_language: Option<jeikcode_config::locale::Locale>,
    todo_enabled: bool,
    request_user_input_enabled: bool,
    review_enabled: bool,
) -> String {
    let (b1, b2, b3, b4) = coding_persona_blocks_with_capabilities(
        model,
        preferred_language,
        todo_enabled,
        request_user_input_enabled,
        review_enabled,
    );
    format!("{b1}\n\n{b2}\n\n{b3}\n\n{b4}")
}

pub(crate) fn coding_persona_blocks_with_capabilities(
    model: &str,
    preferred_language: Option<jeikcode_config::locale::Locale>,
    todo_enabled: bool,
    request_user_input_enabled: bool,
    review_enabled: bool,
) -> (String, String, String, String) {
    coding_persona_blocks_with_context(
        model,
        preferred_language,
        todo_enabled,
        request_user_input_enabled,
        review_enabled,
        None,
    )
}

pub(crate) fn coding_persona_blocks_with_context(
    _model: &str,
    _preferred_language: Option<jeikcode_config::locale::Locale>,
    _todo_enabled: bool,
    _request_user_input_enabled: bool,
    _review_enabled: bool,
    working_dir: Option<&std::path::Path>,
) -> (String, String, String, String) {
    crate::custom_prompts::seed_default_prompts();
    let block_1 = crate::custom_prompts::render_builtin_environment(working_dir);
    let offline =
        jeikcode_config::config::offline::is_offline_active().then(offline_environment_block);
    let (block_2, block_3, block_4) =
        crate::custom_prompts::render_builtin_editable_system_triple(offline.as_deref());
    (block_1, block_2, block_3, block_4)
}

/// 按规范顺序构造全部已启用的 `Role::System` 提示词序列（内置锁定 `Environment` +
/// 全局 `order.json` 系统块 + 工作区 `order.json` 系统块）。
pub(crate) fn coding_persona_ordered_system_blocks(
    _model: &str,
    _preferred_language: Option<jeikcode_config::locale::Locale>,
    _todo_enabled: bool,
    _request_user_input_enabled: bool,
    _review_enabled: bool,
    working_dir: Option<&std::path::Path>,
) -> Vec<String> {
    crate::custom_prompts::seed_default_prompts();
    let offline =
        jeikcode_config::config::offline::is_offline_active().then(offline_environment_block);
    crate::custom_prompts::assemble_system_prompt_blocks(working_dir, offline.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests run with no user prompts dir, so built-in Markdown seeds load directly.
    fn coding_persona(model: &str, todo_enabled: bool, request_user_input_enabled: bool) -> String {
        let _guard = crate::custom_prompts::EmbeddedRulesGuard::new();
        super::coding_persona(model, todo_enabled, request_user_input_enabled)
    }

    #[test]
    #[serial_test::serial(jeikcode_home)]
    fn default_seeded_persona_uses_system_rules_md() {
        let home = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let prompts = home.path().join("prompts");
        crate::custom_prompts::seed_prompts_into(&prompts);
        crate::custom_prompts::invalidate_cache_for_test();

        let p = super::coding_persona("deepseek-v4-flash", false, false);
        assert!(
            p.contains("## Execution Guidelines"),
            "default seed must use System Rules.md: {p}"
        );
        assert!(p.contains("## Tool Discipline"));
        assert!(p.contains("Identity: JeikCode AI coding Agent"));
        assert!(!p.contains("Git branch:"));
        assert!(
            !p.contains("## WORKFLOW:"),
            "asset rules must not contain the removed compiled fallback"
        );
        crate::custom_prompts::invalidate_cache_for_test();
    }

    #[test]
    fn asking_the_user_block_is_removed() {
        for enabled in [true, false] {
            let p = coding_persona("deepseek-v4-flash", false, enabled);
            assert!(
                !p.contains("## ASKING THE USER"),
                "the ASKING THE USER prompt block was removed (enabled={enabled})"
            );
        }
    }

    #[test]
    fn command_execution_is_system_3_and_explore_strategy_is_system_4() {
        let (b1, b2, b3, b4) = coding_persona_blocks("glm-5.2", true, false);
        assert!(b1.contains("Identity: JeikCode"));
        assert!(b2.contains("<system_rules>"));
        assert!(b3.starts_with("<command_execution>"));
        assert!(b3.contains("## COMMAND EXECUTION:"));
        assert!(b3.contains("Wrong: check GitHub connectivity"));
        assert!(b3.contains("## TOOL EXECUTION TUNING"));
        assert!(b3.contains("query-loop iterations"));
        assert!(b3.ends_with("</command_execution>"));
        assert!(!b3.contains("<todo_rules>"));
        assert!(b4.starts_with("<explore_strategy>"));
        assert!(b4.contains("code_explore"));
        assert!(b4.contains("read"));
        assert!(b4.ends_with("</explore_strategy>"));

        let full = coding_persona("glm-5.2", true, false);
        let command = full.find("<command_execution>").expect("command block");
        let explore = full.find("<explore_strategy>").expect("explore block");
        assert!(
            command < explore,
            "command_execution must precede explore_strategy"
        );
        assert!(!full.contains("<todo_rules>\n# Task Management"));

        let (_, _, call_b3, _) = coding_persona_blocks("glm-5.2", false, false);
        assert!(call_b3.starts_with("<command_execution>"));
    }

    #[test]
    fn persona_does_not_freeze_a_session_date() {
        let p = coding_persona("m", true, false);
        assert!(
            !p.contains("Today's date:"),
            "persona must not duplicate the per-turn date reminder: {p}"
        );
        assert!(
            !p.contains("## ENVIRONMENT:"),
            "ENVIRONMENT date block removed from persona: {p}"
        );
    }

    #[test]
    fn persona_carries_the_builtin_identity() {
        let p = coding_persona("deepseek-chat", true, false);
        assert!(
            p.contains("Identity: JeikCode AI coding Agent, provided by Jeik, running on your underlying model"),
            "identity must come from built-in Environment: {p}"
        );
        assert!(
            !p.contains("jeikcode:model"),
            "block 1 must not carry a model marker: {p}"
        );
        let identity_at = p.find("Identity: JeikCode").expect("identity present");
        assert!(
            identity_at < 400,
            "identity must lead the persona: {identity_at}"
        );
        assert!(p.contains("## Execution Guidelines"));
        assert!(p.contains("## Tool Discipline"));
        assert!(p.contains("## Task Execution Guidelines"));
        assert!(p.contains("## Task Checklist Guidelines & Operations:"));
        assert!(p.contains("## Output"));
        assert!(p.contains("<command_execution>"));
        assert!(p.contains("## COMMAND EXECUTION:"));
        assert!(
            !p.contains("## WORKFLOW:") && !p.contains("Prefer the real command"),
            "the removed compiled fallback must not appear: {p}"
        );
    }

    #[test]
    fn workflow_carries_intent_understanding() {
        let p = coding_persona("m", false, true);

        assert!(p.contains("## Execution Guidelines"));
        assert!(p.contains("Modification closure"));
        assert!(p.contains("## Tool Discipline"));
        assert!(p.contains("Concurrency first"));
        assert!(p.contains("<command_execution>"));
        assert!(p.contains("The no-re-check rule does NOT apply to code fixes"));
        assert!(p.contains("## Task Execution Guidelines"));
        assert!(p.contains("Task scope awareness"));
        assert!(p.contains("Root-cause architectural fixes"));
        assert!(p.contains("Objective technical review"));
        assert!(p.contains("## Task Checklist Guidelines & Operations:"));
        assert!(p.contains("Incremental Update (`update: [...]`)"));
        assert!(p.contains("## Output"));
        assert!(p.contains("list all modified files"));
    }

    #[test]
    fn progress_signposts_removed_to_prevent_token_collapse() {
        for model in ["m", "deepseek-v4-flash", "glm-5.2"] {
            let p = coding_persona(model, false, false);
            assert!(
                !p.contains("PROGRESS SIGNPOSTS") && !p.contains("SIGNPOST BEFORE ACTING"),
                "{model} must not contain signpost noise: {p}"
            );
        }
    }

    #[test]
    fn persona_carries_behavioral_guardrails() {
        let p = coding_persona("m", true, false);
        assert!(p.contains("Objective technical review"));
        assert!(p.contains("one complete check of all changes"));
    }

    #[test]
    fn persona_states_user_instruction_precedence() {
        let p = coding_persona("m", true, false);
        assert!(p.contains("## PRECEDENCE:"), "has a PRECEDENCE section");
        assert!(p.contains("AGENTS.md"), "names the user instruction files");
        assert!(
            p.contains("project_instructions >> memory > user_preferences > system_rules"),
            "states the four-tier override hierarchy"
        );
        let prec = p.find("## PRECEDENCE:").unwrap();
        let rules = p.find("## Execution Guidelines").unwrap_or(p.len());
        assert!(prec < rules, "PRECEDENCE precedes the default rules");
        assert!(p.contains("apply only the public `project_instructions` rules"));
    }

    #[test]
    fn legacy_bypassed_constants_physically_removed() {
        let p = coding_persona("glm-5.2", true, false);
        assert!(!p.contains("## TOOL DISCIPLINE (MANDATORY):"));
        assert!(!p.contains("## USER COMMUNICATION AND POLLING:"));
        assert!(!p.contains("## DELEGATING WITH `task`:"));
        assert!(!p.contains("## CODE REVIEW:"));
        assert!(!p.contains("## MEMORY:"));
        assert!(!p.contains("## SKILLS:"));
    }

    #[test]
    fn persona_keeps_the_soft_comment_density_rule() {
        let p = coding_persona("glm-5.2", true, false);
        assert!(
            p.contains("comment density"),
            "must keep the soft comment-density rule: {p}"
        );
    }

    #[test]
    fn persona_frames_efficiency_as_round_trips_not_fewer_tool_calls() {
        let p = coding_persona("m", true, false);
        assert!(
            p.contains("Concurrency first"),
            "must include the concurrency principle: {p}"
        );
        assert!(
            p.contains("complete all user-scoped tasks in one pass"),
            "must drive one-pass task completion: {p}"
        );
        assert!(
            !p.contains("minimal tool calls"),
            "must not tell the model to minimize tool calls"
        );
    }

    #[test]
    fn persona_does_not_advertise_the_unmounted_change_dir_tool() {
        // `change_dir` is deliberately NOT registered (capabilities `cd.rs`:
        // weak models loop on it, and the working directory stays fixed for
        // the session). The system prompt must therefore not tell the model
        // to use it — otherwise the model obeys, calls an unmounted tool, and
        // hits "unknown or unmounted tool: change_dir" (the reported
        // regression), then misleadingly claims `bash cd` switched the dir.
        let p = coding_persona("m", true, false);
        assert!(
            !p.contains("change_dir"),
            "persona must not advertise the unmounted `change_dir` tool"
        );
        // Guard the premise: change_dir is unregistered by design. If it ever
        // gets mounted, restore the directory-switch guidance deliberately.
        assert!(
            !jeikcode_capabilities::tools::coding_tool_names().contains(&"change_dir"),
            "change_dir is intentionally unregistered; if that changes, update the persona too"
        );
    }

    #[test]
    fn persona_drops_compaction_claim() {
        // Still must NOT make the over-stated "unlimited context" promise, and must
        // not reuse production's `## CONTEXT:` header (we use `## CONTEXT MANAGEMENT:`).
        let p = coding_persona("m", true, false);
        assert!(
            !p.contains("not limited by the context window"),
            "no false compaction promise"
        );
        assert!(
            !p.contains("## CONTEXT:"),
            "production's over-stated CONTEXT section stays dropped"
        );
    }

    #[test]
    fn persona_uses_asset_rules_and_environment() {
        let p = coding_persona("deepseek-v4-flash", true, false);
        for s in [
            "## Execution Guidelines",
            "## Tool Discipline",
            "## Task Execution Guidelines",
            "## Task Checklist Guidelines & Operations:",
            "## Output",
            "<environment>",
            "<explore_strategy>",
        ] {
            assert!(p.contains(s), "persona must carry `{s}`");
        }
        assert!(
            !p.contains("## WORKFLOW:") && !p.contains("Prefer the real command"),
            "the removed compiled fallback must not appear: {p}"
        );
    }

    #[test]
    fn persona_defaults_commit_message_to_conversation_language() {
        let guidance = commit_language_guidance(None);
        assert!(
            guidance.contains("Match the natural-language parts of the commit message to the user's current conversation language"),
            "commit guidance must cover the subject and body, not only the trailer"
        );
    }

    #[test]
    fn persona_uses_configured_commit_language_without_translating_protocol_tokens() {
        use jeikcode_config::locale::Locale;

        let zh = commit_language_guidance(Some(Locale::ZhCn));
        assert!(zh.contains("subject and body in Simplified Chinese"));
        assert!(zh.contains("Conventional Commit types/scopes"));

        let en = commit_language_guidance(Some(Locale::En));
        assert!(en.contains("subject and body in English"));
        assert!(en.contains("code identifiers, and trailers unchanged"));
    }

    #[test]
    fn persona_prefers_builtin_tools_over_shell_equivalents() {
        let p = coding_persona("m", true, false);
        assert!(
            p.contains("Prefer dedicated tools over `run_command` for file operations"),
            "persona must preserve tool preference: {p}"
        );
        assert!(
            p.contains("Use `run_command` only for tasks that dedicated tools cannot cover"),
            "persona must scope run_command to non-file tasks: {p}"
        );
    }

    #[test]
    fn persona_does_not_advertise_jeikcode_rest_tools() {
        let p = coding_persona("m", true, false);
        assert!(
            !p.contains("jeikcode_repo")
                && !p.contains("jeikcode_pr")
                && !p.contains("jeikcode_issue")
                && !p.contains("ATOMGIT TOOLS"),
            "persona must not advertise JeikCode REST tools: {p}"
        );
    }

    #[test]
    fn directory_inspection_guidance_recommends_read() {
        let p = coding_persona("m", true, false);
        assert!(
            p.contains("Prefer dedicated tools over `run_command` for file operations"),
            "must prefer dedicated file tools: {p}"
        );
        assert!(
            p.contains("Read generously"),
            "must recommend generous reads: {p}"
        );
    }

    #[test]
    fn context_routing_skips_repo_map_for_concrete_targets() {
        let p = coding_persona("m", true, false);
        assert!(
            !p.contains("repo_map"),
            "persona must not mention legacy repo_map: {p}"
        );
    }

    #[test]
    fn deepseek_does_not_get_firm_execution_discipline() {
        for model in ["deepseek-v4-flash", "deepseek-chat"] {
            let p = coding_persona(model, true, false);
            assert!(
                !p.contains("## EXECUTION DISCIPLINE")
                    && !p.contains("VERIFY BEFORE FINISHING")
                    && !p.contains("SKILL/PROCESS FIRST"),
                "{model} must not carry the extra execution block: {p}"
            );
        }
    }

    #[test]
    #[serial_test::serial(offline_verdict)]
    fn offline_block_present_when_offline() {
        use jeikcode_config::config::offline::{
            reset_offline_verdict_for_test, seed_offline_verdict, OfflineMode,
        };
        reset_offline_verdict_for_test();
        seed_offline_verdict(OfflineMode::On, None);
        let p = coding_persona("deepseek-v4-flash", true, false);
        assert!(
            p.contains("## OFFLINE ENVIRONMENT:"),
            "offline block must appear when offline: {p}"
        );
        reset_offline_verdict_for_test();
    }

    #[test]
    #[serial_test::serial(offline_verdict)]
    fn offline_block_absent_when_online() {
        use jeikcode_config::config::offline::{
            reset_offline_verdict_for_test, seed_offline_verdict, OfflineMode,
        };
        reset_offline_verdict_for_test();
        seed_offline_verdict(OfflineMode::Off, None);
        let p = coding_persona("deepseek-v4-flash", true, false);
        assert!(
            !p.contains("## OFFLINE ENVIRONMENT:"),
            "offline block must NOT appear when online: {p}"
        );
        reset_offline_verdict_for_test();
    }

    #[test]
    #[serial_test::serial(offline_verdict)]
    fn offline_note_appended_to_block() {
        use jeikcode_config::config::offline::{
            reset_offline_verdict_for_test, seed_offline_verdict, set_offline_note, OfflineMode,
        };
        reset_offline_verdict_for_test();
        seed_offline_verdict(OfflineMode::On, None);
        set_offline_note(Some("npm via nexus.internal".to_string()));
        let p = coding_persona("deepseek-v4-flash", true, false);
        assert!(
            p.contains("## OFFLINE ENVIRONMENT:"),
            "offline block header must appear: {p}"
        );
        assert!(
            p.contains("npm via nexus.internal"),
            "offline note must be appended: {p}"
        );
        reset_offline_verdict_for_test();
    }

    // request_user_input_switch_enabled() is now default ON: unset → true, =0/false/off → false.
    #[test]
    #[serial_test::serial(jeikcode_request_user_input_env)]
    fn request_user_input_switch_enabled_default_on() {
        std::env::remove_var("JEIKCODE_REQUEST_USER_INPUT");
        assert!(
            request_user_input_switch_enabled(),
            "unset JEIKCODE_REQUEST_USER_INPUT must default to ON"
        );
    }

    #[test]
    #[serial_test::serial(jeikcode_request_user_input_env)]
    fn request_user_input_switch_enabled_opt_out() {
        std::env::set_var("JEIKCODE_REQUEST_USER_INPUT", "0");
        assert!(
            !request_user_input_switch_enabled(),
            "JEIKCODE_REQUEST_USER_INPUT=0 must disable the tool"
        );
        std::env::remove_var("JEIKCODE_REQUEST_USER_INPUT");
    }
}
