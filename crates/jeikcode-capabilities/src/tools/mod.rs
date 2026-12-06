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
use std::collections::HashSet;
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
pub mod bash_runtime;
pub mod bash_workspace_gate;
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
/// Network tools (`web_fetch` / `web_search`). Opt-in `web` feature (HTTP stack).
#[cfg(feature = "web")]
pub mod web_fetch;
#[cfg(feature = "web")]
pub mod web_search;
pub mod write;
pub mod write_approval;
pub mod write_state;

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
pub use bash_ctl::LongBashKeywordActionsTool;
pub use bash_log::{cleanup_session_logs, BackgroundLogWriter};
pub use bash_runtime::{bind_session_long_keywords, legacy_bash_runtime_state, BashRuntimeState};
pub use bash_workspace_gate::BashWorkspaceGate;
pub use edit::EditFileTool;
pub use glob::GlobTool;
pub use grep::GrepTool;
pub use jeikcode_config_guide::{JeikcodeConfigGuideTool, JeikcodeConfigTool};
pub use output_artifact::{
    adaptive_tool_output_budgets, artifact_id, AdaptiveToolOutputBudgets, ArtifactMiddleware,
    ArtifactStore, ARTIFACT_TRUNCATION_MARKER_PREFIX, BATCH_SOFT_BUDGET_BYTES,
    TERMINAL_THRESHOLD_BYTES, THRESHOLD_BYTES,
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
        "long_bash_keyword_actions",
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
    register_coding_tools_with_vision_and_bash_state(
        reg,
        vision,
        bash_runtime::legacy_bash_runtime_state(),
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
    reg.register(Arc::new(ReadFileTool::new(vision)));
    reg.register(Arc::new(WriteFileTool));
    reg.register(Arc::new(EditFileTool));
    reg.register(Arc::new(BashTool::with_runtime_state(Arc::clone(
        &bash_runtime,
    ))));
    reg.register(Arc::new(LongBashKeywordActionsTool::with_runtime_state(
        Arc::clone(&bash_runtime),
    )));
    reg.register(Arc::new(GrepTool::new()));
    reg.register(Arc::new(GlobTool));
    reg.register(Arc::new(JeikcodeConfigTool::new()));
    // Gate on JEIKCODE_TODO env var (0/false/off → skip; anything else or absent → register).
    // Mirrors jeikcode_core::config::todo_enabled_from_env but inlined here because
    // jeikcode-capabilities must NOT depend on jeikcode-core (layering constraint).
    let todo_env_off = std::env::var("JEIKCODE_TODO")
        .ok()
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off"
            )
        })
        .unwrap_or(false);
    if !todo_env_off {
        // Single `todo_write` tool: accepts the full-list plan shape AND the incremental
        // `{action}` shape (merged — was a separate `todo` tool). One tool = no plan-vs-patch
        // tool-choice confusion for the model; the reducer distinguishes by arg SHAPE.
        reg.register(Arc::new(TodoTool::new()));
    }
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

/// Directories that must never be descended into: VCS/agent metadata and
/// internal state. These are not a user-toggleable noise filter.
pub(crate) const HARD_SKIP_DIRS: &[&str] = &[".git", ".jeikcode", ".jeik", ".claude"];

/// 工作区内/外文件遍历硬顶（N5③）：防止超大目录树无界扫盘。
pub(crate) const MAX_WALK_ENTRIES_IN_WORKSPACE: usize = 100_000;
pub(crate) const MAX_WALK_ENTRIES_OUTSIDE: usize = 50_000;

/// 顺路敏感角标最多收集路径数（零额外 I/O，防布尔侧信道）。
const MAX_SKIPPED_SENSITIVE_COLLECT: usize = 5;

/// 单次遍历结果汇报（早停原因 + 顺路跳过的敏感路径列表）。
#[derive(Debug, Default, Clone)]
pub(crate) struct WalkReport {
    pub hit_entry_cap: bool,
    pub max_entries: usize,
    pub cancelled: bool,
    pub skipped_sensitive: Vec<PathBuf>,
}

/// 分层搜索超时（C6）：工作区内默认 20s，工作区外默认 10s；
/// 若用户在 `[tools.timeouts] search_secs` 显式覆盖为非默认值，则优先尊重用户配置。
pub(crate) fn effective_search_timeout_secs(root: &Path, working_dir: &Path) -> u64 {
    let configured = tool_timeouts().search_secs;
    let default_secs = jeikcode_config::config::ToolTimeoutsConfig::default().search_secs;
    if root.starts_with(working_dir) {
        configured
    } else if configured == default_secs {
        10
    } else {
        configured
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

/// 收集搜索根下最多 `max_items` 个一级子目录名（单次 `read_dir`，< 1ms），用于超时/触顶时指明下一跳落点；
/// 若有更多目录或目录内文件，克制提示模型改用 `read(path=..., offset=...)` 自行翻页浏览。
pub(crate) fn list_first_level_subdirs_suffix(root: &Path, max_items: usize) -> String {
    if !root.is_dir() || max_items == 0 {
        return String::new();
    }
    let mut dirs: Vec<String> = Vec::new();
    let mut has_files = false;
    if let Ok(rd) = std::fs::read_dir(root) {
        for ent in rd.flatten() {
            match ent.file_type() {
                Ok(t) if t.is_dir() => dirs.push(ent.file_name().to_string_lossy().into_owned()),
                Ok(_) => has_files = true,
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

/// 格式化顺路敏感角标（零额外 I/O 收集，无论是否命中非敏感文件均统一附 1 行）。
pub(crate) fn format_skipped_sensitive_badge(skipped: &[PathBuf], base: &Path) -> Option<String> {
    if skipped.is_empty() {
        return None;
    }
    let items: Vec<String> = skipped
        .iter()
        .take(MAX_SKIPPED_SENSITIVE_COLLECT)
        .map(|p| crate::pathnorm::to_display(p.strip_prefix(base).unwrap_or(p)))
        .collect();
    Some(format!(
        "[Skipped sensitive paths (not searched): {}]",
        items.join(", ")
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
    include_sensitive: bool,
    skipped_sensitive: Option<Arc<std::sync::Mutex<Vec<PathBuf>>>>,
    skipped_count: Option<Arc<std::sync::atomic::AtomicUsize>>,
) {
    builder.filter_entry(move |e| {
        // The root entry being searched (depth 0) must never be pruned by name,
        // even if the caller explicitly targeted a directory named e.g. "target" or "node_modules".
        if e.depth() == 0 {
            return true;
        }
        // The policy is rooted at the WORKSPACE, not the search subdirectory.
        // This is what makes `grep path=src` honor `<workspace>/.jeikcode/*`.
        let is_sensitive = !include_sensitive
            && (policy.as_ref().is_some_and(|p| p.is_sensitive(e.path()))
                || sensitive_path::path_is_sensitive(e.path()));
        if is_sensitive {
            // 顺路敏感角标：零额外 I/O，仅收集最多 5 个路径，绝不读敏感文件内容。
            if let (Some(buf), Some(cnt)) = (&skipped_sensitive, &skipped_count) {
                if cnt.load(std::sync::atomic::Ordering::Relaxed) < MAX_SKIPPED_SENSITIVE_COLLECT {
                    if let Ok(mut guard) = buf.lock() {
                        if guard.len() < MAX_SKIPPED_SENSITIVE_COLLECT
                            && !guard.iter().any(|p| p == e.path())
                        {
                            guard.push(e.path().to_path_buf());
                            cnt.store(guard.len(), std::sync::atomic::Ordering::Relaxed);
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

/// 检查 `root` 本身是否位于某个 `.gitignore` 规则所忽略的路径下（用于支持显式 `path="ignored_dir"` 自动穿透）。
fn root_is_gitignored(root: &Path, policy_root: &Path) -> bool {
    if !root.starts_with(policy_root) || root == policy_root {
        return false;
    }
    let gitignore_path = policy_root.join(".gitignore");
    if !gitignore_path.is_file() {
        return false;
    }
    let mut gb = ignore::gitignore::GitignoreBuilder::new(policy_root);
    if gb.add(&gitignore_path).is_some() {
        return false;
    }
    let Ok(matcher) = gb.build() else {
        return false;
    };
    let rel = root.strip_prefix(policy_root).unwrap_or(root);
    matcher
        .matched_path_or_any_parents(rel, root.is_dir())
        .is_ignore()
}

pub(crate) fn for_each_project_entry(
    root: &Path,
    policy_root: &Path,
    hidden: bool,
    include_ignored: bool,
    include_logs: bool,
    include_sensitive: bool,
    visit: impl FnMut(&ignore::DirEntry) -> bool,
) {
    let _ = for_each_project_entry_with_options(
        root,
        policy_root,
        hidden,
        include_ignored,
        include_logs,
        include_sensitive,
        None,
        visit,
    );
}

/// 三层搜索可见性遍历（F4 + F5 + N4 + N5③）：
/// 1. 隐私层不变：`.codegraphignore.graph` + `is_hard_sensitive_path` 永远拦截，并顺路零开销收集最多 5 个路径；
/// 2. 噪音层恢复 `.gitignore` + `.codegraphignore`；显式指向忽略目录（`path=".jeik"` / `path="logs"` / gitignored 目录）或 `include_ignored=true` 自动穿透；
/// 3. 工作区外严禁调用 `load_deep`（直接 `IgnorePolicy::load`，0 递归）；
/// 4. 贯通 `cancel` 取消令牌（每 128 步轮询）与 `MAX_WALK_ENTRIES` 硬上限（工作区内 100K / 工作区外 50K）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn for_each_project_entry_with_options(
    root: &Path,
    policy_root: &Path,
    hidden: bool,
    include_ignored: bool,
    include_logs: bool,
    include_sensitive: bool,
    cancel: Option<&tokio_util::sync::CancellationToken>,
    mut visit: impl FnMut(&ignore::DirEntry) -> bool,
) -> WalkReport {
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
        skipped_sensitive: Vec::new(),
    };
    let skipped_sensitive = Arc::new(std::sync::Mutex::new(Vec::<PathBuf>::new()));
    let skipped_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut seen = HashSet::<PathBuf>::new();
    let mut stopped = false;
    let mut total_visited = 0usize;

    let mut run = |mut builder: WalkBuilder,
                   scan_ignored: bool,
                   scan_logs: bool,
                   policy: Option<Arc<crate::ignore_policy::IgnorePolicy>>,
                   scan_sensitive: bool| {
        if stopped {
            return;
        }
        apply_skip_dirs(
            &mut builder,
            scan_ignored,
            scan_logs,
            policy,
            scan_sensitive,
            Some(Arc::clone(&skipped_sensitive)),
            Some(Arc::clone(&skipped_count)),
        );
        let mut loop_count = 0usize;
        for entry in builder.build().flatten() {
            if !seen.insert(entry.path().to_path_buf()) {
                continue;
            }
            total_visited += 1;
            if total_visited > max_entries {
                report.hit_entry_cap = true;
                stopped = true;
                return;
            }
            loop_count += 1;
            if loop_count >= 128 {
                loop_count = 0;
                if cancel.is_some_and(|c| c.is_cancelled()) {
                    report.cancelled = true;
                    stopped = true;
                    return;
                }
                std::thread::yield_now();
            }
            if !visit(&entry) {
                stopped = true;
                return;
            }
        }
    };

    let in_store = path_in_upload_store(root);
    if in_store {
        run(gitignore_off_walk(root), true, true, None, true);
        return report;
    }

    // F4 修复：仅当搜索根位于工作区内时调用带限时的 `load_deep_with_cancel`，
    // 工作区外一律走轻量 `IgnorePolicy::load`（0 递归，彻底消除 `C:\Users` 100s+ 卡死）。
    let policy = if in_workspace {
        Arc::new(crate::ignore_policy::IgnorePolicy::load_deep_with_cancel(
            policy_root,
            cancel,
        ))
    } else {
        Arc::new(crate::ignore_policy::IgnorePolicy::load(root))
    };
    if cancel.is_some_and(|c| c.is_cancelled()) {
        report.cancelled = true;
        return report;
    }

    // 显式指向忽略目录（`target` / `logs` / `.jeik` / `.gitignore` 规则命中的目录等）时自动穿透噪音层，
    // 隐私敏感层仍受独立门禁保护。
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
    run(
        main,
        allow_noise,
        include_logs,
        Some(policy),
        include_sensitive,
    );

    if let Ok(guard) = skipped_sensitive.lock() {
        report.skipped_sensitive = guard.clone();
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
    apply_skip_dirs(&mut builder, true, true, None, true, None, None);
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
    /// Files hidden by the user-toggleable `.codegraphignore` noise list.
    pub noise: Vec<PathBuf>,
    /// Source file that produced the highest-precedence noise decision.
    pub noise_source: Option<PathBuf>,
    /// Log files hidden by the grep default log policy. `include_logs` opens them.
    pub logs: Vec<PathBuf>,
    /// Credential files hidden by the sensitive list. They are available only
    /// through the approval-gated `include_sensitive` switch (or explicit `read`).
    pub sensitive: Vec<PathBuf>,
    /// Source file that produced the highest-precedence sensitive decision.
    pub sensitive_source: Option<PathBuf>,
}

/// Collect a few files under `root` that the current search filters hide.
/// Bounded (400 ms, at most five examples per bucket) because it only runs on a
/// zero-match response.
pub(crate) fn search_visibility_hint(
    root: &Path,
    policy_root: &Path,
    include_sensitive: bool,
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
    // N4③：零命中提示同时检查 `.gitignore` 规则隐藏的文件，引导 `include_ignored=true`。
    let gitignore_matcher = {
        let base = if in_workspace { policy_root } else { root };
        let gi_file = base.join(".gitignore");
        if gi_file.is_file() {
            let mut gb = ignore::gitignore::GitignoreBuilder::new(base);
            if gb.add(&gi_file).is_none() {
                gb.build().ok().map(|m| (base.to_path_buf(), gi_file, m))
            } else {
                None
            }
        } else {
            None
        }
    };

    let deadline = Instant::now() + Duration::from_millis(400);
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .git_ignore(false)
        .git_global(false)
        .git_exclude(false)
        .ignore(false);
    // Scan everything non-hard so ignored/sensitive candidates are discoverable.
    apply_skip_dirs(&mut builder, true, true, None, true, None, None);

    for entry in builder.build().flatten() {
        if Instant::now() >= deadline {
            break;
        }
        if hint.noise.len() >= 5 && hint.logs.len() >= 5 && hint.sensitive.len() >= 5 {
            break;
        }
        let path = entry.path();
        if path == root && meta.is_dir() {
            continue;
        }
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let is_sensitive = !include_sensitive
            && (policy.is_sensitive(path) || sensitive_path::path_is_sensitive(path));
        if is_sensitive {
            if hint.sensitive.len() < 5 {
                if hint.sensitive_source.is_none() {
                    hint.sensitive_source = policy
                        .explain(path, crate::ignore_policy::VisibilityProfile::Search)
                        .map(|(_, source)| source);
                }
                hint.sensitive.push(path.to_path_buf());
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
        let gitignored = gitignore_matcher.as_ref().is_some_and(|(base, _, m)| {
            let rel = path.strip_prefix(base).unwrap_or(path);
            m.matched_path_or_any_parents(rel, false).is_ignore()
        });
        if (policy.is_noise_ignored(path) || gitignored)
            && hint.noise.len() < 5
            && matches_noise(path)
        {
            if hint.noise_source.is_none() {
                hint.noise_source = if policy.is_noise_ignored(path) {
                    policy
                        .explain(path, crate::ignore_policy::VisibilityProfile::Search)
                        .map(|(_, source)| source)
                } else {
                    gitignore_matcher.as_ref().map(|(_, f, _)| f.clone())
                };
            }
            hint.noise.push(path.to_path_buf());
        }
    }
    hint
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
    }
}
/// A failed tool result (`is_error: true`) — surfaced to the model so it can recover.
pub(crate) fn err(content: impl Into<String>) -> ToolResult {
    ToolResult {
        call_id: String::new(),
        content: content.into(),
        is_error: true,
        images: vec![],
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
        "long_bash_keyword_actions",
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
    #[serial_test::serial(legacy_bash_runtime)]
    async fn legacy_registrar_shares_the_legacy_bash_runtime_state() {
        use jeikcode_kernel::tool::{ProgressSink, ToolContext};

        let keyword = "legacy-registrar-runtime-probe";
        bash_runtime::legacy_bash_runtime_state().set_live_long_keywords(vec![keyword.into()]);

        let mut reg = ToolRegistry::new();
        register_coding_tools_with_vision(&mut reg, false);
        let mounted = reg.mount(&["long_bash_keyword_actions"]);
        let tool = mounted.get("long_bash_keyword_actions").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext {
            working_dir: dir.path().to_path_buf(),
            cancel: Default::default(),
            progress: ProgressSink::noop(),
            requester: None,
        };
        let result = tool
            .execute(
                &serde_json::json!({
                    "action": "delete",
                    "keyword": keyword,
                    "global": false
                })
                .to_string(),
                &ctx,
            )
            .await;

        assert!(!result.is_error, "{}", result.content);
        assert!(
            !bash_runtime::legacy_bash_runtime_state()
                .session_long_keywords()
                .iter()
                .any(|value| value == keyword),
            "legacy control tool and legacy free APIs must share one runtime state"
        );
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
}
