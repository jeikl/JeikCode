//! Neutral coding **tools** (L1): fs `read`/`write`/`edit`/`list` + `bash` +
//! `grep`/`glob`, plus a generic approval middleware. Each implements the kernel
//! [`Tool`](jeikcode_kernel::tool::Tool) trait against the kernel's MINIMAL
//! [`ToolContext`](jeikcode_kernel::tool::ToolContext) (`working_dir` + `cancel`) —
//! deliberately WITHOUT any coding enrichments (no semantic / graph / lsp /
//! file_store / read_cache / file_history / budgets). Those belong to a higher
//! `codeintel` (L1) / `coding` (L2) layer; the neutral fs/exec core lives here.
//!
//! # Trust model (inherited from the kernel)
//!
//! These tools run with the host process's FULL ambient authority — the kernel does
//! not sandbox them (see [`jeikcode_kernel::tool`]). Relative paths resolve against
//! `ctx.working_dir`; absolute paths are honored as-is. There is deliberately NO
//! path-escape enforcement here: faking a sandbox at this layer would be FALSE
//! security. OS-level isolation (containers, seccomp, a restricted user) is the
//! EMBEDDER's responsibility.
//!
//! # Risk & approval
//!
//! Each tool declares an arg-aware [`risk`](jeikcode_kernel::tool::Tool::risk):
//! read/list/grep/glob are always `Safe`; write/edit are always `Risky` (they mutate
//! the filesystem); `bash` is `Risky` only for commands its danger classifier flags.
//! Risk is advisory metadata — the GATE is the composable [`ApprovalMiddleware`],
//! which reads `risk`, consults an injected [`PermissionStore`], and otherwise
//! round-trips the driver for a decision.

use ignore::WalkBuilder;
use jeikcode_kernel::tool::{ToolRegistry, ToolResult};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Last-resort per-turn high-water mark for composed child agents. Products can
/// override it, including `0` for unbounded; exact no-progress loops are handled
/// separately by the result-aware tool-loop policy.
const DEFAULT_CHILD_MAX_ROUNDS: u32 = 300;

pub mod approval;
pub mod artifact_watchdog;
pub mod bash;
pub mod bash_ctl;
pub mod bash_log;
pub mod bash_pty;
pub mod bash_runtime;
pub mod bash_workspace_gate;
pub mod call_target;
pub mod edit;
pub mod edit_history;
pub mod encoding;
pub mod glob;
pub mod grep;
pub mod jeikcode_config_guide;
pub mod output_artifact;
pub mod output_sanitizer;
pub mod read;
pub use crate::argument_repair as repair;
pub mod report_finding;
pub mod request_user_input;
pub mod sensitive_path;
pub mod task;
pub mod todo;
pub mod wait;
/// Network tools (`web_fetch` / `web_search`). Opt-in `web` feature (HTTP stack).
#[cfg(feature = "web")]
pub mod web_fetch;
#[cfg(feature = "web")]
pub mod web_search;
pub mod write;
pub mod write_approval;
pub mod write_state;

pub use crate::image_pipeline::ToolImagePipelineMiddleware;
pub use crate::shell_names::{
    extract_shell_command, is_shell_tool_name, SHELL_COMMAND_ALIASES, SHELL_COMMAND_KEY,
    SHELL_TOOL_ALIASES, SHELL_TOOL_NAME,
};
pub use approval::{
    parse_permission_decision, request_approval_decision, ApprovalMiddleware, ApprovalRequest,
    ApprovalResponse, InMemoryPermissionStore, PermissionDecision, PermissionStore, APPROVAL_KIND,
};
pub use artifact_watchdog::{ArtifactWatchdog, GLOBAL_MAX_CAPACITY, GLOBAL_TARGET_CAPACITY};
pub use bash::{
    bash_invocations, normalize_command_for_grant, run_shell, BashInvocation, BashTool, ShellExit,
    ShellOutcome,
};
pub use bash_ctl::TaskCtlTool;
pub use bash_log::{cleanup_session_logs, BackgroundLogWriter};
pub use bash_runtime::{BashRuntimeState, PulseVitalsReport};
pub use bash_workspace_gate::BashWorkspaceGate;
pub use call_target::{CallTargetCleanupMiddleware, CallTargetMiddleware, CallTargetTracker};
pub use edit::{acquire_path_write_lock, EditFileTool, EditLockGuard};
pub use glob::GlobTool;
pub use grep::GrepTool;
pub use jeikcode_config_guide::{JeikcodeConfigGuideTool, JeikcodeConfigTool};
pub use output_artifact::{
    adaptive_tool_output_budgets, artifact_id, AdaptiveToolOutputBudgets, ArtifactMiddleware,
    ArtifactStore, ARTIFACT_TRUNCATION_MARKER_PREFIX, TERMINAL_THRESHOLD_BYTES, THRESHOLD_BYTES,
};
pub use read::ReadFileTool;
pub use repair::{repair_tool_args, RepairToolArgsMiddleware};
pub use report_finding::{Finding, ReportFindingTool};
pub use sensitive_path::{path_is_sensitive, references_sensitive_path, SensitivePathGate};
pub use task::TaskTool;
pub use todo::{
    bind_todo_session, bind_todowrite, clear_todo_board, close_todo_board_if_complete,
    commit_todo_board, derive_current_todos, is_todo_tool_name, list_fully_completed,
    purge_todo_board, read_todo_board, read_todo_snapshot, rebind_todo_board, restore_todo_board,
    session_sticky_todos, todo_action_kind, todo_session_is_closed, unbind_todo_session, TodoBoard,
    TodoItem, TodoLive, TodoStatus, TodoTool, TODO_TOOL_ALIASES, TODO_TOOL_NAME,
};
pub use wait::WaitTool;
#[cfg(feature = "web")]
pub use web_fetch::WebFetchTool;
#[cfg(feature = "web")]
pub use web_search::WebSearchTool;
pub use write::WriteFileTool;
pub use write_approval::WriteApprovalGate;
pub use write_state::{
    check_write_permitted, record_edit, record_read, record_read_confirmed, record_write_success,
    WritePermission, WriteStateHook,
};

/// Names of the full neutral coding toolset — pass to
/// [`ToolRegistry::mount`](jeikcode_kernel::tool::ToolRegistry::mount).
pub fn coding_tool_names() -> &'static [&'static str] {
    &[
        "read",
        "write",
        "edit",
        "run_command",
        "task_ctl",
        "wait",
        "grep",
        "glob",
        "todo_write",
        "jeikcode_config",
        "request_user_input",
    ]
}

/// Register the full neutral coding toolset into `reg` (then `mount` the subset a
/// given specialization should expose to the model). Vision support OFF — `read`
/// reports images as binary (use [`register_coding_tools_with_vision`] for a VL model).
pub fn register_coding_tools(reg: &mut ToolRegistry) {
    register_coding_tools_with_vision(reg, false);
}

/// Like [`register_coding_tools`], but `vision` gates whether `read` hands an
/// image file back to the model as an actual picture (a VISION model SEES it) instead
/// of the "binary, cannot display" text. The caller decides the flag from the model
/// using [`crate::provider::model_suggests_vision`], the same detector used by the
/// provider image encoder.
pub fn register_coding_tools_with_vision(reg: &mut ToolRegistry, vision: bool) {
    register_coding_tools_with_vision_bash_and_window(
        reg,
        vision,
        Arc::new(BashRuntimeState::new()),
        None,
    );
}

/// Register coding tools while sharing one bash runtime state across the shell
/// tool and its control tools. CodingRuntime assembly should also pass this same
/// handle to `StatusReminderHook::with_runtime_state` and any child shell tools.
pub fn register_coding_tools_with_vision_and_bash_state(
    reg: &mut ToolRegistry,
    vision: bool,
    bash_runtime: Arc<BashRuntimeState>,
) {
    register_coding_tools_with_vision_bash_and_window(reg, vision, bash_runtime, None);
}

/// 与 [`register_coding_tools_with_vision_and_bash_state`] 相同，并额外向 `BashTool` 注入共享模型窗口大小句柄。
pub fn register_coding_tools_with_vision_bash_and_window(
    reg: &mut ToolRegistry,
    vision: bool,
    bash_runtime: Arc<BashRuntimeState>,
    context_window: Option<Arc<std::sync::atomic::AtomicU32>>,
) {
    let mut read = ReadFileTool::new(vision);
    let mut grep = GrepTool::new();
    let mut glob = GlobTool::new();
    if let Some(window) = &context_window {
        read = read.with_shared_context_window(Arc::clone(window));
        grep = grep.with_shared_context_window(Arc::clone(window));
        glob = glob.with_shared_context_window(Arc::clone(window));
    }
    reg.register(Arc::new(read));
    reg.register(Arc::new(WriteFileTool));
    reg.register(Arc::new(EditFileTool));
    reg.register(Arc::new(BashTool::with_runtime_state_and_context_window(
        Arc::clone(&bash_runtime),
        context_window,
    )));
    reg.register(Arc::new(TaskCtlTool::with_runtime_state(Arc::clone(
        &bash_runtime,
    ))));
    reg.register(Arc::new(WaitTool::with_runtime_state(Arc::clone(
        &bash_runtime,
    ))));
    reg.register(Arc::new(grep));
    reg.register(Arc::new(glob));
    reg.register(Arc::new(JeikcodeConfigTool::new()));
    // Single `todo_write` tool: accepts the full-list plan shape AND the incremental
    // `{action}` shape (merged — was a separate `todo` tool). One tool = no plan-vs-patch
    // tool-choice confusion for the model; the reducer distinguishes by arg SHAPE.
    reg.register(Arc::new(TodoTool::new()));
    // Gate on JEIKCODE_REQUEST_USER_INPUT (default ON — opt-out via 0/false/off/empty).
    // Register UNLESS the env var is explicitly set to a falsy value.
    //
    // INTENTIONAL DUPLICATION: the same env-var logic lives in
    // `jeikcode_config::config::request_user_input_enabled_from_env` (the authoritative
    // helper used by jeikcode-coding's tool-mount gate).  We cannot call that helper here
    // because `jeikcode-config` is NOT a dependency of `jeikcode-capabilities` under the
    // `tools` feature (it would drag in unwanted transitive deps for embedders that only
    // need the tools layer).  If you change the logic here, mirror the change in
    // `jeikcode-config/src/config/mod.rs::request_user_input_enabled_from_env` and vice
    // versa.  The two blocks MUST stay in sync.
    let request_user_input_on = match std::env::var("JEIKCODE_REQUEST_USER_INPUT")
        .ok()
        .as_deref()
        .map(|v| v.trim().to_ascii_lowercase())
    {
        Some(v) if v == "0" || v == "false" || v == "off" || v.is_empty() => false,
        _ => true, // default ON — unset, or any other value
    };
    if request_user_input_on {
        reg.register(Arc::new(
            crate::tools::request_user_input::RequestUserInputTool,
        ));
    }
}

/// Outcome of waiting on a spawned command capped by `[tools.bash] max_timeout_secs`.
#[derive(Debug)]
pub(crate) enum CappedCommandOutput {
    Output(std::process::Output),
    Io(std::io::Error),
    TimedOut(u64),
}

/// Run `cmd.output()` with `kill_on_drop` and the shared command hard-cap
/// (`[tools.bash] max_timeout_secs`). Every tool that waits on a spawned process
/// (`bash`, `git clone`, `web_fetch` curl fallback,
/// `parallel_edit` build probe) must go through this or `bash`'s own execute
/// loop, which reads the same config.
pub(crate) async fn output_with_max_timeout(cmd: tokio::process::Command) -> CappedCommandOutput {
    output_with_timeout_secs(cmd, bash::command_max_timeout_secs()).await
}

/// Same as [`output_with_max_timeout`] with an explicit wait budget (tests).
pub(crate) async fn output_with_timeout_secs(
    mut cmd: tokio::process::Command,
    secs: u64,
) -> CappedCommandOutput {
    use std::process::Stdio;
    cmd.kill_on_drop(true)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let secs = secs.max(1);
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return CappedCommandOutput::Io(e),
    };
    // Windows: Job Object reaps grandchildren (`cmd.exe` → `ping`, `git` →
    // `git-remote-https`). Direct `kill_on_drop` only kills the leader and
    // leaves the tree running, so the wait future (and the test runtime)
    // would sit until the descendant exits.
    #[cfg(windows)]
    let job = crate::process_utils::assign_child_to_kill_on_close_job(&child);
    #[cfg(windows)]
    let pid = child.id();
    match tokio::time::timeout(
        std::time::Duration::from_secs(secs),
        child.wait_with_output(),
    )
    .await
    {
        Ok(Ok(out)) => CappedCommandOutput::Output(out),
        Ok(Err(e)) => CappedCommandOutput::Io(e),
        Err(_) => {
            #[cfg(windows)]
            crate::process_utils::kill_windows_tree(&job, pid);
            CappedCommandOutput::TimedOut(secs)
        }
    }
}

/// Resolve a model-supplied path. Shared with `codeintel` via [`crate::pathutil`].
pub(crate) use crate::pathutil::{is_absolute_path, resolve_path};

/// Names every name-keyed gate must treat as a FILE MUTATION: the canonical tools first, then
/// the aliases that still dispatch. `create_file` is a long-recognised spelling (the daemon,
/// tuix and goal-summary layers already accept it), and the purged bulk-edit names stay listed
/// so a hallucinated call can never skip a gate. Single source: adding an alias here covers the
/// write-approval gate AND the worker scope gate at once.
pub const FILE_MUTATION_TOOLS: &[&str] = &[
    "edit",
    "edit_file",
    "write",
    "write_file",
    "create_file",
    "search_replace",
    "global_search_replace",
    "parallel_edit_files",
];

/// Case-insensitive membership test over [`FILE_MUTATION_TOOLS`].
pub fn is_file_mutation_tool(name: &str) -> bool {
    FILE_MUTATION_TOOLS
        .iter()
        .any(|t| name.eq_ignore_ascii_case(t))
}

/// The bulk-edit tools whose "target" is a search ROOT (a directory), not a single file.
pub fn is_search_replace_tool(name: &str) -> bool {
    name.eq_ignore_ascii_case("search_replace")
        || name.eq_ignore_ascii_case("global_search_replace")
}

/// Max entries listed in a not-found hint before it is truncated.
const HINT_MAX_ENTRIES: usize = 40;

/// Explain a not-found path by naming the deepest ancestor that DOES exist and listing what
/// is in it. Returns `""` when there is nothing safe or useful to say.
///
/// Why: `path not found: <abs path>` tells the model only that it was wrong, not where the
/// tree actually stops — so it guesses again, deeper (`app/src` → `app/src/main/java`), and
/// burns a turn per guess. The nearest existing ancestor plus its entries is the one fact
/// that ends the loop, and it is a fact we can prove by reading the directory (nothing here
/// asserts anything about what the model was *trying* to find).
///
/// SAFETY: the walk stops at the workspace boundary. These tools deliberately do NOT enforce
/// containment (see the module trust-model note), so a model may pass any absolute path; a
/// hint that listed whatever lies outside would turn a typo into "enumerate the user's home
/// directory into model context".
///
/// HANG-SAFE: the blocking `canonicalize`/`read_dir` run OFF the async runtime thread and are
/// bounded by [`gate_fs_timeout`] (a workspace on a stalled network mount can wedge these for
/// minutes — the same reason the permission gate uses [`run_bounded`]). A timeout degrades to
/// no hint, never a frozen turn loop. Centralized here so no call site can forget it.
pub(crate) async fn not_found_hint(missing: &Path, working_dir: &Path) -> String {
    let missing = missing.to_path_buf();
    let working_dir = working_dir.to_path_buf();
    run_bounded(gate_fs_timeout(), String::new(), move || {
        not_found_hint_blocking(&missing, &working_dir)
    })
    .await
}

/// Pure, blocking core of [`not_found_hint`] (kept separate so the boundary logic is unit-
/// testable without a runtime). MUST run off the async worker — see the wrapper.
fn not_found_hint_blocking(missing: &Path, working_dir: &Path) -> String {
    let Ok(root) = crate::pathnorm::canonicalize(working_dir) else {
        return String::new();
    };
    // Walk up from the parent — `missing` itself is the thing that does not exist.
    let mut cur = missing.parent();
    while let Some(candidate) = cur {
        // `canonicalize` succeeds only for paths that exist, so this doubles as the
        // existence test for each ancestor.
        if let Ok(real) = crate::pathnorm::canonicalize(candidate) {
            if !real.starts_with(&root) {
                return String::new(); // left the workspace — say nothing
            }
            if !real.is_dir() {
                return String::new(); // an ancestor is a FILE; there is nothing to list
            }
            return render_dir_hint(&real);
        }
        cur = candidate.parent();
    }
    String::new()
}

/// Render `dir`'s entries for a not-found hint: directories first (trailing `/`), then files,
/// each group sorted by name so the text is deterministic. Hard/default noise dirs are
/// dropped; log dirs stay visible because glob includes them and grep can open them.
fn render_dir_hint(dir: &Path) -> String {
    let Ok(read) = std::fs::read_dir(dir) else {
        return String::new();
    };
    let mut names: Vec<(bool, String)> = Vec::new();
    for ent in read.flatten() {
        let name = ent.file_name().to_string_lossy().into_owned();
        // Keep log/ops dirs visible: glob searches them by default and grep can open
        // them with include_ignored. Only hard/default noise is dropped here.
        if is_hard_skip_dir(&name) || is_default_skip_dir(&name) {
            continue;
        }
        let is_dir = ent.file_type().map(|t| t.is_dir()).unwrap_or(false);
        names.push((is_dir, name));
    }
    if names.is_empty() {
        return format!(
            "\nNearest existing directory: {} (it is empty).",
            crate::pathnorm::to_display(dir)
        );
    }
    names.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let total = names.len();
    let mut shown: Vec<String> = names
        .iter()
        .take(HINT_MAX_ENTRIES)
        .map(|(is_dir, n)| if *is_dir { format!("{n}/") } else { n.clone() })
        .collect();
    if total > HINT_MAX_ENTRIES {
        shown.push(format!("… (+{} more)", total - HINT_MAX_ENTRIES));
    }
    format!(
        "\nNearest existing directory: {} — contains: {}",
        crate::pathnorm::to_display(dir),
        shown.join(", ")
    )
}

/// Coerce every line ending in `s` to `eol` (`"\n"` or `"\r\n"`): collapse any `\r\n`
/// to `\n`, then expand to the target. Idempotent for `"\n"`. Used by the editors so a
/// model that copied LF text from `read` (which strips `\r` via `str::lines()`) can
/// still match — and not corrupt — a CRLF file on disk.
pub(crate) fn coerce_eol(s: &str, eol: &str) -> String {
    if eol == "\r\n" {
        s.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        s.replace("\r\n", "\n")
    }
}

/// 解析工具入参中的 `priority`（数字越大越先执行，默认 `0`，支持整数字符串；
/// 负数一律夹紧为 `0`，保证支持 `priority` 的工具始终为非负值）。
pub(crate) fn parse_execution_priority(args: &str) -> i32 {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(args) else {
        return 0;
    };
    let Some(raw) = v.get("priority") else {
        return 0;
    };
    let parsed = if let Some(n) = raw.as_i64() {
        Some(n)
    } else if let Some(s) = raw.as_str() {
        s.trim().parse::<i64>().ok()
    } else {
        None
    };
    parsed
        .map(|n| n.clamp(0, i64::from(i32::MAX)) as i32)
        .unwrap_or(0)
}

/// 解析工具入参中的 `require_prior_success`（默认 `false`：不因前序波次失败而跳过；`true` 则在更高优先级波次失败时跳过本调用）。
pub(crate) fn parse_require_prior_success(args: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(args) else {
        return false;
    };
    let Some(raw) = v.get("require_prior_success") else {
        return false;
    };
    if let Some(b) = raw.as_bool() {
        return b;
    }
    if let Some(s) = raw.as_str() {
        let trimmed = s.trim();
        if trimmed.eq_ignore_ascii_case("true") {
            return true;
        }
        if trimmed.eq_ignore_ascii_case("false") {
            return false;
        }
    }
    false
}

/// 统一生成 `priority` 参数的 JSON Schema 定义（面向模型的提示保持纯英文）。
pub(crate) fn priority_schema_property() -> serde_json::Value {
    serde_json::json!({
        "type": "integer",
        "minimum": 0,
        "default": 0,
        "description": "Optional wave priority (higher runs first, default 0)."
    })
}

/// 统一生成 `require_prior_success` 参数的 JSON Schema 定义（面向模型的提示保持纯英文）。
pub(crate) fn require_prior_success_schema_property() -> serde_json::Value {
    serde_json::json!({
        "type": "boolean",
        "default": false,
        "description": "Skip this call if a higher-priority call in this turn failed (default false)."
    })
}

/// Directories that must never be descended into: VCS/agent metadata and
/// internal state. These are not a user-toggleable noise filter.
pub(crate) const HARD_SKIP_DIRS: &[&str] = &[".git", ".jeikcode", ".jeik", ".claude"];

/// 工作区内/外文件遍历硬顶（N5③）：防止超大目录树无界扫盘。
pub(crate) const MAX_WALK_ENTRIES_IN_WORKSPACE: usize = 100_000;
pub(crate) const MAX_WALK_ENTRIES_OUTSIDE: usize = 50_000;

/// 扫描完整性正交状态（独立于结果条数与输出体积分档）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScanCompleteness {
    Complete,
    TimedOut { secs: u64 },
    WalkCap { max_entries: usize },
    Cancelled,
    MaxResultsCap { max_results: usize },
}

impl ScanCompleteness {
    pub(crate) fn is_complete(self) -> bool {
        matches!(self, Self::Complete)
    }

    pub(crate) fn from_walk(
        timed_out: bool,
        search_secs: u64,
        walk_report: &WalkReport,
        truncated_by_cap: Option<usize>,
    ) -> Self {
        if walk_report.cancelled {
            Self::Cancelled
        } else if timed_out {
            Self::TimedOut { secs: search_secs }
        } else if walk_report.hit_entry_cap {
            Self::WalkCap {
                max_entries: walk_report.max_entries,
            }
        } else if let Some(max_results) = truncated_by_cap {
            Self::MaxResultsCap { max_results }
        } else {
            Self::Complete
        }
    }
}

/// 单次遍历结果汇报（早停原因 + 无上限敏感条目下限计数与规则来源，不保存目标路径）。
#[derive(Debug, Default, Clone)]
pub(crate) struct WalkReport {
    pub hit_entry_cap: bool,
    pub max_entries: usize,
    pub cancelled: bool,
    pub skipped_sensitive_total: usize,
    pub skipped_sensitive_source: Option<PathBuf>,
}

/// 分层搜索超时（C6）：工作区内外统一默认 30s；
/// 若用户在 `[tools.timeouts] search_secs` 显式覆盖为非默认值，则优先尊重用户配置。
pub(crate) fn effective_search_timeout_secs(root: &Path, working_dir: &Path) -> u64 {
    let configured = tool_timeouts().search_secs;
    let default_secs = jeikcode_config::config::ToolTimeoutsConfig::default().search_secs;
    if root.starts_with(working_dir) || configured != default_secs {
        configured
    } else {
        default_secs
    }
}

/// 将路径规范化为可跨平台精确比对的键（去 `\\?\`、统一 `/`、去末尾 `/`；Windows 小写）。
fn normalize_mega_root_key(path: &Path) -> String {
    let norm = crate::pathnorm::canonicalize(path)
        .unwrap_or_else(|_| crate::pathnorm::lexical_normalize(path));
    let raw = norm.to_string_lossy();
    let stripped = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix("//?/"))
        .unwrap_or(&raw);
    let mut s = stripped.replace('\\', "/");
    if cfg!(windows) {
        s = s.to_ascii_lowercase();
        // 保留盘符根如 "c:/"，其余去掉末尾 '/'
        if s.len() > 3 && s.ends_with('/') {
            while s.len() > 3 && s.ends_with('/') {
                s.pop();
            }
        } else if s.len() == 2 && s.as_bytes()[1] == b':' {
            s.push('/');
        }
    } else if s.len() > 1 {
        while s.len() > 1 && s.ends_with('/') {
            s.pop();
        }
    }
    s
}

/// 防线 3（N5①④）：严格精确匹配（`==`，严禁 `starts_with`！）检测 `root` 是否为 OS 级巨型根，
/// 且始终跳过 `root == working_dir`。兄弟项目目录、`$TEMP`、`~/Downloads`、`.jeikcode` 等子目录 100% 放行。
pub(crate) fn is_os_mega_root(root: &Path, working_dir: &Path) -> bool {
    let root_key = normalize_mega_root_key(root);
    let wd_key = normalize_mega_root_key(working_dir);
    if root_key == wd_key {
        return false;
    }

    #[cfg(target_os = "windows")]
    {
        // 任意盘符根（如 `c:/`, `d:/`, `e:/`）
        let bytes = root_key.as_bytes();
        if bytes.len() == 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'/'
        {
            return true;
        }
        // 任意盘符下的 `*:/users`
        if bytes.len() == 8
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && &root_key[2..] == "/users"
        {
            return true;
        }
        if matches!(
            root_key.as_str(),
            "c:/windows" | "c:/program files" | "c:/program files (x86)" | "c:/programdata"
        ) {
            return true;
        }
        for env_key in ["USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
            if let Ok(val) = std::env::var(env_key) {
                if !val.trim().is_empty() && normalize_mega_root_key(Path::new(&val)) == root_key {
                    return true;
                }
            }
        }
        if let Some(home) = crate::pathutil::home_dir() {
            if normalize_mega_root_key(&home) == root_key {
                return true;
            }
        }
        false
    }

    #[cfg(target_os = "macos")]
    {
        if matches!(
            root_key.as_str(),
            "/" | "/System"
                | "/Library"
                | "/Applications"
                | "/usr"
                | "/var"
                | "/etc"
                | "/opt"
                | "/Users"
        ) {
            return true;
        }
        if let Some(home) = crate::pathutil::home_dir() {
            if normalize_mega_root_key(&home) == root_key
                || normalize_mega_root_key(&home.join("Library")) == root_key
            {
                return true;
            }
        }
        false
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if matches!(
            root_key.as_str(),
            "/" | "/var" | "/etc" | "/opt" | "/proc" | "/sys" | "/dev" | "/home" | "/root"
        ) {
            return true;
        }
        if let Some(home) = crate::pathutil::home_dir() {
            if normalize_mega_root_key(&home) == root_key {
                return true;
            }
        }
        false
    }
}

/// 巨型根 1ms 软降级：返回第一层子目录/文件清单（最多 30 条）与缩窄引导。
pub(crate) fn mega_root_downgrade_listing(root: &Path, tool_name: &str, pattern: &str) -> String {
    const MAX_ENTRIES: usize = 30;
    let display_root = crate::pathnorm::to_display(root);
    let mut items: Vec<(bool, String)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(root) {
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            let is_dir = ent.file_type().map(|t| t.is_dir()).unwrap_or(false);
            items.push((is_dir, name));
        }
    }
    items.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
    });
    let total = items.len();
    let mut lines: Vec<String> = items
        .iter()
        .take(MAX_ENTRIES)
        .map(|(is_dir, name)| {
            if *is_dir {
                format!("  {name}/")
            } else {
                format!("  {name}")
            }
        })
        .collect();
    if total > MAX_ENTRIES {
        lines.push(format!("  ... (+{} more entries)", total - MAX_ENTRIES));
    }
    let listing = if lines.is_empty() {
        "  (unable to list directory entries)".to_string()
    } else {
        lines.join("\n")
    };
    format!(
        "[{tool_name}: blocked unbounded recursive scan on OS mega-root `{display_root}` (pattern `{pattern}`). \
         Top-level entries ({shown} of {total}):]\n{listing}\n\n\
         Next: target a specific subdirectory in `path` (e.g. a project folder, `$TMPDIR`, `~/Downloads`, or `~/.jeikcode/...`), \
         use `read(path=\"{display_root}\")` to browse one level, or use `bash` for disk-usage summaries.",
        shown = total.min(MAX_ENTRIES),
    )
}

/// 判断单个一级目录/文件条目是否属于敏感路径（用于防止目录提示泄露敏感名称）。
fn is_sensitive_entry_name(
    path: &Path,
    name: &str,
    is_dir: bool,
    policy: Option<&crate::ignore_policy::IgnorePolicy>,
) -> bool {
    if policy.is_some_and(|p| p.is_sensitive(path)) {
        return true;
    }
    if sensitive_path::path_is_sensitive(path) {
        return true;
    }
    // 仅对当前条目名构造探针，避免父路径段误伤，同时捕获 `.ssh` / `secrets` / `.env.*` 等凭据条目。
    let probe = if is_dir {
        format!("\"/{name}/\"")
    } else {
        format!("\"/{name}\"")
    };
    sensitive_path::references_sensitive_path(&probe)
}

/// 收集搜索根下最多 `max_items` 个非敏感一级子目录名（单次 `read_dir`，< 1ms），用于超时/触顶时指明下一跳落点；
/// 若有更多目录或目录内文件，克制提示模型改用 `read(path=..., offset=...)` 自行翻页浏览。
pub(crate) fn list_first_level_subdirs_suffix(root: &Path, max_items: usize) -> String {
    if !root.is_dir() || max_items == 0 {
        return String::new();
    }
    let policy = crate::ignore_policy::IgnorePolicy::load(root);
    let mut dirs: Vec<String> = Vec::new();
    let mut has_files = false;
    if let Ok(rd) = std::fs::read_dir(root) {
        for ent in rd.flatten() {
            let path = ent.path();
            let name = ent.file_name().to_string_lossy().into_owned();
            match ent.file_type() {
                Ok(t) if t.is_dir() => {
                    if !is_sensitive_entry_name(&path, &name, true, Some(&policy)) {
                        dirs.push(name);
                    }
                }
                Ok(_) => {
                    if !is_sensitive_entry_name(&path, &name, false, Some(&policy)) {
                        has_files = true;
                    }
                }
                Err(_) => {}
            }
        }
    }
    if dirs.is_empty() && !has_files {
        return String::new();
    }
    let display = crate::pathnorm::to_display(root);
    if dirs.is_empty() {
        return format!(" Use `read(path=\"{display}\", offset=1)` to page directory files.");
    }
    dirs.sort_by_key(|a| a.to_ascii_lowercase());
    let total = dirs.len();
    let mut shown: Vec<String> = dirs.into_iter().take(max_items).collect();
    if total > max_items {
        shown.push(format!("... (+{} more)", total - max_items));
    }
    format!(
        " Subdirs: {}. Use `read(path=\"{display}\", offset=1)` to page more dirs/files.",
        shown.join(", ")
    )
}

/// 按条目上限和字节预算拼接目录/条目名称列表，超出时补 `(+N more)`。
fn format_capped_entry_names(
    names: &[String],
    remaining_items: &mut usize,
    remaining_bytes: &mut usize,
) -> String {
    let mut shown: Vec<String> = Vec::new();
    for name in names {
        let sep_len = if shown.is_empty() { 0 } else { 2 };
        let needed = sep_len + name.len();
        if *remaining_items == 0 || (!shown.is_empty() && needed > *remaining_bytes) {
            break;
        }
        *remaining_items -= 1;
        *remaining_bytes = remaining_bytes.saturating_sub(needed);
        shown.push(name.clone());
    }
    let omitted = names.len().saturating_sub(shown.len());
    if omitted > 0 {
        shown.push(format!("(+{omitted} more)"));
    }
    shown.join(", ")
}

/// 零命中三档克制目录/忽略披露（单次 `read_dir(root)`，< 1ms，绝不递归，绝不泄露敏感目录/文件名）：
/// 1. 若 `root` 一级子目录中存在任何非敏感 `HARD_SKIP_DIRS` 或默认忽略目录，1 行全量列完（兜底上限 30 项 / 1 KiB）；
/// 2. 无跳过目录且 `include_entries_fallback=true` 时：`<= 15` 项附 1 行紧凑条目名，`> 15` 项附 1 句 `read(..., offset=1)` 引导。
pub(crate) fn format_zero_match_dir_disclosure(
    root: &Path,
    display_path: &str,
    policy_root: &Path,
    include_ignored: bool,
    include_logs: bool,
    include_entries_fallback: bool,
) -> Option<String> {
    const MAX_DISCLOSED_SKIP_DIRS: usize = 30;
    const MAX_DISCLOSED_BYTES: usize = 1024;
    const MAX_INLINE_ENTRIES: usize = 15;

    if !root.is_dir() || path_in_upload_store(root) {
        return None;
    }
    let Ok(rd) = std::fs::read_dir(root) else {
        return None;
    };

    let in_workspace = root.starts_with(policy_root);
    let policy = if in_workspace {
        crate::ignore_policy::IgnorePolicy::load_for_dir(policy_root, root)
    } else {
        crate::ignore_policy::IgnorePolicy::load(root)
    };
    let root_in_skip_dir = root
        .components()
        .any(|c| c.as_os_str().to_str().map(is_skip_dir).unwrap_or(false))
        || root_is_gitignored(root, policy_root)
        || (root != policy_root && policy.is_noise_ignored(root));
    let allow_noise = include_ignored || root_in_skip_dir;

    let gitignore_layers =
        collect_git_ignore_matchers(root, if in_workspace { policy_root } else { root }, true);

    let mut hard_skipped: Vec<String> = Vec::new();
    let mut ignored_dirs: Vec<String> = Vec::new();
    let mut visible_entries: Vec<(bool, String)> = Vec::new();

    for ent in rd.flatten() {
        let path = ent.path();
        let name = ent.file_name().to_string_lossy().into_owned();
        let is_dir = ent.file_type().map(|t| t.is_dir()).unwrap_or(false);

        // 安全边界：敏感凭据目录/文件绝不参与点名披露（仅由排除槽位做下限计数）。
        if is_sensitive_entry_name(&path, &name, is_dir, Some(&policy)) {
            continue;
        }
        if is_dir && is_upload_store_dir(&name) {
            continue;
        }

        if is_dir {
            if is_hard_skip_dir(&name) {
                hard_skipped.push(name);
                continue;
            }
            let gitignored =
                !allow_noise && git_ignore_source(&gitignore_layers, &path, true).is_some();
            let is_ignored = (!allow_noise
                && (is_default_skip_dir(&name) || policy.is_noise_ignored(&path) || gitignored))
                || (!include_logs && is_log_dir(&name));
            if is_ignored {
                ignored_dirs.push(name);
            } else {
                visible_entries.push((true, format!("{name}/")));
            }
        } else {
            visible_entries.push((false, name));
        }
    }

    if !hard_skipped.is_empty() || !ignored_dirs.is_empty() {
        hard_skipped.sort_by_key(|s| s.to_ascii_lowercase());
        ignored_dirs.sort_by_key(|s| s.to_ascii_lowercase());
        let mut remaining_items = MAX_DISCLOSED_SKIP_DIRS;
        let mut remaining_bytes = MAX_DISCLOSED_BYTES;
        let mut parts: Vec<String> = Vec::new();
        if !hard_skipped.is_empty() {
            let formatted = format_capped_entry_names(
                &hard_skipped,
                &mut remaining_items,
                &mut remaining_bytes,
            );
            parts.push(format!("hard-skipped ({formatted})"));
        }
        if !ignored_dirs.is_empty() {
            let formatted = format_capped_entry_names(
                &ignored_dirs,
                &mut remaining_items,
                &mut remaining_bytes,
            );
            parts.push(format!("ignored ({formatted})"));
        }
        let action = if ignored_dirs.is_empty() {
            format!(
                "Pass a dir directly in path=, or browse with read(path=\"{display_path}\", offset=1)."
            )
        } else {
            format!(
                "Pass a dir in path=, set include_ignored=true, or browse with read(path=\"{display_path}\", offset=1)."
            )
        };
        return Some(format!(
            "[Not searched at '{display_path}': {}. {action}]",
            parts.join("; ")
        ));
    }

    if !include_entries_fallback || visible_entries.is_empty() {
        return None;
    }

    if visible_entries.len() <= MAX_INLINE_ENTRIES {
        visible_entries.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
        });
        let total = visible_entries.len();
        let names: Vec<String> = visible_entries.into_iter().map(|(_, n)| n).collect();
        let mut rem_items = MAX_INLINE_ENTRIES;
        let mut rem_bytes = MAX_DISCLOSED_BYTES;
        let formatted = format_capped_entry_names(&names, &mut rem_items, &mut rem_bytes);
        Some(format!("[Entries ({total}): {formatted}]"))
    } else {
        Some(format!(
            "[Directory has {} entries. Use read(path=\"{display_path}\", offset=1) to inspect directory entries.]",
            visible_entries.len()
        ))
    }
}

/// 判断搜索根是否显式落入忽略/构建产物目录（如 `target`、`node_modules` 或 `.gitignore` 目录）。
pub(crate) fn is_explicit_ignored_dir_root(root: &Path, working_dir: &Path) -> bool {
    root.is_dir()
        && (root
            .components()
            .any(|c| c.as_os_str().to_str().is_some_and(is_skip_dir))
            || root_is_gitignored(root, working_dir))
}

/// 克制的搜索超时提示：常规目录只引导缩窄 `path`/`glob` + 1 层子目录（不推 `code_explore`）；
/// 仅当显式穿透忽略/构建目录仍超时时，额外给出原生 `rg` 多核旁路。
pub(crate) fn format_search_timeout_hint(
    root: &Path,
    working_dir: &Path,
    search_secs: u64,
    scope_params: &str,
    disable_flags: &str,
    include_ignored: bool,
) -> String {
    let subdirs = list_first_level_subdirs_suffix(root, 15);
    let in_ignored = include_ignored || is_explicit_ignored_dir_root(root, working_dir);
    if in_ignored {
        let display = crate::pathnorm::to_display(root);
        format!(
            "[Search timed out ({search_secs}s) in ignored dir `{display}`; narrow {scope_params}{disable_flags}, or use `run_command` with `rg` for a multi-core scan.{subdirs}]"
        )
    } else {
        format!(
            "[Search timed out ({search_secs}s); narrow {scope_params}{disable_flags}.{subdirs}]"
        )
    }
}

/// 防线 2（N5②）：`HARD_SKIP_DIRS` 冲突 0ms 快纠偏。
/// 当 `pattern` 显式指向 `.jeikcode/`、`.git/`、`.jeik/`、`.claude/` 而 `root` 本身并不在该目录内时，
/// 立即提示改写到 `path` 参数（避免全树白扫 0 条）。
pub(crate) fn check_hard_skip_pattern_conflict(
    pattern: &str,
    root: &Path,
    tool_name: &str,
) -> Option<String> {
    let norm_pat = pattern.replace('\\', "/");
    let root_has = |dir: &str| {
        root.components().any(|c| {
            c.as_os_str()
                .to_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(dir))
        })
    };
    for &skip_dir in HARD_SKIP_DIRS {
        if root_has(skip_dir) {
            continue;
        }
        let seg_hit = norm_pat
            .split('/')
            .any(|seg| seg.eq_ignore_ascii_case(skip_dir));
        if seg_hit {
            let extra = if skip_dir == ".jeikcode" {
                let data_dir = jeikcode_config::config::Config::default_path()
                    .parent()
                    .map(crate::pathnorm::to_display)
                    .unwrap_or_else(|| "~/.jeikcode".to_string());
                format!(
                    " Note: global JeikCode data lives at `{data_dir}` (you can pass `path=\"{data_dir}/...\"` or `path=\"~/.jeikcode/...\"` directly)."
                )
            } else {
                String::new()
            };
            return Some(format!(
                "[{tool_name}: `{skip_dir}` is in HARD_SKIP_DIRS and is not descended into from a parent root. \
                 Pass `{skip_dir}` directly in `path` instead of inside `pattern` (e.g. `path=\"{skip_dir}\"`).{extra}]"
            ));
        }
    }
    None
}

/// 格式化敏感路径排除提示（零路径泄露：只输出下限计数与规则来源，绝不打印目标敏感文件名或路径）。
pub(crate) fn format_skipped_sensitive_badge(
    skipped_total: usize,
    source: Option<&Path>,
    base: &Path,
    complete_scan: bool,
) -> Option<String> {
    if skipped_total == 0 {
        return None;
    }
    if !complete_scan {
        return Some(format!(
            "[Excluded by policy (partial scan): at least {skipped_total} sensitive path(s) skipped. Use `read` on an explicit path (approval-gated) if needed.]"
        ));
    }
    let rule = match source {
        Some(src) => {
            let rel = crate::pathnorm::to_display(src.strip_prefix(base).unwrap_or(src));
            format!(" Rule: {rel}.")
        }
        None => " Rule: built-in sensitive path policy.".to_string(),
    };
    Some(format!(
        "[Excluded by policy: at least {skipped_total} sensitive path(s).{rule} Use `read` on an explicit path (approval-gated) if needed.]"
    ))
}

/// High-volume, low-signal directories. Skipped by default; `include_ignored`
/// opens them for an explicit "search everything non-sensitive" request.
pub(crate) const DEFAULT_SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "__pycache__",
    ".next",
    "dist",
    "build",
    ".cache",
    "vendor",
    ".venv",
    "venv",
    ".idea",
    ".vscode",
];

/// Log/ops directories. `glob` includes these by default (path discovery is
/// cheap); `grep` only reads them when `include_logs=true`.
pub(crate) const LOG_DIRS: &[&str] = &["datalog", "logs", "log", "runs"];

/// Should a directory with this name be skipped by the default search policy?
pub(crate) fn is_default_skip_dir(name: &str) -> bool {
    DEFAULT_SKIP_DIRS.contains(&name) || name.starts_with(".venv-")
}

/// Should a directory with this name be skipped unconditionally?
pub(crate) fn is_hard_skip_dir(name: &str) -> bool {
    HARD_SKIP_DIRS.contains(&name)
}

/// Is this one of the log/ops directories?
pub(crate) fn is_log_dir(name: &str) -> bool {
    LOG_DIRS.contains(&name)
}

/// Any directory that the default walker may skip (hard + default + log).
pub(crate) fn is_skip_dir(name: &str) -> bool {
    is_hard_skip_dir(name) || is_default_skip_dir(name) || is_log_dir(name)
}

/// WebUI user-upload store. Gitignored so it stays out of project VCS, but
/// `read` / `grep` / `glob` must still see it — these files
/// are attachments the model is expected to open, not project source.
pub const USER_UPLOAD_STORE_DIR: &str = ".jeikcode_store";

pub(crate) fn is_upload_store_dir(name: &str) -> bool {
    name.eq_ignore_ascii_case(USER_UPLOAD_STORE_DIR)
}

/// True when `path` is `.jeikcode_store` itself or lives under one.
pub(crate) fn path_in_upload_store(path: &Path) -> bool {
    path.components().any(|c| {
        c.as_os_str()
            .to_str()
            .map(is_upload_store_dir)
            .unwrap_or(false)
    })
}

fn apply_skip_dirs(
    builder: &mut WalkBuilder,
    include_ignored: bool,
    include_logs: bool,
    policy: Option<std::sync::Arc<crate::ignore_policy::IgnorePolicy>>,
    enforce_sensitive: bool,
    skipped_sensitive_count: Option<Arc<std::sync::atomic::AtomicUsize>>,
    skipped_sensitive_source: Option<Arc<std::sync::Mutex<Option<PathBuf>>>>,
) {
    builder.filter_entry(move |e| {
        // The root entry being searched (depth 0) must never be pruned by name,
        // even if the caller explicitly targeted a directory named e.g. "target" or "node_modules".
        if e.depth() == 0 {
            return true;
        }
        // The policy is rooted at the WORKSPACE, not the search subdirectory.
        // This is what makes `grep path=src` honor `<workspace>/.jeikcode/*`.
        let policy_sensitive =
            enforce_sensitive && policy.as_ref().is_some_and(|p| p.is_sensitive(e.path()));
        let hard_sensitive =
            enforce_sensitive && !policy_sensitive && sensitive_path::path_is_sensitive(e.path());
        if policy_sensitive || hard_sensitive {
            // 无上限下限计数 + 首次规则来源采集：绝不读取文件内容，绝不记录目标路径。
            if let Some(cnt) = &skipped_sensitive_count {
                cnt.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            if policy_sensitive {
                if let (Some(src_slot), Some(pol)) = (&skipped_sensitive_source, policy.as_ref()) {
                    if let Ok(mut guard) = src_slot.lock() {
                        if guard.is_none() {
                            *guard = pol
                                .explain(e.path(), crate::ignore_policy::VisibilityProfile::Search)
                                .map(|(_, source)| source);
                        }
                    }
                }
            }
            return false;
        }
        if let Some(policy) = policy.as_ref() {
            if !include_ignored && policy.is_noise_ignored(e.path()) {
                return false;
            }
        }
        if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            if let Some(name) = e.file_name().to_str() {
                if is_upload_store_dir(name) {
                    return false; // `.jeikcode_store` 仅显式指向或零命中兜底时触达
                }
                if is_hard_skip_dir(name) {
                    return false;
                }
                if include_ignored {
                    return true;
                }
                if include_logs && is_log_dir(name) {
                    return true;
                }
                return !(is_default_skip_dir(name) || is_log_dir(name));
            }
        }
        true
    });
}

fn gitignore_off_walk(root: &Path) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .git_ignore(false)
        .git_global(false)
        .git_exclude(false)
        .ignore(false)
        .parents(false);
    builder
}

struct GitIgnoreLayer {
    base: PathBuf,
    source: PathBuf,
    matcher: ignore::gitignore::Gitignore,
}

fn build_git_ignore_layer(base: &Path, source: &Path) -> Option<GitIgnoreLayer> {
    if !source.is_file() {
        return None;
    }
    let mut gb = ignore::gitignore::GitignoreBuilder::new(base);
    if gb.add(source).is_some() {
        return None;
    }
    let matcher = gb.build().ok()?;
    Some(GitIgnoreLayer {
        base: base.to_path_buf(),
        source: source.to_path_buf(),
        matcher,
    })
}

/// 解析 `start` 所在 Git 仓库根目录与 `info/exclude` 路径（兼容普通仓库与 worktree/submodule）。
fn resolve_git_repo_and_exclude(start: &Path) -> Option<(PathBuf, PathBuf)> {
    for anc in start.ancestors() {
        let dot_git = anc.join(".git");
        if dot_git.is_dir() {
            return Some((anc.to_path_buf(), dot_git.join("info").join("exclude")));
        }
        if dot_git.is_file() {
            let content = std::fs::read_to_string(&dot_git).ok()?;
            let gitdir_raw = content
                .lines()
                .find_map(|line| line.strip_prefix("gitdir:"))
                .map(str::trim)?;
            let gitdir_path = Path::new(gitdir_raw);
            let gitdir = if gitdir_path.is_absolute() {
                gitdir_path.to_path_buf()
            } else {
                anc.join(gitdir_path)
            };
            // linked worktree 的共享 exclude 位于 commondir 下；若不存在则回退到 gitdir 本身。
            let common_dir = std::fs::read_to_string(gitdir.join("commondir"))
                .ok()
                .map(|raw| {
                    let p = Path::new(raw.trim());
                    if p.is_absolute() {
                        p.to_path_buf()
                    } else {
                        gitdir.join(p)
                    }
                });
            let exclude = common_dir
                .map(|d| d.join("info").join("exclude"))
                .filter(|p| p.is_file())
                .unwrap_or_else(|| gitdir.join("info").join("exclude"));
            return Some((anc.to_path_buf(), exclude));
        }
    }
    None
}

/// 按 Git 优先级（低 → 高）评估基础层与附加嵌套层，返回最终生效的忽略规则来源文件。
fn git_ignore_source_with_extra(
    base_layers: &[GitIgnoreLayer],
    extra_layers: &[&GitIgnoreLayer],
    path: &Path,
    is_dir: bool,
) -> Option<PathBuf> {
    let mut ignored_by: Option<PathBuf> = None;
    for layer in base_layers.iter().chain(extra_layers.iter().copied()) {
        let Ok(rel) = path.strip_prefix(&layer.base) else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        match layer.matcher.matched_path_or_any_parents(rel, is_dir) {
            ignore::Match::Ignore(_) => {
                ignored_by = Some(layer.source.clone());
            }
            ignore::Match::Whitelist(_) => {
                ignored_by = None;
            }
            ignore::Match::None => {}
        }
    }
    ignored_by
}

/// 按 Git 优先级（低 → 高）评估各忽略层，返回最终生效的忽略规则来源文件。
fn git_ignore_source(layers: &[GitIgnoreLayer], path: &Path, is_dir: bool) -> Option<PathBuf> {
    git_ignore_source_with_extra(layers, &[], path, is_dir)
}

/// 收集从仓库根（或 `policy_root`）到 `target_dir` 的 `.git/info/exclude` 与逐级 `.gitignore` 层。
/// 已被上层规则忽略的目录，其内部 `.gitignore` 按 Git 语义不会生效并会被跳过。
fn collect_git_ignore_matchers(
    target_dir: &Path,
    policy_root: &Path,
    include_target_dir: bool,
) -> Vec<GitIgnoreLayer> {
    let mut layers = Vec::new();
    let repo_info = if target_dir.starts_with(policy_root) {
        resolve_git_repo_and_exclude(policy_root)
    } else {
        resolve_git_repo_and_exclude(target_dir)
    };
    let chain_root = repo_info
        .as_ref()
        .map(|(repo_root, _)| repo_root.as_path())
        .filter(|repo_root| target_dir.starts_with(repo_root))
        .unwrap_or_else(|| {
            if target_dir.starts_with(policy_root) {
                policy_root
            } else {
                target_dir
            }
        });

    if let Some((ref repo_root, ref exclude)) = repo_info {
        if target_dir.starts_with(repo_root) {
            if let Some(layer) = build_git_ignore_layer(repo_root, exclude) {
                layers.push(layer);
            }
        }
    }

    let max_dir = if include_target_dir {
        Some(target_dir)
    } else {
        target_dir.parent()
    };
    let Some(max_dir) = max_dir.filter(|d| d.starts_with(chain_root)) else {
        return layers;
    };

    let mut dirs = Vec::new();
    let mut cur = Some(max_dir);
    while let Some(d) = cur {
        dirs.push(d.to_path_buf());
        if d == chain_root {
            break;
        }
        cur = d.parent();
    }
    dirs.reverse();

    for dir in dirs {
        if git_ignore_source(&layers, &dir, true).is_some() {
            continue;
        }
        let gi_path = dir.join(".gitignore");
        if let Some(layer) = build_git_ignore_layer(&dir, &gi_path) {
            layers.push(layer);
        }
    }
    layers
}

/// 检查 `root` 本身是否位于 `.gitignore`（含逐级子目录）或 `.git/info/exclude` 所忽略的路径下，
/// 用于支持显式 `path="ignored_dir"` 自动穿透噪音层。
fn root_is_gitignored(root: &Path, policy_root: &Path) -> bool {
    if !root.starts_with(policy_root) || root == policy_root {
        return false;
    }
    let Some(parent) = root.parent() else {
        return false;
    };
    let layers = collect_git_ignore_matchers(parent, policy_root, true);
    git_ignore_source(&layers, root, root.is_dir()).is_some()
}

enum PreparedProjectWalk {
    Cancelled,
    UploadStore(WalkBuilder),
    Main {
        builder: WalkBuilder,
        allow_noise: bool,
        include_logs: bool,
        policy: Arc<crate::ignore_policy::IgnorePolicy>,
    },
}

fn prepare_project_walk(
    root: &Path,
    policy_root: &Path,
    hidden: bool,
    include_ignored: bool,
    include_logs: bool,
    max_depth: Option<usize>,
    cancel: Option<&tokio_util::sync::CancellationToken>,
) -> PreparedProjectWalk {
    if path_in_upload_store(root) {
        let mut b = gitignore_off_walk(root);
        if let Some(d) = max_depth {
            b.max_depth(Some(d));
        }
        return PreparedProjectWalk::UploadStore(b);
    }

    // F4 修复：仅当搜索根位于工作区内时调用带限时的 `load_deep_with_cancel`，
    // 工作区外一律走轻量 `IgnorePolicy::load`（0 递归，彻底消除 `C:\Users` 100s+ 卡死）。
    let in_workspace = root.starts_with(policy_root);
    let policy = if in_workspace {
        Arc::new(crate::ignore_policy::IgnorePolicy::load_deep_with_cancel(
            policy_root,
            cancel,
        ))
    } else {
        Arc::new(crate::ignore_policy::IgnorePolicy::load(root))
    };
    if cancel.is_some_and(|c| c.is_cancelled()) {
        return PreparedProjectWalk::Cancelled;
    }

    // 显式指向忽略目录（`target` / `logs` / `.jeik` / `.gitignore` 规则命中的目录等）时自动穿透噪音层，
    // 隐私敏感层始终无条件拦截。
    let root_in_skip_dir = root
        .components()
        .any(|c| c.as_os_str().to_str().map(is_skip_dir).unwrap_or(false))
        || root_is_gitignored(root, policy_root)
        || (root != policy_root && policy.is_noise_ignored(root));
    let allow_noise = include_ignored || root_in_skip_dir;

    let mut main = WalkBuilder::new(root);
    // N4 噪音层恢复 `.gitignore` + `.codegraphignore`：
    // - 默认遵循仓库 `.gitignore` / `.git/info/exclude`（滤掉 `.jeik/` 等私仓垃圾）；
    // - `include_ignored=true` 或显式指向忽略目录时关闭 `.gitignore` 穿透。
    main.hidden(hidden)
        .git_ignore(!allow_noise)
        .git_global(false)
        .git_exclude(!allow_noise)
        .ignore(false)
        .parents(!allow_noise);
    if let Some(d) = max_depth {
        main.max_depth(Some(d));
    }
    PreparedProjectWalk::Main {
        builder: main,
        allow_noise,
        include_logs,
        policy,
    }
}

/// 多线程并行三层搜索可见性遍历（F4 + F5 + N4 + N5③）：
/// 1. 隐私层无条件拦截：`.codegraphignore.graph` + `is_hard_sensitive_path` 永远生效，仅累计无上限下限计数与规则来源（绝不泄露目标路径）；
/// 2. 噪音层恢复 `.gitignore` + `.codegraphignore`；显式指向忽略目录（`path=".jeik"` / `path="logs"` / gitignored 目录）或 `include_ignored=true` 自动穿透；
/// 3. 工作区外严禁调用 `load_deep`（直接 `IgnorePolicy::load`，0 递归）；
/// 4. 贯通 `cancel` 取消令牌（每 128 步轮询）与 `MAX_WALK_ENTRIES` 硬上限（工作区内 100K / 工作区外 50K），为 `grep`/`glob` 提供多核遍历吞吐。
#[allow(clippy::too_many_arguments)]
pub(crate) fn for_each_project_entry_parallel<T: Send>(
    root: &Path,
    policy_root: &Path,
    hidden: bool,
    include_ignored: bool,
    include_logs: bool,
    max_depth: Option<usize>,
    cancel: Option<&tokio_util::sync::CancellationToken>,
    init_thread: impl Fn() -> T + Sync,
    visit: impl Fn(&mut T, &ignore::DirEntry) -> ignore::WalkState + Sync,
) -> WalkReport {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let in_workspace = root.starts_with(policy_root);
    let max_entries = if in_workspace {
        MAX_WALK_ENTRIES_IN_WORKSPACE
    } else {
        MAX_WALK_ENTRIES_OUTSIDE
    };
    let mut report = WalkReport {
        hit_entry_cap: false,
        max_entries,
        cancelled: false,
        skipped_sensitive_total: 0,
        skipped_sensitive_source: None,
    };

    let (mut builder, scan_ignored, scan_logs, policy, enforce_sensitive) =
        match prepare_project_walk(
            root,
            policy_root,
            hidden,
            include_ignored,
            include_logs,
            max_depth,
            cancel,
        ) {
            PreparedProjectWalk::Cancelled => {
                report.cancelled = true;
                return report;
            }
            PreparedProjectWalk::UploadStore(b) => (b, true, true, None, false),
            PreparedProjectWalk::Main {
                builder,
                allow_noise,
                include_logs,
                policy,
            } => (builder, allow_noise, include_logs, Some(policy), true),
        };

    let skipped_count = Arc::new(AtomicUsize::new(0));
    let skipped_source = Arc::new(std::sync::Mutex::new(None::<PathBuf>));
    apply_skip_dirs(
        &mut builder,
        scan_ignored,
        scan_logs,
        policy,
        enforce_sensitive,
        Some(Arc::clone(&skipped_count)),
        Some(Arc::clone(&skipped_source)),
    );

    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4);
    builder.threads(threads);

    let total_visited = AtomicUsize::new(0);
    let hit_entry_cap = AtomicBool::new(false);
    let cancelled = AtomicBool::new(false);
    let visit_ref = &visit;
    let total_visited_ref = &total_visited;
    let hit_entry_cap_ref = &hit_entry_cap;
    let cancelled_ref = &cancelled;

    builder.build_parallel().run(|| {
        let mut local_state = init_thread();
        let mut loop_count = 0usize;
        Box::new(move |entry_res| {
            let Ok(entry) = entry_res else {
                return ignore::WalkState::Continue;
            };
            if total_visited_ref.fetch_add(1, Ordering::Relaxed) >= max_entries {
                hit_entry_cap_ref.store(true, Ordering::Relaxed);
                return ignore::WalkState::Quit;
            }
            loop_count += 1;
            if loop_count >= 64 {
                loop_count = 0;
                if cancel.is_some_and(|c| c.is_cancelled()) {
                    cancelled_ref.store(true, Ordering::Relaxed);
                    return ignore::WalkState::Quit;
                }
            }
            visit_ref(&mut local_state, &entry)
        })
    });

    report.hit_entry_cap = hit_entry_cap.load(Ordering::Relaxed);
    report.cancelled = cancelled.load(Ordering::Relaxed);
    if enforce_sensitive {
        report.skipped_sensitive_total = skipped_count.load(Ordering::Relaxed);
        if let Ok(guard) = skipped_source.lock() {
            report.skipped_sensitive_source = guard.clone();
        }
    }
    report
}

/// 零命中兜底时按需遍历 `<root>/.jeikcode_store`（N4②：普通有命中搜索不再无谓扫描附件目录）。
pub(crate) fn for_each_upload_store_entry(
    root: &Path,
    cancel: Option<&tokio_util::sync::CancellationToken>,
    mut visit: impl FnMut(&ignore::DirEntry) -> bool,
) {
    let store = root.join(USER_UPLOAD_STORE_DIR);
    if !store.is_dir() {
        return;
    }
    let mut builder = gitignore_off_walk(&store);
    apply_skip_dirs(&mut builder, true, true, None, false, None, None);
    let mut count = 0usize;
    for entry in builder.build().flatten() {
        count += 1;
        if count % 128 == 0 && cancel.is_some_and(|c| c.is_cancelled()) {
            break;
        }
        if !visit(&entry) {
            break;
        }
    }
}

/// Files that a zero-match search could have missed because the search filter
/// hides them. Used only for the post-search guidance message.
#[derive(Default)]
pub(crate) struct SearchVisibilityHint {
    /// Files hidden by the user-toggleable `.gitignore` / `.codegraphignore` noise list.
    pub noise: Vec<PathBuf>,
    /// Source file that produced the highest-precedence noise decision.
    pub noise_source: Option<PathBuf>,
    /// Log files hidden by the grep default log policy.
    pub logs: Vec<PathBuf>,
    /// Uncapped lower-bound count of credential files hidden by the sensitive policy
    /// (observed within the 400ms budget). Paths are never collected or surfaced.
    pub sensitive_count: usize,
    /// Source file that produced the highest-precedence sensitive decision.
    pub sensitive_source: Option<PathBuf>,
}

/// Collect a few non-sensitive files under `root` that the current search filters hide,
/// plus an uncapped count (within 400 ms) of sensitive files without exposing their paths.
/// Only runs on a complete zero-match response.
pub(crate) fn search_visibility_hint(
    root: &Path,
    policy_root: &Path,
    include_logs: bool,
    matches_noise: impl Fn(&Path) -> bool,
) -> SearchVisibilityHint {
    let mut hint = SearchVisibilityHint::default();
    let Ok(meta) = std::fs::metadata(root) else {
        return hint;
    };
    // The upload store is intentionally always searchable.
    if path_in_upload_store(root) {
        return hint;
    }
    let in_workspace = root.starts_with(policy_root);
    let policy = if in_workspace {
        crate::ignore_policy::IgnorePolicy::load_deep(policy_root)
    } else {
        crate::ignore_policy::IgnorePolicy::load(root)
    };
    // N4③：零命中提示同时检查 `.git/info/exclude` 与逐级 `.gitignore`（含 `root` 下子目录），引导 `include_ignored=true`。
    let base_gitignore_layers =
        collect_git_ignore_matchers(root, if in_workspace { policy_root } else { root }, true);
    let mut nested_gitignore_cache: std::collections::HashMap<PathBuf, Option<GitIgnoreLayer>> =
        std::collections::HashMap::new();

    let deadline = Instant::now() + Duration::from_millis(400);
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .git_ignore(false)
        .git_global(false)
        .git_exclude(false)
        .ignore(false);
    // Scan non-hard entries so ignored/sensitive candidates are countable (sensitive files are never read).
    apply_skip_dirs(&mut builder, true, true, None, false, None, None);

    for entry in builder.build().flatten() {
        if Instant::now() >= deadline {
            break;
        }
        let path = entry.path();
        if path == root && meta.is_dir() {
            continue;
        }
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let is_sensitive = policy.is_sensitive(path) || sensitive_path::path_is_sensitive(path);
        if is_sensitive {
            hint.sensitive_count += 1;
            if hint.sensitive_source.is_none() {
                hint.sensitive_source = policy
                    .explain(path, crate::ignore_policy::VisibilityProfile::Search)
                    .map(|(_, source)| source);
            }
            continue;
        }
        let is_log = path
            .extension()
            .map(|x| x.eq_ignore_ascii_case("log"))
            .unwrap_or(false)
            || path
                .components()
                .any(|c| c.as_os_str().to_str().map(is_log_dir).unwrap_or(false));
        if !include_logs && is_log {
            if hint.logs.len() < 5 && matches_noise(path) {
                hint.logs.push(path.to_path_buf());
            }
            continue;
        }
        let gitignored_source = eval_git_ignore_with_nested(
            &base_gitignore_layers,
            &mut nested_gitignore_cache,
            root,
            path,
        );
        let noise_ignored = policy.is_noise_ignored(path);
        if (noise_ignored || gitignored_source.is_some())
            && hint.noise.len() < 5
            && matches_noise(path)
        {
            if hint.noise_source.is_none() {
                hint.noise_source = if noise_ignored {
                    policy
                        .explain(path, crate::ignore_policy::VisibilityProfile::Search)
                        .map(|(_, source)| source)
                } else {
                    gitignored_source
                };
            }
            hint.noise.push(path.to_path_buf());
        }
    }
    hint
}

/// 在基础忽略层之上按需缓存并叠加 `root` 之下子目录的 `.gitignore` 规则。
fn eval_git_ignore_with_nested(
    base_layers: &[GitIgnoreLayer],
    nested_cache: &mut std::collections::HashMap<PathBuf, Option<GitIgnoreLayer>>,
    root: &Path,
    file_path: &Path,
) -> Option<PathBuf> {
    let Some(parent) = file_path.parent() else {
        return git_ignore_source(base_layers, file_path, false);
    };
    if parent == root || !parent.starts_with(root) {
        return git_ignore_source(base_layers, file_path, false);
    }

    let mut nested_dirs = Vec::new();
    let mut cur = Some(parent);
    while let Some(d) = cur {
        if d == root {
            break;
        }
        nested_dirs.push(d.to_path_buf());
        cur = d.parent();
    }
    nested_dirs.reverse();

    for dir in &nested_dirs {
        nested_cache
            .entry(dir.clone())
            .or_insert_with(|| build_git_ignore_layer(dir, &dir.join(".gitignore")));
    }

    let mut applied: Vec<&GitIgnoreLayer> = Vec::new();
    for dir in &nested_dirs {
        let Some(Some(layer)) = nested_cache.get(dir) else {
            continue;
        };
        // 若某个上层规则已忽略该子目录本身，按 Git 语义不再应用其内部 `.gitignore`。
        if git_ignore_source_with_extra(base_layers, &applied, dir, true).is_some() {
            continue;
        }
        applied.push(layer);
    }
    git_ignore_source_with_extra(base_layers, &applied, file_path, false)
}

/// Heuristic binary sniff over the first 8 KiB: any NUL byte ⇒ binary (the `file(1)`
/// heuristic); otherwise >30% non-text control bytes ⇒ binary. The 30% threshold
/// tolerates UTF-8 multibyte text (CJK / emoji), which a byte-level scan would
/// otherwise misread as "control".
pub(crate) fn looks_binary(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(8192)];
    if sample.is_empty() {
        return false;
    }
    if sample.contains(&0) {
        return true;
    }
    let nonprint = sample
        .iter()
        .filter(|&&b| b < 9 || (b > 13 && b < 32))
        .count();
    nonprint * 100 / sample.len() > 30
}

/// A successful tool result (`is_error: false`). `call_id` is filled by the kernel
/// after `execute` returns.
pub(crate) fn ok(content: impl Into<String>) -> ToolResult {
    ToolResult {
        call_id: String::new(),
        content: content.into(),
        is_error: false,
        images: vec![],
        exit_status: None,
        background_meta: None,
    }
}
/// A successful tool result that also carries inline `images` for a VISION model to
/// SEE (e.g. `read` returning a picture). The agent loop lifts these onto a
/// follow-up `Role::User` message — the only role a provider serializes images on.
pub(crate) fn ok_with_images(
    content: impl Into<String>,
    images: Vec<jeikcode_kernel::message::ImageContent>,
) -> ToolResult {
    ToolResult {
        call_id: String::new(),
        content: content.into(),
        is_error: false,
        images,
        exit_status: None,
        background_meta: None,
    }
}
/// A failed tool result (`is_error: true`) — surfaced to the model so it can recover.
pub(crate) fn err(content: impl Into<String>) -> ToolResult {
    ToolResult {
        call_id: String::new(),
        content: content.into(),
        is_error: true,
        images: vec![],
        exit_status: None,
        background_meta: None,
    }
}

/// Load `[tools.timeouts]` from `~/.jeikcode/config.toml`, else recommended defaults.
pub(crate) fn tool_timeouts() -> jeikcode_config::config::ToolTimeoutsConfig {
    jeikcode_config::config::ToolTimeoutsConfig::load_effective()
}

/// Max wall-clock a permission gate may spend on blocking filesystem classification
/// (path canonicalization). The workspace can sit on a stalled mount (e.g. a hung
/// network share) where `std::fs::canonicalize` blocks for minutes; bounding it keeps
/// the kernel's turn loop responsive (Esc/Ctrl-C stay live) instead of freezing — the
/// exact symptom of a `before()` gate hanging on `/Volumes/<share>`.
/// Sourced from `[tools.timeouts] fs_gate_secs` (default 36s).
pub(crate) fn gate_fs_timeout() -> std::time::Duration {
    std::time::Duration::from_secs(tool_timeouts().fs_gate_secs)
}

/// Run blocking `f` OFF the async worker (so a stalled syscall can't pin the runtime
/// thread mid-poll), bounded by `timeout`. Returns `default` if `f` doesn't finish in
/// time or its thread panics — a hung filesystem degrades to a safe fallback, never a
/// hang. The orphaned blocking thread is abandoned (it finishes when the syscall
/// eventually returns); acceptable for the rare stalled-mount case.
pub(crate) async fn run_bounded<T, F>(timeout: std::time::Duration, default: T, f: F) -> T
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    match tokio::time::timeout(timeout, tokio::task::spawn_blocking(f)).await {
        Ok(Ok(v)) => v,
        _ => default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::tool::ToolRegistry;

    fn hanging_shell_command() -> tokio::process::Command {
        #[cfg(windows)]
        {
            let mut c = tokio::process::Command::new("cmd.exe");
            c.args(["/C", "ping -n 30 127.0.0.1 >nul"]);
            crate::process_utils::suppress_console_window(&mut c);
            c
        }
        #[cfg(not(windows))]
        {
            let mut c = tokio::process::Command::new("sh");
            c.args(["-c", "sleep 30"]);
            c
        }
    }

    fn echo_shell_command() -> tokio::process::Command {
        #[cfg(windows)]
        {
            let mut c = tokio::process::Command::new("cmd.exe");
            c.args(["/C", "echo ok"]);
            crate::process_utils::suppress_console_window(&mut c);
            c
        }
        #[cfg(not(windows))]
        {
            let mut c = tokio::process::Command::new("sh");
            c.args(["-c", "echo ok"]);
            c
        }
    }

    #[tokio::test]
    async fn output_with_timeout_secs_kills_hanging_command() {
        let start = std::time::Instant::now();
        let got = output_with_timeout_secs(hanging_shell_command(), 1).await;
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "hard cap must kill the process tree, not wait out the 30s hang: {:?}",
            start.elapsed()
        );
        match got {
            CappedCommandOutput::TimedOut(secs) => {
                assert_eq!(secs, 1, "timeout budget is the value we passed in")
            }
            CappedCommandOutput::Output(out) => panic!(
                "expected TimedOut, command exited {:?} stdout={:?}",
                out.status,
                String::from_utf8_lossy(&out.stdout)
            ),
            CappedCommandOutput::Io(e) => panic!("expected TimedOut, got Io: {e}"),
        }
    }

    #[tokio::test]
    async fn output_with_timeout_secs_returns_output_when_fast() {
        let got = output_with_timeout_secs(echo_shell_command(), 15).await;
        match got {
            CappedCommandOutput::Output(out) => {
                assert!(out.status.success(), "echo must succeed: {:?}", out.status);
                assert!(
                    String::from_utf8_lossy(&out.stdout)
                        .to_ascii_lowercase()
                        .contains("ok"),
                    "stdout={:?}",
                    String::from_utf8_lossy(&out.stdout)
                );
            }
            other => panic!("expected Output, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn run_bounded_yields_default_when_blocking_exceeds_timeout() {
        // A stalled syscall (simulated by a long sleep on the blocking thread) must NOT
        // hang the caller: the bound fires and returns the safe default well before the
        // closure would finish.
        let got = run_bounded(std::time::Duration::from_millis(50), false, || {
            std::thread::sleep(std::time::Duration::from_millis(800));
            true
        })
        .await;
        assert!(
            !got,
            "exceeding the timeout must return the default, not block"
        );
    }

    #[tokio::test]
    async fn run_bounded_returns_value_when_fast() {
        let got = run_bounded(std::time::Duration::from_secs(5), false, || true).await;
        assert!(got, "a fast closure returns its real value");
    }

    /// A model that guesses a conventional layout (`app/src/main/java` for a Gradle project)
    /// gets `path not found` and nothing else — so it guesses again, deeper. The hint gives it
    /// the one fact that ends the guessing: where the path stops existing, and what is actually
    /// there.
    #[test]
    fn not_found_hint_names_nearest_existing_ancestor_and_its_entries() {
        let d = tempfile::tempdir().unwrap();
        let wd = d.path();
        std::fs::create_dir(wd.join("app")).unwrap();
        std::fs::write(wd.join("app").join("build.gradle"), "").unwrap();
        std::fs::create_dir(wd.join("app").join("libs")).unwrap();

        // The model guessed two levels past where the tree actually stops.
        let hint = not_found_hint_blocking(&wd.join("app/src/main/java"), wd);

        assert!(hint.contains("app"), "{hint}");
        assert!(hint.contains("build.gradle"), "{hint}");
        assert!(hint.contains("libs/"), "directories are marked: {hint}");
    }

    /// The tools deliberately do NOT enforce workspace containment (see the module trust-model
    /// note), so a model can hand in any absolute path. Listing a directory outside the
    /// workspace would pull the user's home — or anything else on disk — into model context as
    /// a side effect of a typo. The hint stays inside the workspace or says nothing.
    #[test]
    fn not_found_hint_never_lists_outside_the_working_dir() {
        let d = tempfile::tempdir().unwrap();
        let wd = d.path().join("workspace");
        std::fs::create_dir(&wd).unwrap();
        // A sibling of the workspace, holding something we must never enumerate.
        let outside = d.path().join("elsewhere");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("id_rsa"), "").unwrap();

        let hint = not_found_hint_blocking(&outside.join("nope/deeper"), &wd);

        assert!(
            hint.is_empty(),
            "must not enumerate outside the workspace: {hint}"
        );
    }

    /// The HARD escape the boundary actually defends: a symlink INSIDE the workspace that
    /// points OUT of it. A byte-prefix check on the un-resolved path would pass
    /// (`<wd>/link/...` starts with `<wd>`) and leak the target's contents; the guard is only
    /// sound because it canonicalizes both sides (resolving the symlink) before comparing. This
    /// pins that — if `pathnorm::canonicalize` were ever swapped for a lexical normalizer, the
    /// leak would come back and this test would catch it. (Unix-only: reliable symlink creation.)
    #[cfg(unix)]
    #[test]
    fn not_found_hint_does_not_follow_a_symlink_out_of_the_workspace() {
        let d = tempfile::tempdir().unwrap();
        let wd = d.path().join("workspace");
        std::fs::create_dir(&wd).unwrap();
        let outside = d.path().join("secrets");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("id_rsa"), "").unwrap();
        // A symlink inside the workspace pointing at the secret dir outside it.
        std::os::unix::fs::symlink(&outside, wd.join("link")).unwrap();

        // The model asks for a missing path UNDER the escaping symlink.
        let hint = not_found_hint_blocking(&wd.join("link/nope"), &wd);

        assert!(
            hint.is_empty() && !hint.contains("id_rsa"),
            "a symlink escaping the workspace must not be enumerated: {hint}"
        );
    }

    /// `..` traversal that climbs out of the workspace is resolved by canonicalize and rejected,
    /// same as the symlink case.
    #[test]
    fn not_found_hint_rejects_dotdot_escape() {
        let d = tempfile::tempdir().unwrap();
        let wd = d.path().join("workspace");
        std::fs::create_dir(&wd).unwrap();
        let outside = d.path().join("secrets");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("id_rsa"), "").unwrap();

        let hint = not_found_hint_blocking(&wd.join("../secrets/nope"), &wd);

        assert!(hint.is_empty(), "a `..` escape must say nothing: {hint}");
    }

    /// The workspace root itself is a valid nearest-existing ancestor — that is the common
    /// case for a first-turn guess like `src/` in a project that has no `src/`.
    #[test]
    fn not_found_hint_accepts_the_working_dir_itself_as_the_ancestor() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("main.py"), "").unwrap();

        let hint = not_found_hint_blocking(&d.path().join("src"), d.path());

        assert!(hint.contains("main.py"), "{hint}");
    }

    /// The canonical list of tool names `register_coding_tools` and
    /// `coding_tool_names` must agree on — the single source of truth for these
    /// tests. Adding/removing a tool updates only this list; the assertions below
    /// fail if the code doesn't match.
    const EXPECTED_TOOL_NAMES: &[&str] = &[
        "read",
        "write",
        "edit",
        "run_command",
        "task_ctl",
        "wait",
        "grep",
        "glob",
        "todo_write",
        "jeikcode_config",
    ];

    #[test]
    fn coding_tool_names_matches_expected_list() {
        let names = coding_tool_names();
        // Every name in EXPECTED_TOOL_NAMES must appear in coding_tool_names().
        for expected_name in EXPECTED_TOOL_NAMES {
            assert!(
                names.contains(expected_name),
                "coding_tool_names() must include '{expected_name}'"
            );
        }
        // "request_user_input" is always included in coding_tool_names() (mount() skips it
        // when JEIKCODE_REQUEST_USER_INPUT is off; the name itself is unconditional).
        assert!(
            names.contains(&"request_user_input"),
            "coding_tool_names() must include 'request_user_input'"
        );
        assert!(
            !names.contains(&"fetch_output"),
            "coding_tool_names() must not include deleted 'fetch_output'"
        );
        assert!(
            !names.contains(&"memory"),
            "coding_tool_names() must not include 'memory'"
        );
        // No stale or duplicate names beyond EXPECTED_TOOL_NAMES + the gated extras.
        let extras: &[&str] = &["request_user_input"];
        let expected_full: Vec<&str> = EXPECTED_TOOL_NAMES
            .iter()
            .copied()
            .chain(extras.iter().copied())
            .collect();
        let mut sorted_names = names.to_vec();
        sorted_names.sort();
        let mut sorted_expected = expected_full.clone();
        sorted_expected.sort();
        assert_eq!(
            sorted_names, sorted_expected,
            "coding_tool_names() must match EXPECTED_TOOL_NAMES + request_user_input"
        );
    }

    #[test]
    fn register_coding_tools_has_no_extra_or_missing_tools() {
        let mut reg = ToolRegistry::new();
        register_coding_tools(&mut reg);

        // Mount all names from the expected list.
        let mounted = reg.mount(EXPECTED_TOOL_NAMES);
        for name in EXPECTED_TOOL_NAMES {
            assert!(
                mounted.get(name).is_some(),
                "registered tool '{name}' must be mountable by name"
            );
            // Each mounted tool's name() must match the key it was registered under.
            let tool = mounted.get(name).unwrap();
            assert_eq!(
                tool.name(),
                *name,
                "tool.name() must match the registration key '{name}'"
            );
        }
        // The mount must have resolved exactly the expected number of tools.
        assert_eq!(
            mounted.defs().len(),
            EXPECTED_TOOL_NAMES.len(),
            "mount must resolve all expected tools"
        );
    }

    #[test]
    fn register_coding_tools_all_tools_have_valid_defs() {
        let mut reg = ToolRegistry::new();
        register_coding_tools(&mut reg);
        let mounted = reg.mount(EXPECTED_TOOL_NAMES);

        for def in mounted.defs() {
            assert!(!def.name.is_empty(), "tool name must not be empty");
            assert!(
                !def.description.is_empty(),
                "tool '{}' must have a description",
                def.name
            );
            assert!(
                def.parameters.get("type").and_then(|v| v.as_str()) == Some("object"),
                "tool '{}' parameters must be a JSON object with type=object",
                def.name
            );
        }
    }

    #[test]
    fn unmounted_tools_are_not_resolvable() {
        let mut reg = ToolRegistry::new();
        register_coding_tools(&mut reg);

        // Mount only a subset; tools not in this list must not resolve.
        let subset = &["read_file", "bash", "grep"];
        let mounted = reg.mount(subset);
        assert!(mounted.get("read_file").is_some());
        assert!(mounted.get("bash").is_some());
        assert!(mounted.get("run_command").is_some());
        assert_eq!(
            mounted.get("bash").unwrap().name(),
            "run_command",
            "canonical name is run_command; bash is an alias"
        );
        assert!(mounted.get("grep").is_some());
        // An unmounted tool must not be resolvable.
        assert!(
            mounted.get("write_file").is_none(),
            "unmounted tool must not resolve"
        );
        assert!(
            mounted.get("edit_file").is_none(),
            "unmounted tool must not resolve"
        );
        assert!(
            mounted.get("open_file").is_none(),
            "unmounted tool must not resolve"
        );
    }

    /// A `/model` swap re-registers `read_file` (see `coding::parts::assemble`) to refresh
    /// its vision flag. This guards the mechanism that fix relies on: re-registering with a
    /// new `vision` value OVERWRITES the prior `read_file`, so a model swap from text→vision
    /// (or vision→text) actually changes how it treats an image — it does not go stale.
    #[tokio::test]
    async fn re_registering_read_file_overwrites_its_vision_flag() {
        use jeikcode_kernel::tool::{ProgressSink, ToolContext};
        let d = tempfile::tempdir().unwrap();
        // JPEG-ish blob with a NUL so `looks_binary` flags it.
        std::fs::write(d.path().join("c.jpg"), [0xFFu8, 0xD8, 0xFF, 0xE0, 0x00]).unwrap();
        let ctx = ToolContext {
            working_dir: d.path().to_path_buf(),
            cancel: Default::default(),
            progress: ProgressSink::noop(),
            requester: None,
        };

        // First mount: text-only model → read of an image stays the binary-text dead-end.
        let mut reg = ToolRegistry::new();
        register_coding_tools_with_vision(&mut reg, false);
        let r = reg
            .mount(&["read_file"])
            .get("read_file")
            .unwrap()
            .execute(r#"{"file_path":"c.jpg"}"#, &ctx)
            .await;
        assert!(
            r.images.is_empty() && r.content.starts_with("Binary file"),
            "{}",
            r.content
        );

        // Re-register on the SAME registry as if the model swapped to a VL model → the read
        // tool must now hand over the image, proving the swap takes effect (no stale flag).
        register_coding_tools_with_vision(&mut reg, true);
        let r = reg
            .mount(&["read_file"])
            .get("read_file")
            .unwrap()
            .execute(r#"{"file_path":"c.jpg"}"#, &ctx)
            .await;
        assert_eq!(
            r.images.len(),
            1,
            "after re-register with vision, image must be attached: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn shared_bash_runtime_links_task_ctl_with_coding_tools() {
        use jeikcode_kernel::tool::{ProgressSink, ToolContext};

        let rt = Arc::new(BashRuntimeState::new());
        let mut reg = ToolRegistry::new();
        register_coding_tools_with_vision_and_bash_state(&mut reg, false, Arc::clone(&rt));
        let mounted = reg.mount(&["task_ctl"]);
        let tool = mounted.get("task_ctl").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext {
            working_dir: dir.path().to_path_buf(),
            cancel: Default::default(),
            progress: ProgressSink::noop(),
            requester: None,
        };
        let result = tool.execute(r#"{"action":"list"}"#, &ctx).await;
        assert!(!result.is_error, "{}", result.content);
        assert!(result.content.contains("No active background tasks"));
    }

    #[test]
    fn todo_write_registered_under_canonical_name() {
        let mut reg = ToolRegistry::new();
        register_coding_tools(&mut reg);
        let mounted = reg.mount(coding_tool_names());
        let names: Vec<String> = mounted.defs().into_iter().map(|d| d.name).collect();
        assert!(
            names.iter().any(|n| n == TODO_TOOL_NAME),
            "todo_write must be registered: {names:?}"
        );
        assert!(
            !names.iter().any(|n| n == "todowrite"),
            "legacy smashed name must not be advertised: {names:?}"
        );
        assert!(
            mounted.get("todowrite").is_some(),
            "legacy todowrite alias must still resolve"
        );
        assert_eq!(mounted.get("todowrite").unwrap().name(), TODO_TOOL_NAME);
        assert_eq!(mounted.get("todo").unwrap().name(), TODO_TOOL_NAME);
    }

    #[test]
    fn write_tool_registered_with_aliases_and_create_file() {
        let mut reg = ToolRegistry::new();
        register_coding_tools(&mut reg);
        let mounted = reg.mount(coding_tool_names());
        assert_eq!(mounted.get("write").unwrap().name(), "write");
        assert_eq!(mounted.get("write_file").unwrap().name(), "write");
        assert_eq!(mounted.get("create_file").unwrap().name(), "write");
    }

    #[test]
    #[serial_test::serial(request_user_input_env)]
    fn request_user_input_gated_on_by_default_off_when_opt_out() {
        // default (unset) → registered (default ON)
        std::env::remove_var("JEIKCODE_REQUEST_USER_INPUT");
        let mut reg = ToolRegistry::new();
        register_coding_tools_with_vision(&mut reg, false);
        let names_on: Vec<String> = reg
            .mount(&["request_user_input"])
            .defs()
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert!(
            names_on.iter().any(|n| n == "request_user_input"),
            "must be ON by default: {names_on:?}"
        );

        // explicit opt-out → NOT registered
        std::env::set_var("JEIKCODE_REQUEST_USER_INPUT", "0");
        let mut reg2 = ToolRegistry::new();
        register_coding_tools_with_vision(&mut reg2, false);
        let names_off: Vec<String> = reg2
            .mount(&["request_user_input"])
            .defs()
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert!(
            !names_off.iter().any(|n| n == "request_user_input"),
            "must be OFF when opt-out: {names_off:?}"
        );
        std::env::remove_var("JEIKCODE_REQUEST_USER_INPUT");
    }

    /// `memory` is registered when `JEIKCODE_MEMORY_TOOL` is unset, and absent when
    #[cfg(feature = "memory")]
    #[test]
    fn memory_tool_not_mounted() {
        let mut reg = ToolRegistry::new();
        register_coding_tools_with_vision(&mut reg, false);
        assert!(
            reg.mount(&["memory"]).defs().is_empty(),
            "memory tool should not be mounted"
        );
    }

    #[cfg(feature = "memory")]
    #[test]
    fn coding_tool_names_excludes_memory() {
        assert!(!coding_tool_names().contains(&"memory"));
    }

    /// Regression: the tool must reach `MountedTools::defs()` (the API tools array) by
    /// default — not merely be registered. Previously `request_user_input` was registered
    /// but absent from `coding_tool_names()`, so `mount()` never selected it and the model
    /// never saw it.
    #[test]
    #[serial_test::serial(request_user_input_env)]
    fn request_user_input_default_on_reaches_mounted_defs() {
        std::env::remove_var("JEIKCODE_REQUEST_USER_INPUT");
        let mut reg = ToolRegistry::new();
        register_coding_tools(&mut reg);
        let mounted = reg.mount(coding_tool_names());
        let has = mounted
            .defs()
            .iter()
            .any(|d| d.name == "request_user_input");
        assert!(
            has,
            "default-on request_user_input must be MOUNTED and present in API defs() when unset"
        );
    }

    #[test]
    #[serial_test::serial(request_user_input_env)]
    fn request_user_input_absent_from_defs_when_opt_out() {
        std::env::set_var("JEIKCODE_REQUEST_USER_INPUT", "0");
        let mut reg = ToolRegistry::new();
        register_coding_tools(&mut reg);
        let mounted = reg.mount(coding_tool_names());
        std::env::remove_var("JEIKCODE_REQUEST_USER_INPUT");
        assert!(
            !mounted
                .defs()
                .iter()
                .any(|d| d.name == "request_user_input"),
            "opt-out (JEIKCODE_REQUEST_USER_INPUT=0) must not mount request_user_input"
        );
    }

    #[test]
    fn parse_execution_priority_handles_ints_strings_clamping_and_invalid() {
        assert_eq!(parse_execution_priority("{}"), 0);
        assert_eq!(parse_execution_priority("not json"), 0);
        assert_eq!(parse_execution_priority(r#"{"priority":10}"#), 10);
        assert_eq!(parse_execution_priority(r#"{"priority":-5}"#), 0);
        assert_eq!(parse_execution_priority(r#"{"priority":" 42 "}"#), 42);
        assert_eq!(parse_execution_priority(r#"{"priority":"-7"}"#), 0);
        assert_eq!(
            parse_execution_priority(&format!(r#"{{"priority":{}}}"#, i64::from(i32::MAX) + 99)),
            i32::MAX
        );
        assert_eq!(
            parse_execution_priority(&format!(r#"{{"priority":{}}}"#, i64::from(i32::MIN) - 99)),
            0
        );
        assert_eq!(parse_execution_priority(r#"{"priority":true}"#), 0);
        assert_eq!(parse_execution_priority(r#"{"priority":"abc"}"#), 0);
        assert_eq!(parse_execution_priority(r#"{"priority":1.5}"#), 0);
    }

    #[test]
    fn parse_require_prior_success_handles_bools_strings_and_invalid() {
        assert!(!parse_require_prior_success("{}"));
        assert!(!parse_require_prior_success("not json"));
        assert!(parse_require_prior_success(
            r#"{"require_prior_success":true}"#
        ));
        assert!(!parse_require_prior_success(
            r#"{"require_prior_success":false}"#
        ));
        assert!(parse_require_prior_success(
            r#"{"require_prior_success":"true"}"#
        ));
        assert!(parse_require_prior_success(
            r#"{"require_prior_success":" TRUE "}"#
        ));
        assert!(!parse_require_prior_success(
            r#"{"require_prior_success":"false"}"#
        ));
        assert!(!parse_require_prior_success(
            r#"{"require_prior_success":"invalid"}"#
        ));
        assert!(!parse_require_prior_success(
            r#"{"require_prior_success":1}"#
        ));
    }

    #[test]
    fn phase0_tool_priority_and_gate_schema_contract() {
        let mut reg = ToolRegistry::new();
        register_coding_tools(&mut reg);
        #[cfg(feature = "codeintel")]
        crate::codeintel::register_codeintel_tools(&mut reg);
        #[cfg(feature = "web")]
        reg.register(Arc::new(WebFetchTool));

        #[allow(unused_mut)]
        let mut names = vec![
            "edit",
            "write",
            "todo_write",
            "read",
            "grep",
            "glob",
            "run_command",
        ];
        #[cfg(feature = "codeintel")]
        names.push("code_explore");
        #[cfg(feature = "web")]
        names.push("web_fetch");
        let mounted = reg.mount(&names);

        let gated_tools = ["edit", "write"];
        for name in gated_tools {
            let tool = mounted
                .get(name)
                .unwrap_or_else(|| panic!("{name} missing"));
            let schema = tool.parameters_schema();
            let props = &schema["properties"];
            assert_eq!(props["priority"]["type"], "integer", "{name} priority type");
            assert_eq!(
                props["priority"]["minimum"], 0,
                "{name} priority minimum must be 0"
            );
            assert_eq!(props["priority"]["default"], 0, "{name} priority default");
            assert_eq!(
                props["require_prior_success"]["type"], "boolean",
                "{name} must expose require_prior_success"
            );
            assert!(
                !tool.is_terminal_wave("{}"),
                "{name} must not be terminal wave"
            );
        }

        // Wave priority without cross-wave gating: todo_write.
        let todo = mounted
            .get("todo_write")
            .unwrap_or_else(|| panic!("todo_write missing"));
        let todo_schema = todo.parameters_schema();
        let todo_props = &todo_schema["properties"];
        assert_eq!(todo_props["priority"]["type"], "integer");
        assert_eq!(todo_props["priority"]["minimum"], 0);
        assert_eq!(todo_props["priority"]["default"], 0);
        assert!(
            todo_props.get("require_prior_success").is_none(),
            "todo_write must NOT expose require_prior_success"
        );
        assert!(!todo.is_terminal_wave("{}"));

        // Read-only / exploration tools never expose scheduling params: they stay on the
        // default unsupported priority (-1), which the kernel normalizes to the lowest
        // non-terminal wave and runs concurrently within that wave.
        #[allow(unused_mut)]
        let mut readonly_tools = vec!["read", "grep", "glob"];
        #[cfg(feature = "codeintel")]
        readonly_tools.push("code_explore");
        #[cfg(feature = "web")]
        readonly_tools.push("web_fetch");
        for name in readonly_tools {
            let tool = mounted
                .get(name)
                .unwrap_or_else(|| panic!("{name} missing"));
            let schema = tool.parameters_schema();
            let props = &schema["properties"];
            assert!(
                props.get("priority").is_none(),
                "{name} must NOT expose priority"
            );
            assert!(
                props.get("require_prior_success").is_none(),
                "{name} must NOT expose require_prior_success"
            );
            assert_eq!(
                tool.execution_priority(r#"{"priority":5}"#),
                -1,
                "{name} must stay on the default unsupported priority (-1)"
            );
            assert!(
                !tool.is_terminal_wave("{}"),
                "{name} must not be terminal wave"
            );
        }

        let bash = mounted.get("run_command").expect("run_command missing");
        let bash_schema = bash.parameters_schema();
        let bash_props = &bash_schema["properties"];
        assert!(bash_props.get("priority").is_none());
        assert!(bash_props.get("require_prior_success").is_none());
        assert!(bash.is_terminal_wave(r#"{"command":"echo ok"}"#));
        assert_eq!(
            bash.execution_priority(r#"{"command":"echo ok","priority":99}"#),
            -1
        );
        assert!(
            !bash.require_prior_success(r#"{"command":"echo ok","require_prior_success":true}"#)
        );
    }

    #[test]
    fn root_is_gitignored_supports_nested_gitignore_info_exclude_and_negation() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join(".git/info/exclude"), "local_only/\n").unwrap();
        std::fs::write(root.join(".gitignore"), "ignored_glob/\nblocked_parent/\n").unwrap();

        std::fs::create_dir_all(root.join("local_only")).unwrap();
        std::fs::create_dir_all(root.join("sub/nested_cache")).unwrap();
        std::fs::write(
            root.join("sub/.gitignore"),
            "nested_cache/\n!ignored_glob/\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("sub/ignored_glob")).unwrap();
        std::fs::create_dir_all(root.join("blocked_parent/keep")).unwrap();
        std::fs::write(root.join("blocked_parent/.gitignore"), "!keep/\n").unwrap();

        assert!(root_is_gitignored(&root.join("local_only"), root));
        assert!(root_is_gitignored(&root.join("sub/nested_cache"), root));
        assert!(
            !root_is_gitignored(&root.join("sub/ignored_glob"), root),
            "nested !negation must override non-parent root rule"
        );
        assert!(
            root_is_gitignored(&root.join("blocked_parent/keep"), root),
            "child .gitignore inside an ignored parent directory must not un-ignore it"
        );
    }

    #[test]
    fn root_is_gitignored_supports_linked_worktree_commondir_exclude() {
        let d = tempfile::tempdir().unwrap();
        let common_git = d.path().join("common_git");
        let worktree_git = common_git.join("worktrees/wt1");
        let wt = d.path().join("wt1");
        std::fs::create_dir_all(common_git.join("info")).unwrap();
        std::fs::create_dir_all(&worktree_git).unwrap();
        std::fs::create_dir_all(wt.join("wt_excluded")).unwrap();
        std::fs::write(common_git.join("info/exclude"), "wt_excluded/\n").unwrap();
        std::fs::write(worktree_git.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", worktree_git.display()),
        )
        .unwrap();

        assert!(root_is_gitignored(&wt.join("wt_excluded"), &wt));
    }

    #[test]
    fn search_visibility_hint_detects_nested_gitignore_and_info_exclude() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join(".git/info/exclude"), "excl_dir/\n").unwrap();
        std::fs::write(root.join(".gitignore"), "*.tmp\nblocked/\n").unwrap();

        std::fs::create_dir_all(root.join("excl_dir")).unwrap();
        std::fs::write(root.join("excl_dir/a.txt"), "NEEDLE_EXCL\n").unwrap();

        std::fs::create_dir_all(root.join("sub/cache")).unwrap();
        std::fs::write(root.join("sub/.gitignore"), "cache/\n!keep.tmp\n").unwrap();
        std::fs::write(root.join("sub/cache/b.txt"), "NEEDLE_NESTED\n").unwrap();
        std::fs::write(root.join("sub/keep.tmp"), "NEEDLE_UNIGNORED\n").unwrap();

        std::fs::create_dir_all(root.join("blocked")).unwrap();
        std::fs::write(root.join("blocked/.gitignore"), "!child.txt\n").unwrap();
        std::fs::write(root.join("blocked/child.txt"), "NEEDLE_BLOCKED\n").unwrap();

        let h_excl = search_visibility_hint(root, root, false, |p| {
            p.ends_with("excl_dir/a.txt") || p.ends_with(r"excl_dir\a.txt")
        });
        assert_eq!(h_excl.noise.len(), 1, "{:?}", h_excl.noise);
        assert!(
            h_excl
                .noise_source
                .as_ref()
                .is_some_and(|s| s.ends_with("exclude")),
            "{:?}",
            h_excl.noise_source
        );

        let h_nested = search_visibility_hint(root, root, false, |p| {
            p.ends_with("cache/b.txt") || p.ends_with(r"cache\b.txt")
        });
        assert_eq!(h_nested.noise.len(), 1, "{:?}", h_nested.noise);
        assert!(
            h_nested
                .noise_source
                .as_ref()
                .is_some_and(|s| s == &root.join("sub/.gitignore")),
            "{:?}",
            h_nested.noise_source
        );

        let h_keep = search_visibility_hint(root, root, false, |p| p.ends_with("keep.tmp"));
        assert!(
            h_keep.noise.is_empty(),
            "nested !keep.tmp must not be reported as ignored: {:?}",
            h_keep.noise
        );

        let h_blocked = search_visibility_hint(root, root, false, |p| p.ends_with("child.txt"));
        assert_eq!(
            h_blocked.noise.len(),
            1,
            "child .gitignore inside ignored parent dir must not un-ignore file: {:?}",
            h_blocked.noise
        );
    }

    #[tokio::test]
    async fn grep_and_glob_penetrate_explicit_nested_gitignore_and_info_exclude_dirs() {
        use jeikcode_kernel::tool::{ProgressSink, Tool, ToolContext};

        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join(".git/info/exclude"), "excl_dir/\n").unwrap();
        std::fs::create_dir_all(root.join("excl_dir")).unwrap();
        std::fs::write(root.join("excl_dir/a.txt"), "TOKEN_EXCL\n").unwrap();
        std::fs::create_dir_all(root.join("sub/cache")).unwrap();
        std::fs::write(root.join("sub/.gitignore"), "cache/\n").unwrap();
        std::fs::write(root.join("sub/cache/b.txt"), "TOKEN_NESTED\n").unwrap();

        let ctx = ToolContext {
            working_dir: root.to_path_buf(),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: ProgressSink::noop(),
            requester: None,
        };
        let grep_nested = GrepTool::new()
            .execute(r#"{"pattern":"TOKEN_NESTED","path":"sub/cache"}"#, &ctx)
            .await;
        assert!(
            grep_nested.content.contains("b.txt"),
            "explicit path into nested-gitignored dir must search: {}",
            grep_nested.content
        );
        let glob_excl = GlobTool::new()
            .execute(r#"{"pattern":"*.txt","path":"excl_dir"}"#, &ctx)
            .await;
        assert!(
            glob_excl.content.contains("a.txt"),
            "explicit path into info/exclude dir must list files: {}",
            glob_excl.content
        );
    }
}
