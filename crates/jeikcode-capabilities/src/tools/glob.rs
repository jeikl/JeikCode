//! `glob` — find files by glob pattern under a base directory, gitignore + codegraphignore-aware.
//! Respects `.gitignore` and `.codegraphignore` / `.codegraignore` noise rules by default;
//! `include_ignored=true` bypasses build/cache/dependency layers. Log paths are included
//! by default for discovery. Sensitive paths from `.codegraphignore.graph` and hard
//! credential baselines are unconditionally excluded (reported only as a path-free
//! lower-bound count + rule source); explicit `read` goes through `SensitivePathGate`.
//! Read-only ⇒ always `Safe`.
//! Standard ripgrep / grok-build glob semantics:
//! - Patterns without `/` (e.g. `*.sh`, `*release*`) match against filename and recursively penetrate subdirectories.
//! - Patterns with `/` (e.g. `scripts/*.sh`, `**/*.rs`) match against the relative path.
//! - A leading `./` is stripped, so `./*.rs` is the same pattern as `*.rs`.
//! Results are sorted by modification time, capped at 100 by default (raise `limit`).

use super::{
    check_hard_skip_pattern_conflict, effective_search_timeout_secs, err,
    for_each_project_entry_parallel, for_each_upload_store_entry, format_search_timeout_hint,
    format_skipped_sensitive_badge, format_zero_match_dir_disclosure, is_absolute_path,
    is_os_mega_root, list_first_level_subdirs_suffix, mega_root_downgrade_listing, not_found_hint,
    ok, path_in_upload_store, resolve_path, ScanCompleteness, WalkReport,
};
use crate::tool_feedback::{format_path_not_found, parse_tool_args};
use async_trait::async_trait;
use globset::GlobBuilder;
use jeikcode_kernel::tool::{Tool, ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DEFAULT_MAX_RESULTS: usize = 100;
const MAX_RESULTS_CAP: usize = 2000;

pub struct GlobTool {
    context_window: Arc<AtomicU32>,
}

impl Default for GlobTool {
    fn default() -> Self {
        Self::new()
    }
}

impl GlobTool {
    pub fn new() -> Self {
        Self {
            context_window: Arc::new(AtomicU32::new(0)),
        }
    }

    /// 绑定固定模型上下文窗口，动态计算 glob 输出字节上限。
    pub fn with_context_window(self, context_window: u32) -> Self {
        self.context_window.store(context_window, Ordering::Release);
        self
    }

    /// 绑定由 runtime 共享的模型上下文窗口，热切换模型即时生效。
    pub fn with_shared_context_window(mut self, context_window: Arc<AtomicU32>) -> Self {
        self.context_window = context_window;
        self
    }

    fn effective_output_bytes(&self) -> usize {
        crate::tools::output_artifact::adaptive_tool_output_budgets(
            self.context_window.load(Ordering::Acquire),
        )
        .glob_bytes
    }
}

#[derive(Deserialize)]
struct Args {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default, deserialize_with = "super::read::lenient_usize")]
    limit: Option<usize>,
    /// Default false = case-insensitive (Windows-friendly). Set true to match literally.
    #[serde(default)]
    case_sensitive: bool,
    /// Default false = files only. Set true to also return matching directories.
    #[serde(default)]
    include_dirs: bool,
    /// Bypass `.gitignore` / `.codegraphignore` / `.codegraignore` build/cache/dependency noise.
    #[serde(
        default,
        alias = "no_ignore",
        alias = "show_filtered",
        alias = "include_filtered"
    )]
    include_ignored: bool,
}

#[async_trait]
impl Tool for GlobTool {
    fn name(&self) -> &str {
        "glob"
    }
    fn description(&self) -> &str {
        "Find files matching a glob pattern; respects .gitignore/.codegraphignore and skips sensitive paths."
    }
    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": { "type": "string", "description": "Glob pattern (e.g. 'src/**/*.toml')." },
                "path": { "type": "string", "default": ".", "description": "Base directory (default '.', must be a directory)." },
                "limit": { "type": "integer", "default": 100, "description": "Maximum number of paths to return (default 100)." },
                "include_ignored": {
                    "type": "boolean",
                    "default": false,
                    "description": "Include non-sensitive paths filtered by ignore files."
                },
                "priority": super::priority_schema_property()
            },
            "required": ["pattern"]
        })
    }
    fn execution_priority(&self, args: &str) -> i32 {
        super::parse_execution_priority(args)
    }
    /// No side effects — a pure read. Makes it `parallel_safe` (concurrent
    /// execution) and allowed in plan mode.
    fn read_only_hint(&self) -> bool {
        true
    }
    // read-only → risk() defaults to Safe.
    async fn execute(&self, args: &str, ctx: &ToolContext) -> ToolResult {
        let a: Args = match parse_tool_args("glob", args, r#"{"pattern":"<glob>","path":"<dir>"}"#)
        {
            Ok(a) => a,
            Err(e) => return e.into_tool_result(),
        };
        // Models routinely paste an absolute path straight into `pattern` (e.g.
        // `G:/VR2024/keystore/*`) with no `path` base. Without honoring that, the walk
        // would run in the working dir and silently match nothing — making an existing
        // file look like it "does not exist". An absolute prefix in the pattern wins
        // over `path`; otherwise fall back to `path` (default: the working dir).
        let display_base = a.path.clone().unwrap_or_else(|| ".".to_string());
        let bare_directory = is_bare_directory_pattern(&a.pattern);
        let absolute_split = split_absolute_base(&a.pattern);
        let had_absolute = absolute_split.is_some();
        let (base, match_pattern) = match absolute_split {
            Some((dir, rest)) => (dir, rest),
            None => {
                let raw = a.path.clone().unwrap_or_else(|| ".".to_string());
                (resolve_path(&raw, &ctx.working_dir), a.pattern.clone())
            }
        };
        match tokio::fs::metadata(&base).await {
            Ok(m) if m.is_dir() => {}
            Ok(_) => {
                return err(format!(
                    "glob: `path` must be a directory, but '{display_base}' is a file (resolved to {}). Use the parent directory as `path` and put the filename in `pattern` (e.g. {{\"pattern\":\"*.rs\",\"path\":\"src\"}}).",
                    crate::pathnorm::to_display(&base)
                ));
            }
            Err(_) => {
                let hint = not_found_hint(&base, &ctx.working_dir).await;
                return err(format!(
                    "{}{hint}",
                    format_path_not_found("glob", &display_base, &base, &ctx.working_dir)
                ));
            }
        }

        // Normalize Windows backslashes so GlobBuilder doesn't treat `\` as an escape character.
        // Models often prefix a pattern with `./`; the walked relative path never has that prefix.
        let normalized = normalize_match_pattern(&match_pattern);
        // A bare directory path (e.g. `src/`, `/abs/dir/`) lists that directory's direct
        // children. The absolute form was already reduced to `*` by split_absolute_base;
        // the relative form still ends in `/` and needs its trailing `*`.
        let normalized_pattern = if bare_directory && !had_absolute && normalized != "*" {
            format!("{}/*", normalized.trim_end_matches('/'))
        } else {
            normalized
        };
        let has_separator = normalized_pattern.contains('/');
        // A trailing separator on a glob (`*/`, `src/*/`) restricts it to directories;
        // the walker appends `/` to directory candidates while matching.
        let dir_only = normalized_pattern.ends_with('/');
        let fixed_max_depth = if bare_directory && !has_separator {
            // The bare absolute directory (or `.`/`./`) form lists the base's direct children.
            Some(1)
        } else {
            glob_fixed_max_depth(&normalized_pattern)
        };

        // 防线 2（N5②）：HARD_SKIP_DIRS 冲突 0ms 快纠偏（如 pattern 含 `.jeikcode/` 而 path 非该目录）。
        if let Some(redirect) = check_hard_skip_pattern_conflict(&normalized_pattern, &base, "glob")
        {
            return ok(redirect);
        }

        // 防线 3（N5①④）：OS 巨型根无界深递归 1ms 软降级，返回第 1 层子目录清单（最多 30 条）。
        let unbounded_recursive = !has_separator || normalized_pattern.contains("**");
        if unbounded_recursive && is_os_mega_root(&base, &ctx.working_dir) {
            return ok(mega_root_downgrade_listing(&base, "glob", &a.pattern));
        }

        let matcher = match GlobBuilder::new(&normalized_pattern)
            .literal_separator(true)
            .case_insensitive(!a.case_sensitive)
            .build()
        {
            Ok(g) => g.compile_matcher(),
            Err(e) => return err(format!("glob: invalid pattern '{}': {e}", a.pattern)),
        };

        let wd = ctx.working_dir.clone();
        let hint_wd = wd.clone();
        let badge_wd = wd.clone();
        let base2 = base.clone();
        let hint_base = base.clone();
        let hint_matcher = matcher.clone();
        let hint_has_separator = has_separator;
        let pattern = a.pattern.clone();
        let include_dirs = a.include_dirs;
        let include_ignored = a.include_ignored;
        let case_sensitive = a.case_sensitive;
        let match_pattern_clone = match_pattern.clone();
        let search_secs = effective_search_timeout_secs(&base, &ctx.working_dir);
        let cancel = ctx.cancel.clone();
        let res = tokio::task::spawn_blocking(move || {
            let deadline = Instant::now() + Duration::from_secs(search_secs);
            let (mut hits, mut timed_out, mut walk_report) = run_glob_walk(
                &base2,
                &wd,
                &matcher,
                has_separator,
                fixed_max_depth,
                include_dirs,
                dir_only,
                include_ignored,
                deadline,
                Some(&cancel),
            );

            // 零额外交互静默自愈：若首轮搜索 0 匹配且检测到反斜杠转义通配符/标点（例如 `\*.rs`、`foo\.rs` 等），
            // 剥离防卫性转义后重新构建 matcher 重试一次，救活大模型常见模式
            if hits.is_empty()
                && !timed_out
                && !walk_report.cancelled
                && has_escaped_glob_metachars(&match_pattern_clone)
                && Instant::now() < deadline
            {
                let unescaped = strip_glob_metachar_escapes(&match_pattern_clone);
                if unescaped != match_pattern_clone {
                    let norm = normalize_match_pattern(&unescaped);
                    let has_sep = norm.contains('/');
                    let retry_dir_only = norm.ends_with('/');
                    let retry_max_depth = glob_fixed_max_depth(&norm);
                    if let Ok(g) = GlobBuilder::new(&norm)
                        .literal_separator(true)
                        .case_insensitive(!case_sensitive)
                        .build()
                    {
                        let retry_matcher = g.compile_matcher();
                        let (retry_hits, retry_timed_out, retry_report) = run_glob_walk(
                            &base2,
                            &wd,
                            &retry_matcher,
                            has_sep,
                            retry_max_depth,
                            include_dirs,
                            retry_dir_only,
                            include_ignored,
                            deadline,
                            Some(&cancel),
                        );
                        if !retry_hits.is_empty() {
                            hits = retry_hits;
                            timed_out = retry_timed_out;
                            walk_report = retry_report;
                        }
                    }
                }
            }

            // N4②：主遍历 0 命中时兜底扫描 `<base>/.jeikcode_store`（显式指向或零命中才触达）。
            if hits.is_empty()
                && !timed_out
                && !walk_report.cancelled
                && !path_in_upload_store(&base2)
                && Instant::now() < deadline
            {
                for_each_upload_store_entry(&base2, Some(&cancel), |entry| {
                    if Instant::now() >= deadline {
                        timed_out = true;
                        return false;
                    }
                    let path = entry.path();
                    let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
                    if !is_file && !(include_dirs && is_dir) {
                        return true;
                    }
                    let rel = path.strip_prefix(&base2).unwrap_or(path);
                    let matched = matches_glob_entry(
                        &matcher,
                        rel,
                        entry.file_name(),
                        has_separator,
                        dir_only,
                        is_dir,
                    );
                    if matched {
                        let mut shown =
                            crate::pathnorm::to_display(path.strip_prefix(&wd).unwrap_or(path));
                        if is_dir && !shown.ends_with('/') {
                            shown.push('/');
                        }
                        let mtime = entry
                            .metadata()
                            .ok()
                            .and_then(|m| m.modified().ok())
                            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                        hits.push((shown, mtime));
                    }
                    true
                });
            }

            // Sort by modification time descending (most recently modified first)
            hits.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let file_paths: Vec<String> = hits.into_iter().map(|(shown, _)| shown).collect();
            // 仅完整零命中运行 400ms 有界提示（不完整扫描禁止明细枚举）。
            let hint = (file_paths.is_empty()
                && !timed_out
                && !walk_report.cancelled
                && !walk_report.hit_entry_cap)
                .then(|| {
                    super::search_visibility_hint(&base2, &wd, true, |path| {
                        if hint_has_separator {
                            let rel = path.strip_prefix(&base2).unwrap_or(path);
                            hint_matcher.is_match(rel)
                        } else {
                            hint_matcher.is_match(path.file_name().unwrap_or_default())
                        }
                    })
                });
            (file_paths, timed_out, walk_report, hint)
        })
        .await;

        match res {
            Ok((hits, timed_out, walk_report, hint)) if hits.is_empty() => {
                let noun = if include_dirs { "paths" } else { "files" };
                let completeness =
                    ScanCompleteness::from_walk(timed_out, search_secs, &walk_report, None);
                let msg = match completeness {
                    ScanCompleteness::Cancelled => format!(
                        "Search cancelled (0 {noun} matched for \"{pattern}\" in {display_base}; partial scan, remainder unscanned).\n\
                         Next: re-run with a narrower `path`/`pattern`."
                    ),
                    ScanCompleteness::TimedOut { secs } => {
                        let mut s = format!(
                            "No {noun} matched in a partial scan for \"{pattern}\" in {display_base} \u{2014} timed out after {secs}s (remainder unscanned). Absence is NOT established."
                        );
                        if let Some(dir_note) = format_zero_match_dir_disclosure(
                            &hint_base,
                            &display_base,
                            &hint_wd,
                            a.include_ignored,
                            true,
                            false,
                        ) {
                            s.push('\n');
                            s.push_str(&dir_note);
                        }
                        if let Some(badge) = format_skipped_sensitive_badge(
                            walk_report.skipped_sensitive_total,
                            None,
                            &badge_wd,
                            false,
                        ) {
                            s.push('\n');
                            s.push_str(&badge);
                        }
                        let disable = if a.include_ignored {
                            ", set include_ignored=false"
                        } else {
                            ""
                        };
                        s.push('\n');
                        s.push_str(&format_search_timeout_hint(
                            &hint_base,
                            &hint_wd,
                            secs,
                            "`path`/`pattern`",
                            disable,
                            a.include_ignored,
                        ));
                        s
                    }
                    ScanCompleteness::WalkCap { max_entries } => {
                        let mut s = format!(
                            "No {noun} matched in a partial scan for \"{pattern}\" in {display_base} \u{2014} walk entry cap reached ({max_entries} entries, remainder unscanned). Absence is NOT established."
                        );
                        if let Some(dir_note) = format_zero_match_dir_disclosure(
                            &hint_base,
                            &display_base,
                            &hint_wd,
                            a.include_ignored,
                            true,
                            false,
                        ) {
                            s.push('\n');
                            s.push_str(&dir_note);
                        }
                        if let Some(badge) = format_skipped_sensitive_badge(
                            walk_report.skipped_sensitive_total,
                            None,
                            &badge_wd,
                            false,
                        ) {
                            s.push('\n');
                            s.push_str(&badge);
                        }
                        let subdirs = list_first_level_subdirs_suffix(&hint_base, 15);
                        s.push_str(&format!(
                            "\n[Walk cap reached ({max_entries} entries); narrow `path` or `pattern`.{subdirs}]"
                        ));
                        s
                    }
                    ScanCompleteness::Complete | ScanCompleteness::MaxResultsCap { .. } => {
                        let mut s = format!(
                            "No {noun} matching \"{pattern}\" in {display_base} (scan complete)."
                        );
                        // ③ S1 三档克制目录/忽略披露（< 1ms，绝不泄露敏感目录/文件名）
                        if let Some(dir_note) = format_zero_match_dir_disclosure(
                            &hint_base,
                            &display_base,
                            &hint_wd,
                            a.include_ignored,
                            true,
                            true,
                        ) {
                            s.push('\n');
                            s.push_str(&dir_note);
                        }
                        // ④ 排除披露：敏感仅下限计数 + 规则来源（零路径）；忽略最多 3 示例。
                        let hint = hint.unwrap_or_default();
                        let examples = |paths: &[std::path::PathBuf]| {
                            let shown: Vec<String> = paths
                                .iter()
                                .take(3)
                                .map(|p| crate::pathnorm::to_display(p))
                                .collect();
                            if paths.len() > 3 {
                                format!("{} (+{} more)", shown.join(", "), paths.len() - 3)
                            } else {
                                shown.join(", ")
                            }
                        };
                        let rule = |p: &Option<std::path::PathBuf>| {
                            p.as_ref()
                                .map(|p| format!(" Rule: {}.", crate::pathnorm::to_display(p)))
                                .unwrap_or_default()
                        };
                        let sens_total =
                            walk_report.skipped_sensitive_total.max(hint.sensitive_count);
                        let sens_source = hint
                            .sensitive_source
                            .as_deref()
                            .or(walk_report.skipped_sensitive_source.as_deref());
                        if let Some(badge) = format_skipped_sensitive_badge(
                            sens_total,
                            sens_source,
                            &badge_wd,
                            true,
                        ) {
                            s.push('\n');
                            s.push_str(&badge);
                        }
                        if !a.include_ignored && !hint.noise.is_empty() {
                            s.push_str(&format!(
                                "\n[Search ignore hint: {} file(s) under this path are excluded by `.gitignore` / `.codegraphignore` (e.g. {}).{} If the target is one of them, retry with include_ignored=true.]",
                                hint.noise.len(),
                                examples(&hint.noise),
                                rule(&hint.noise_source)
                            ));
                        }
                        if dir_only {
                            s.push_str(&format!(
                                "\n[Pattern ends with '/' (directory-only), but glob returns files; use read(path=\"{display_base}\", offset=1) to inspect directory entries.]"
                            ));
                        }
                        s
                    }
                };
                ok(msg)
            }
            Ok((mut hits, timed_out, walk_report, _)) => {
                let cap = a
                    .limit
                    .unwrap_or(DEFAULT_MAX_RESULTS)
                    .clamp(1, MAX_RESULTS_CAP);
                let total = hits.len();
                if total > cap {
                    hits.truncate(cap);
                }
                // 动态窗口字节上限保护（随模型窗口缩放，上限 50 KiB）
                let max_output_bytes = self.effective_output_bytes();
                let mut shown_lines: Vec<String> = Vec::with_capacity(hits.len());
                let mut byte_len = 0usize;
                let mut byte_capped = false;
                for line in hits {
                    if !shown_lines.is_empty()
                        && byte_len + line.len() + 1 > max_output_bytes.saturating_sub(512)
                    {
                        byte_capped = true;
                        break;
                    }
                    byte_len += line.len() + 1;
                    shown_lines.push(line);
                }
                let effective_cap = if byte_capped { shown_lines.len() } else { cap };
                let truncated_by_limit = (total > effective_cap).then_some(effective_cap);
                let completeness = ScanCompleteness::from_walk(
                    timed_out,
                    search_secs,
                    &walk_report,
                    truncated_by_limit,
                );
                let noun = if include_dirs { "paths" } else { "files" };
                // ① 状态行 + ② 结果主体
                let mut out = match completeness {
                    ScanCompleteness::Cancelled => format!(
                        "Search cancelled ({total} {noun} matched before cancel; partial results, remainder unscanned):\n{}",
                        shown_lines.join("\n")
                    ),
                    ScanCompleteness::TimedOut { secs } => format!(
                        "{total} {noun} found in a partial scan before {secs}s timeout (remainder unscanned; sorted by modification time, most recent first):\n{}",
                        shown_lines.join("\n")
                    ),
                    ScanCompleteness::WalkCap { max_entries } => format!(
                        "{total} {noun} found in a partial scan (walk entry cap reached at {max_entries} entries, remainder unscanned; sorted by modification time, most recent first):\n{}",
                        shown_lines.join("\n")
                    ),
                    ScanCompleteness::Complete | ScanCompleteness::MaxResultsCap { .. } => format!(
                        "{total} {noun} found (sorted by modification time, most recent first):\n{}",
                        shown_lines.join("\n")
                    ),
                };
                // ④ 排除披露（先于 ⑤ 下一步，且零路径泄露）
                if let Some(badge) = format_skipped_sensitive_badge(
                    walk_report.skipped_sensitive_total,
                    walk_report.skipped_sensitive_source.as_deref(),
                    &badge_wd,
                    completeness.is_complete(),
                ) {
                    out.push('\n');
                    out.push_str(&badge);
                }
                // ⑤ 下一步 / 溢出 / 截断提示（永远在末尾）
                let hint = glob_overflow_hint(
                    total,
                    effective_cap,
                    timed_out,
                    a.include_ignored,
                    &a.pattern,
                    search_secs,
                    &hint_base,
                    &hint_wd,
                );
                if !hint.is_empty() {
                    out.push('\n');
                    out.push_str(&hint);
                }
                if walk_report.hit_entry_cap {
                    let subdirs = list_first_level_subdirs_suffix(&hint_base, 15);
                    out.push_str(&format!(
                        "\n[Walk cap reached ({} entries); narrow `path` or `pattern` for complete results.{subdirs}]",
                        walk_report.max_entries
                    ));
                }
                if walk_report.cancelled {
                    out.push_str("\nNext: re-run with a narrower `path`/`pattern`.");
                }
                ok(out)
            }
            Err(_) => err("glob: search task failed".to_string()),
        }
    }
}

/// Shape-aware guidance when the path list fills the display window.
fn glob_overflow_hint(
    total: usize,
    cap: usize,
    timed_out: bool,
    include_ignored: bool,
    pattern: &str,
    search_secs: u64,
    root: &Path,
    working_dir: &Path,
) -> String {
    if timed_out {
        let disable = if include_ignored {
            ", set include_ignored=false"
        } else {
            ""
        };
        return format_search_timeout_hint(
            root,
            working_dir,
            search_secs,
            "`path`/`pattern`",
            disable,
            include_ignored,
        );
    }
    if total <= cap {
        return String::new();
    }
    let mut hint = format!(
        "[Output window full: {total} paths (limit {cap}). Next: narrow pattern/path (e.g. pattern=\"src/**/*.ts\" or path=\"src\"), keep include_dirs=false, or raise limit only if the full list is truly needed. Prefer glob to locate, then grep one path.]"
    );
    if include_ignored {
        hint.push_str(
            " include_ignored=true expanded the scan to build artifacts, caches, and dependencies; narrow path/glob first.",
        );
    }
    if pattern.contains("**/*") || pattern == "**" || pattern == "*" {
        hint.push_str(" Avoid broad patterns at the repo root; start from a subdirectory.");
    }
    hint
}

/// 当模式含 `/` 且不含 `**` 时（如 `*/package.json`、`crates/*/Cargo.toml`），
/// 计算固定最大目录深度，避免在父目录/多仓库根上做无谓的全树深递归。
fn glob_fixed_max_depth(normalized_pattern: &str) -> Option<usize> {
    if !normalized_pattern.contains('/') || normalized_pattern.contains("**") {
        return None;
    }
    // 花括号展开内若含 `/`（如 `{a/b,c}/*.ts`），不同分支深度不同，跳过固定深度剪枝。
    let mut in_brace = false;
    for ch in normalized_pattern.chars() {
        match ch {
            '{' => in_brace = true,
            '}' => in_brace = false,
            '/' if in_brace => return None,
            _ => {}
        }
    }
    let trimmed = normalized_pattern.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.split('/').count())
}

/// Match a discovered entry against the compiled pattern. Patterns without a
/// separator match the basename recursively; patterns with a separator match
/// the base-relative path. Directory-only patterns (trailing `/`) match a
/// directory only when its relative path carries the trailing `/`.
fn matches_glob_entry(
    matcher: &globset::GlobMatcher,
    rel: &Path,
    file_name: &std::ffi::OsStr,
    has_separator: bool,
    dir_only: bool,
    is_dir: bool,
) -> bool {
    if !has_separator {
        return matcher.is_match(file_name);
    }
    if matcher.is_match(rel) {
        return true;
    }
    if dir_only && is_dir {
        let with_slash = format!("{}/", crate::pathnorm::to_display(rel));
        return matcher.is_match(with_slash);
    }
    false
}

/// 执行并行文件系统遍历并搜集命中项（贯通 `cancel`、`max_depth` 与无路径敏感下限计数）
#[allow(clippy::too_many_arguments)]
fn run_glob_walk(
    base: &Path,
    wd: &Path,
    matcher: &globset::GlobMatcher,
    has_separator: bool,
    max_depth: Option<usize>,
    include_dirs: bool,
    dir_only: bool,
    include_ignored: bool,
    deadline: Instant,
    cancel: Option<&tokio_util::sync::CancellationToken>,
) -> (Vec<(String, std::time::SystemTime)>, bool, WalkReport) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    let timed_out = AtomicBool::new(false);
    let hits: Mutex<Vec<(String, std::time::SystemTime)>> = Mutex::new(Vec::new());

    struct LocalHits<'a> {
        buf: Vec<(String, std::time::SystemTime)>,
        shared: &'a Mutex<Vec<(String, std::time::SystemTime)>>,
    }
    impl Drop for LocalHits<'_> {
        fn drop(&mut self) {
            if !self.buf.is_empty() {
                if let Ok(mut guard) = self.shared.lock() {
                    guard.append(&mut self.buf);
                }
            }
        }
    }

    let report = for_each_project_entry_parallel(
        base,
        wd,
        false,
        include_ignored,
        true,
        max_depth,
        cancel,
        || LocalHits {
            buf: Vec::new(),
            shared: &hits,
        },
        |local, entry| {
            if Instant::now() >= deadline {
                timed_out.store(true, Ordering::Relaxed);
                return ignore::WalkState::Quit;
            }
            let path = entry.path();
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
            if path == base {
                return ignore::WalkState::Continue; // never list the search root itself
            }
            if is_file {
                // keep
            } else if include_dirs && is_dir {
                // keep
            } else {
                return ignore::WalkState::Continue;
            }
            // Match standard glob semantics (ripgrep / grok-build aligned):
            // If pattern contains a path separator (e.g. "src/*.rs", "**/*.sh"), match the relative path.
            // If pattern does not contain any path separator (e.g. "*.sh", "*release*", "Cargo.toml"),
            // match against the file basename directly, enabling recursive auto-penetration across all subdirectories.
            let rel = path.strip_prefix(base).unwrap_or(path);
            let matched = matches_glob_entry(
                matcher,
                rel,
                entry.file_name(),
                has_separator,
                dir_only,
                is_dir,
            );

            if matched {
                // Display relative to the working dir for usable paths.
                let mut shown = crate::pathnorm::to_display(path.strip_prefix(wd).unwrap_or(path));
                if is_dir && !shown.ends_with('/') {
                    shown.push('/');
                }
                let mtime = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                local.buf.push((shown, mtime));
                if local.buf.len() >= 64 {
                    if let Ok(mut guard) = local.shared.lock() {
                        guard.append(&mut local.buf);
                    }
                }
            }
            ignore::WalkState::Continue
        },
    );
    let collected = hits.into_inner().unwrap_or_default();
    (collected, timed_out.load(Ordering::Relaxed), report)
}

/// 检查模式串是否包含反斜杠转义的 glob/regex 元字符或点号（例如 `\*`、`\.`、`\?` 等）
fn has_escaped_glob_metachars(p: &str) -> bool {
    let mut chars = p.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&next) = chars.peek() {
                if matches!(
                    next,
                    '*' | '?' | '[' | ']' | '{' | '}' | '.' | '+' | '^' | '$'
                ) {
                    return true;
                }
            }
        }
    }
    false
}

/// 剥离紧随常见 glob/regex 元字符的反斜杠转义（例如 `\*.rs` -> `*.rs`，`foo\.rs` -> `foo.rs`）
fn strip_glob_metachar_escapes(p: &str) -> String {
    let mut out = String::with_capacity(p.len());
    let mut chars = p.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&next) = chars.peek() {
                if matches!(
                    next,
                    '*' | '?' | '[' | ']' | '{' | '}' | '.' | '+' | '^' | '$'
                ) {
                    out.push(next);
                    chars.next();
                    continue;
                }
            }
        }
        out.push(c);
    }
    out
}

/// True when `pattern` is a literal path ending in a directory separator
/// (e.g. `src/`, `/abs/dir/`, `~/proj/`): the pasted-directory form whose
/// direct children are listed instead of matching nothing.
fn is_bare_directory_pattern(pattern: &str) -> bool {
    let trimmed = pattern.trim_end_matches(['/', '\\']);
    !trimmed.is_empty() && trimmed.len() < pattern.len() && !trimmed.contains(['*', '?', '[', '{'])
}

/// Drop a leading `./` (repeated) and turn `\` into `/`.
/// An empty remainder after the strip lists `*`.
fn normalize_match_pattern(pattern: &str) -> String {
    let normalized = pattern.replace('\\', "/");
    let mut p = normalized.as_str();
    while let Some(rest) = p.strip_prefix("./") {
        p = rest;
    }
    if p.is_empty() {
        "*".to_string()
    } else {
        p.to_string()
    }
}

/// If `pattern` begins with an ABSOLUTE directory prefix (the leading run of literal,
/// glob-free path segments), split it off as a search base and return the remaining
/// pattern relative to it. Splits on BOTH `/` and `\` and normalizes the remainder to
/// `/` so Windows-style paths work regardless of build target (`\` is glob-escape in
/// globset, so it must not survive into the matcher). Returns `None` for purely
/// relative patterns (e.g. `**/*.rs`, `src/**/*.ts`), which keep the existing
/// base-relative behavior.
pub(crate) fn split_absolute_base(pattern: &str) -> Option<(PathBuf, String)> {
    // Everything before the first glob metacharacter is a literal path region.
    let scan_end = pattern.find(['*', '?', '[', '{']).unwrap_or(pattern.len());
    // The base ends at the last separator within that literal region.
    let sep = pattern[..scan_end].rfind(['/', '\\'])?;
    let dir = &pattern[..sep];
    // A `~`-prefixed base is an absolute location too (parity with the `path` arg,
    // which resolves `~` via resolve_path); expand it so `glob("~/proj/**/*.rs")`
    // isn't silently walked relative to cwd.
    let base = if crate::pathutil::expand_tilde(dir).is_some() || is_absolute_path(dir) {
        // Same resolver as read: `~`, POSIX `/tmp`, MSYS `/c/Users`, Windows
        // drive/UNC. Dummy cwd is unused for these absolute/tilde forms.
        resolve_path(dir, Path::new("."))
    } else {
        return None;
    };
    let rest = pattern[sep + 1..].replace('\\', "/");
    // A trailing separator (a pasted directory path) leaves no remainder — list the
    // directory's direct children rather than building an empty matcher that matches
    // nothing (which would falsely report "No files matching").
    let rest = if rest.is_empty() {
        "*".to_string()
    } else {
        rest
    };
    Some((base, rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::tool::ToolContext;
    use tokio_util::sync::CancellationToken;

    #[test]
    fn strips_dot_slash_prefix_before_matching() {
        assert_eq!(normalize_match_pattern("./*.toml"), "*.toml");
        assert_eq!(normalize_match_pattern("././src/*.rs"), "src/*.rs");
        assert_eq!(normalize_match_pattern(".\\src\\*.rs"), "src/*.rs");
        assert_eq!(normalize_match_pattern("./"), "*");
        assert_eq!(normalize_match_pattern("src/*.rs"), "src/*.rs");
        assert_eq!(normalize_match_pattern("../x/*.rs"), "../x/*.rs");
    }

    #[test]
    fn shipped_ignore_keeps_source_bins_and_skips_msbuild_output() {
        let asset = include_str!("../../assets/.codegraphignore");
        assert!(
            !asset.lines().any(|l| l.trim() == "bin/"),
            "a bare bin/ rule swallows Rust, Ruby, and npm source bins"
        );
        let mut builder = ignore::gitignore::GitignoreBuilder::new(".");
        for line in asset.lines() {
            builder.add_line(None, line).unwrap();
        }
        let gi = builder.build().unwrap();
        let ignored = |p: &str, is_dir: bool| gi.matched_path_or_any_parents(p, is_dir).is_ignore();
        assert!(!ignored("src/bin/mcp-test-server.rs", false));
        assert!(!ignored("src/bin/tool/main.rs", false));
        assert!(!ignored("src/bin", true));
        assert!(!ignored("bin/cli.js", false));
        assert!(!ignored("bin/rails", false));
        assert!(ignored("App/bin/Debug", true), "MSBuild Debug dir");
        assert!(ignored("App/bin/Debug/Foo.cs", false));
        assert!(ignored("App/bin/release/net8.0/Foo.dll", false));
        assert!(ignored("App/bin/x64/Debug", true));
        assert!(ignored("App/obj/Debug/Foo.cs", false));
        assert!(ignored("target/debug/x.rs", false));
    }

    #[test]
    fn split_absolute_base_handles_windows_and_unix_roots() {
        // Windows drive, forward slashes.
        let (base, rest) = split_absolute_base("G:/VR2024/keystore/*").unwrap();
        assert_eq!(base, PathBuf::from("G:/VR2024/keystore"));
        assert_eq!(rest, "*");
        // Windows drive, backslashes + recursive glob → remainder normalized to `/`.
        let (base, rest) = split_absolute_base(r"G:\VR2024\**\*.jks").unwrap();
        assert_eq!(base, PathBuf::from(r"G:\VR2024"));
        assert_eq!(rest, "**/*.jks");
        // An absolute exact file path (no metachar) is a degenerate glob that resolves
        // to its own directory + literal name.
        let (base, rest) = split_absolute_base("/abs/dir/screenshare.jks").unwrap();
        assert_eq!(base, PathBuf::from("/abs/dir"));
        assert_eq!(rest, "screenshare.jks");
        // A trailing separator (a pasted directory path) leaves no remainder; it must
        // become a "list this dir" glob, not an empty matcher that matches nothing.
        let (base, rest) = split_absolute_base("/abs/dir/").unwrap();
        assert_eq!(base, PathBuf::from("/abs/dir"));
        assert_eq!(rest, "*");
        // Relative patterns are left for base-relative matching.
        assert!(split_absolute_base("**/*.rs").is_none());
        assert!(split_absolute_base("src/**/*.ts").is_none());
    }

    #[test]
    fn split_absolute_base_expands_leading_tilde() {
        // A `~/…` base is absolute (home-relative), NOT a cwd-relative walk — parity
        // with the `path` arg. Assert relative to the same home the code reads.
        if let Some(home) = crate::pathutil::home_dir() {
            let (base, rest) = split_absolute_base("~/proj/**/*.rs").unwrap();
            assert_eq!(base, home.join("proj"));
            assert_eq!(rest, "**/*.rs");
            // Bare `~/` base lists the home dir's children.
            let (base, rest) = split_absolute_base("~/*").unwrap();
            assert_eq!(base, home);
            assert_eq!(rest, "*");
        }
    }

    fn ctx(dir: &std::path::Path) -> ToolContext {
        ToolContext {
            working_dir: dir.to_path_buf(),
            cancel: CancellationToken::new(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            requester: None,
        }
    }

    /// Same recovery clue as `grep`/`read` — glob failed on the identical guessed
    /// path in the reported session.
    #[tokio::test]
    async fn missing_base_dir_error_carries_the_nearest_existing_ancestor() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("app")).unwrap();
        std::fs::write(d.path().join("app/build.gradle"), "").unwrap();
        let r = GlobTool::new()
            .execute(
                r#"{"pattern":"**/*.java","path":"app/src/main/java"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r.is_error, "{}", r.content);
        assert!(
            r.content.contains("Nearest existing directory"),
            "{}",
            r.content
        );
        assert!(r.content.contains("build.gradle"), "{}", r.content);
    }

    #[tokio::test]
    async fn matches_recursive_pattern() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src/sub")).unwrap();
        std::fs::write(d.path().join("src/a.rs"), "").unwrap();
        std::fs::write(d.path().join("src/sub/b.rs"), "").unwrap();
        std::fs::write(d.path().join("src/c.txt"), "").unwrap();
        let r = GlobTool::new()
            .execute(r#"{"pattern":"**/*.rs"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("src/a.rs"), "{}", r.content);
        assert!(r.content.contains("src/sub/b.rs"), "{}", r.content);
        assert!(!r.content.contains("c.txt"), "{}", r.content);
    }

    #[tokio::test]
    async fn single_star_with_slash_does_not_cross_dirs() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        std::fs::write(d.path().join("top.rs"), "").unwrap();
        std::fs::write(d.path().join("src/deep.rs"), "").unwrap();
        // Pattern with path separator (e.g. "src/*.rs") strictly matches that directory level
        let r = GlobTool::new()
            .execute(r#"{"pattern":"src/*.rs"}"#, &ctx(d.path()))
            .await;
        assert!(r.content.contains("src/deep.rs"), "{}", r.content);
        assert!(
            !r.content.contains("top.rs"),
            "pattern with slash must not cross /: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn no_match_reports_cleanly() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "").unwrap();
        let r = GlobTool::new()
            .execute(r#"{"pattern":"**/*.zig"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("No files matching"), "{}", r.content);
    }

    #[tokio::test]
    async fn absolute_pattern_searches_outside_working_dir() {
        // The target lives OUTSIDE the working directory; the model pastes its
        // absolute path straight into `pattern` with no `path` base (exactly what
        // happened with `G:\VR2024\keystore\screenshare.jks`). It must still be found.
        let target = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(target.path().join("keystore")).unwrap();
        std::fs::write(target.path().join("keystore/screenshare.jks"), "").unwrap();

        let work = tempfile::tempdir().unwrap(); // unrelated cwd, on a "different drive"
        let pattern = format!("{}/keystore/*", target.path().display());
        let args = serde_json::json!({ "pattern": pattern }).to_string();
        let r = GlobTool::new().execute(&args, &ctx(work.path())).await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("screenshare.jks"), "{}", r.content);
    }

    #[tokio::test]
    async fn absolute_recursive_pattern_searches_outside_working_dir() {
        let target = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(target.path().join("keystore")).unwrap();
        std::fs::write(target.path().join("keystore/screenshare.jks"), "").unwrap();

        let work = tempfile::tempdir().unwrap();
        let pattern = format!("{}/**/*.jks", target.path().display());
        let args = serde_json::json!({ "pattern": pattern }).to_string();
        let r = GlobTool::new().execute(&args, &ctx(work.path())).await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("screenshare.jks"), "{}", r.content);
    }

    #[tokio::test]
    async fn absolute_directory_with_trailing_slash_lists_children() {
        // A model pastes a bare absolute directory path (trailing slash, no glob).
        let target = tempfile::tempdir().unwrap();
        std::fs::write(target.path().join("screenshare.jks"), "").unwrap();
        std::fs::create_dir_all(target.path().join("nested")).unwrap();
        std::fs::write(target.path().join("nested/deep.jks"), "").unwrap();
        let work = tempfile::tempdir().unwrap();
        let pattern = format!("{}/", target.path().display());
        let args = serde_json::json!({ "pattern": pattern }).to_string();
        let r = GlobTool::new().execute(&args, &ctx(work.path())).await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("screenshare.jks"), "{}", r.content);
        assert!(
            !r.content.contains("deep.jks"),
            "trailing-slash directory listing must stay at direct children: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn trailing_slash_wildcard_matches_directories_only() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("alpha/sub")).unwrap();
        std::fs::create_dir_all(d.path().join("beta")).unwrap();
        std::fs::write(d.path().join("root.txt"), "").unwrap();
        std::fs::write(d.path().join("alpha/a.txt"), "").unwrap();
        std::fs::write(d.path().join("beta/b.txt"), "").unwrap();

        // Files-only default: a directory-only glob matches no files and explains why.
        let files = GlobTool::new()
            .execute(r#"{"pattern":"*/"}"#, &ctx(d.path()))
            .await;
        assert!(!files.is_error, "{}", files.content);
        assert!(
            files.content.contains("No files matching \"*/\""),
            "{}",
            files.content
        );
        assert!(
            files.content.contains("directory-only"),
            "zero-match must explain a trailing-slash pattern: {}",
            files.content
        );

        // With include_dirs the trailing-slash glob matches directories, never descendants.
        let dirs = GlobTool::new()
            .execute(r#"{"pattern":"*/","include_dirs":true}"#, &ctx(d.path()))
            .await;
        assert!(!dirs.is_error, "{}", dirs.content);
        assert!(dirs.content.contains("alpha/"), "{}", dirs.content);
        assert!(dirs.content.contains("beta/"), "{}", dirs.content);
        assert!(
            !dirs.content.contains("alpha/a.txt") && !dirs.content.contains("alpha/sub"),
            "top-level `*/` must not match nested entries: {}",
            dirs.content
        );

        let nested_dirs = GlobTool::new()
            .execute(
                r#"{"pattern":"alpha/*/","include_dirs":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!nested_dirs.is_error, "{}", nested_dirs.content);
        assert!(
            nested_dirs.content.contains("alpha/sub/"),
            "{}",
            nested_dirs.content
        );
    }

    #[tokio::test]
    async fn relative_bare_directory_lists_direct_children_only() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src/nested")).unwrap();
        std::fs::write(d.path().join("src/top.rs"), "").unwrap();
        std::fs::write(d.path().join("src/nested/deep.rs"), "").unwrap();

        let r = GlobTool::new()
            .execute(r#"{"pattern":"src/"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("src/top.rs"), "{}", r.content);
        assert!(
            !r.content.contains("nested/deep.rs"),
            "bare directory pattern must list direct children only: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn skips_build_dirs() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("target")).unwrap();
        std::fs::write(d.path().join("target/x.rs"), "").unwrap();
        std::fs::write(d.path().join("keep.rs"), "").unwrap();
        let r = GlobTool::new()
            .execute(r#"{"pattern":"**/*.rs"}"#, &ctx(d.path()))
            .await;
        assert!(r.content.contains("keep.rs"), "{}", r.content);
        assert!(!r.content.contains("target/x.rs"), "{}", r.content);
    }

    #[tokio::test]
    async fn sorts_by_mtime_descending() {
        let d = tempfile::tempdir().unwrap();
        let f_old = d.path().join("old.txt");
        let f_new = d.path().join("new.txt");
        std::fs::write(&f_old, "old content").unwrap();
        // Brief pause to ensure distinct file modification timestamp on Windows filesystem
        std::thread::sleep(std::time::Duration::from_millis(60));
        std::fs::write(&f_new, "new content").unwrap();

        let r = GlobTool::new()
            .execute(r#"{"pattern":"*.txt"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        let pos_new = r.content.find("new.txt").expect("must find new.txt");
        let pos_old = r.content.find("old.txt").expect("must find old.txt");
        assert!(
            pos_new < pos_old,
            "new.txt should appear before old.txt due to mtime descending: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn pattern_without_slash_recursively_penetrates_subdirectories() {
        // Aligned with ripgrep / grok-build glob semantics:
        // Patterns without path separators (e.g. "*release*", "*.sh") automatically
        // match across any subdirectory depth via basename matching.
        let d = tempfile::tempdir().unwrap();
        let sub_scripts = d.path().join("scripts");
        let deep_dir = d.path().join("a/b/c");
        std::fs::create_dir_all(&sub_scripts).unwrap();
        std::fs::create_dir_all(&deep_dir).unwrap();

        std::fs::write(d.path().join("root.sh"), "").unwrap();
        std::fs::write(sub_scripts.join("release-self-update.sh"), "").unwrap();
        std::fs::write(deep_dir.join("nested.sh"), "").unwrap();
        std::fs::write(sub_scripts.join("other.txt"), "").unwrap();

        // 1. "*.sh" matches root, scripts/, and deep a/b/c/
        let r1 = GlobTool::new()
            .execute(r#"{"pattern":"*.sh"}"#, &ctx(d.path()))
            .await;
        assert!(!r1.is_error, "{}", r1.content);
        assert!(r1.content.contains("root.sh"), "{}", r1.content);
        assert!(
            r1.content.contains("release-self-update.sh"),
            "{}",
            r1.content
        );
        assert!(r1.content.contains("nested.sh"), "{}", r1.content);
        assert!(!r1.content.contains("other.txt"), "{}", r1.content);

        // 2. "*release*" matches release-self-update.sh in scripts/
        let r2 = GlobTool::new()
            .execute(r#"{"pattern":"*release*"}"#, &ctx(d.path()))
            .await;
        assert!(!r2.is_error, "{}", r2.content);
        assert!(
            r2.content.contains("release-self-update.sh"),
            "{}",
            r2.content
        );
        assert!(!r2.content.contains("root.sh"), "{}", r2.content);

        // 3. Pattern with slash (e.g. "scripts/*.sh") preserves strict path matching
        let r3 = GlobTool::new()
            .execute(r#"{"pattern":"scripts/*.sh"}"#, &ctx(d.path()))
            .await;
        assert!(!r3.is_error, "{}", r3.content);
        assert!(
            r3.content.contains("release-self-update.sh"),
            "{}",
            r3.content
        );
        assert!(!r3.content.contains("root.sh"), "{}", r3.content);
        assert!(!r3.content.contains("nested.sh"), "{}", r3.content);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn windows_backslash_and_case_insensitive_and_hidden_match() {
        let work = tempfile::tempdir().unwrap();
        let sub = work.path().join("src").join("components");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("Chat.tsx"), "export const Chat = 1;\n").unwrap();
        std::fs::write(work.path().join(".hidden-notes"), "note\n").unwrap();

        // 1. Windows backslash matching
        let r1 = GlobTool::new()
            .execute(r#"{"pattern":"src\\components\\*.tsx"}"#, &ctx(work.path()))
            .await;
        assert!(!r1.is_error, "r1 failed: {}", r1.content);
        assert!(r1.content.contains("Chat.tsx"));

        // 2. Case-insensitive matching
        let r2 = GlobTool::new()
            .execute(r#"{"pattern":"src/**/*chat.tsx"}"#, &ctx(work.path()))
            .await;
        assert!(!r2.is_error, "r2 failed: {}", r2.content);
        assert!(r2.content.contains("Chat.tsx"));

        // 3. Hidden file matching
        let r3 = GlobTool::new()
            .execute(r#"{"pattern":".hidden*"}"#, &ctx(work.path()))
            .await;
        assert!(!r3.is_error, "r3 failed: {}", r3.content);
        assert!(r3.content.contains(".hidden-notes"));
    }

    /// The SHIPPED noise list must not hide non-secret `.env` templates from search.
    ///
    /// Real `.env` / `.env.local` files are hard-excluded by `.codegraphignore.graph`
    /// (credentials never enter grep/glob results); the committed template variants
    /// carry dummy values and must remain visible.
    #[tokio::test]
    async fn shipped_ignore_does_not_hide_env_templates_from_glob() {
        let work = tempfile::tempdir().unwrap();
        std::fs::write(
            work.path().join(".codegraphignore"),
            include_str!("../../assets/.codegraphignore"),
        )
        .unwrap();
        std::fs::write(work.path().join(".env.example"), "SECRET=1\n").unwrap();
        let r = GlobTool::new()
            .execute(r#"{"pattern":".env*"}"#, &ctx(work.path()))
            .await;
        assert!(!r.is_error, "failed: {}", r.content);
        assert!(
            r.content.contains(".env.example"),
            "the shipped noise list must NOT hide env templates from glob: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn path_pointing_at_file_explains_usage() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("event.rs"), "").unwrap();
        let r = GlobTool::new()
            .execute(r#"{"pattern":"*","path":"event.rs"}"#, &ctx(d.path()))
            .await;
        assert!(r.is_error, "{}", r.content);
        assert!(r.content.contains("must be a directory"), "{}", r.content);
        assert!(r.content.contains("is a file"), "{}", r.content);
        assert!(
            !r.content.contains("path does not exist"),
            "must not look like a missing path: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn case_sensitive_does_not_match_different_case() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("Chat.tsx"), "").unwrap();
        let r_ci = GlobTool::new()
            .execute(r#"{"pattern":"chat.tsx"}"#, &ctx(d.path()))
            .await;
        assert!(r_ci.content.contains("Chat.tsx"), "{}", r_ci.content);
        let r_cs = GlobTool::new()
            .execute(
                r#"{"pattern":"chat.tsx","case_sensitive":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r_cs.content.starts_with("No files matching \"chat.tsx\"")
                && r_cs.content.contains("[Entries (1): Chat.tsx]"),
            "case-sensitive must report zero match while S1 Tier 2a reveals the top-level entry: {}",
            r_cs.content
        );
    }

    #[tokio::test]
    async fn include_dirs_returns_matching_directories() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src/sub")).unwrap();
        std::fs::write(d.path().join("src/a.rs"), "").unwrap();
        let r_files = GlobTool::new()
            .execute(r#"{"pattern":"src/**"}"#, &ctx(d.path()))
            .await;
        assert!(r_files.content.contains("src/a.rs"), "{}", r_files.content);
        assert!(
            !r_files.content.contains("src/sub/"),
            "dirs omitted by default: {}",
            r_files.content
        );
        let r_dirs = GlobTool::new()
            .execute(
                r#"{"pattern":"src/**","include_dirs":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r_dirs.is_error, "{}", r_dirs.content);
        assert!(r_dirs.content.contains("src/a.rs"), "{}", r_dirs.content);
        assert!(r_dirs.content.contains("src/sub/"), "{}", r_dirs.content);
        assert!(r_dirs.content.contains("paths found"), "{}", r_dirs.content);
    }

    #[tokio::test]
    async fn dot_slash_prefix_matches_like_the_bare_pattern() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("nested")).unwrap();
        std::fs::write(d.path().join("Cargo.toml"), "").unwrap();
        std::fs::write(d.path().join("nested/other.toml"), "").unwrap();
        let bare = GlobTool::new()
            .execute(r#"{"pattern":"*.toml"}"#, &ctx(d.path()))
            .await;
        let dotted = GlobTool::new()
            .execute(r#"{"pattern":"./*.toml"}"#, &ctx(d.path()))
            .await;
        assert!(bare.content.contains("Cargo.toml"), "{}", bare.content);
        assert!(bare.content.contains("other.toml"), "{}", bare.content);
        assert!(dotted.content.contains("Cargo.toml"), "{}", dotted.content);
        assert!(dotted.content.contains("other.toml"), "{}", dotted.content);
        std::fs::write(d.path().join("nested/deep.rs"), "").unwrap();
        std::fs::write(d.path().join("top.rs"), "").unwrap();
        let scoped = GlobTool::new()
            .execute(r#"{"pattern":"./nested/*.rs"}"#, &ctx(d.path()))
            .await;
        assert!(scoped.content.contains("deep.rs"), "{}", scoped.content);
        assert!(
            !scoped.content.contains("top.rs"),
            "scoped pattern must stay in nested/: {}",
            scoped.content
        );
    }

    #[tokio::test]
    async fn shipped_ignore_keeps_source_bins_in_glob() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join(".codegraphignore"),
            include_str!("../../assets/.codegraphignore"),
        )
        .unwrap();
        std::fs::create_dir_all(d.path().join("src/bin/tool")).unwrap();
        std::fs::create_dir_all(d.path().join("bin")).unwrap();
        std::fs::create_dir_all(d.path().join("App/bin/Debug")).unwrap();
        std::fs::create_dir_all(d.path().join("App/bin/x64/Release")).unwrap();
        std::fs::create_dir_all(d.path().join("obj")).unwrap();
        std::fs::write(d.path().join("src/bin/mcp-test-server.rs"), "").unwrap();
        std::fs::write(d.path().join("src/bin/tool/main.rs"), "").unwrap();
        std::fs::write(d.path().join("bin/cli.js"), "").unwrap();
        std::fs::write(d.path().join("App/bin/Debug/junk.js"), "").unwrap();
        std::fs::write(d.path().join("App/bin/x64/Release/junk.js"), "").unwrap();
        std::fs::write(d.path().join("obj/junk.js"), "").unwrap();
        std::fs::write(d.path().join("keep.rs"), "").unwrap();
        let r = GlobTool::new()
            .execute(r#"{"pattern":"**/*"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("mcp-test-server.rs"), "{}", r.content);
        assert!(r.content.contains("src/bin/tool/main.rs"), "{}", r.content);
        assert!(r.content.contains("bin/cli.js"), "{}", r.content);
        assert!(r.content.contains("keep.rs"), "{}", r.content);
        assert!(
            !r.content.contains("junk.js"),
            "MSBuild and obj output must stay hidden: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn finds_gitignored_upload_store() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".git")).unwrap();
        std::fs::write(
            d.path().join(".gitignore"),
            ".jeikcode_store/\n.jeik/\nsecret.txt\n",
        )
        .unwrap();
        std::fs::write(d.path().join("secret.txt"), "").unwrap();
        std::fs::create_dir_all(d.path().join(".jeik")).unwrap();
        std::fs::write(d.path().join(".jeik/noise.md"), "noise").unwrap();
        std::fs::create_dir_all(d.path().join(".jeikcode_store")).unwrap();
        std::fs::write(d.path().join(".jeikcode_store/notes.md"), "hello").unwrap();
        std::fs::write(d.path().join("keep.rs"), "").unwrap();

        // N4: 默认遵循 `.gitignore`（滤掉 secret.txt 与 .jeik/），普通有命中搜索不扫描 .jeikcode_store
        let r = GlobTool::new()
            .execute(r#"{"pattern":"*"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("keep.rs"), "{}", r.content);
        assert!(!r.content.contains("secret.txt"), "{}", r.content);
        assert!(!r.content.contains("noise.md"), "{}", r.content);

        // N4②: 显式指向 `.jeikcode_store` 或主遍历 0 命中时自动触达上传附件目录
        let store_direct = GlobTool::new()
            .execute(
                r#"{"pattern":"*","path":".jeikcode_store"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            store_direct.content.contains("notes.md"),
            "{}",
            store_direct.content
        );

        let zero_hit_fallback = GlobTool::new()
            .execute(r#"{"pattern":"notes.md"}"#, &ctx(d.path()))
            .await;
        assert!(
            zero_hit_fallback.content.contains("notes.md"),
            "zero-match fallback must discover upload store files: {}",
            zero_hit_fallback.content
        );

        // 显式指向忽略目录 `.jeik` 或传 `include_ignored=true` 自动穿透
        let explicit_jeik = GlobTool::new()
            .execute(r#"{"pattern":"*.md","path":".jeik"}"#, &ctx(d.path()))
            .await;
        assert!(
            explicit_jeik.content.contains("noise.md"),
            "{}",
            explicit_jeik.content
        );

        let with_ignored = GlobTool::new()
            .execute(r#"{"pattern":"*","include_ignored":true}"#, &ctx(d.path()))
            .await;
        assert!(
            with_ignored.content.contains("secret.txt"),
            "{}",
            with_ignored.content
        );
    }

    #[tokio::test]
    async fn anti_blind_scan_defenses_schema_cancel_and_sensitive_badge() {
        // C4: 4 个业务参数 + priority（只读工具不再暴露 require_prior_success）
        let schema = GlobTool::new().parameters_schema();
        let props = schema["properties"].as_object().unwrap();
        assert_eq!(
            props.len(),
            5,
            "glob schema must expose exactly 5 params: {props:?}"
        );
        for k in ["pattern", "path", "limit", "include_ignored", "priority"] {
            assert!(props.contains_key(k), "missing {k}");
        }
        assert!(props.get("require_prior_success").is_none());
        let priority_args = r#"{"pattern":"*.rs","priority":4}"#;
        assert_eq!(GlobTool::new().execution_priority(priority_args), 4);
        assert!(!GlobTool::new()
            .require_prior_success(r#"{"pattern":"*.rs","require_prior_success":true}"#));

        // N5②: HARD_SKIP_DIRS 冲突 0ms 快纠偏
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("keep.rs"), "").unwrap();
        std::fs::write(d.path().join(".env"), "SECRET=1").unwrap();
        std::fs::write(d.path().join(".env.example"), "SECRET=demo").unwrap();
        let conflict = GlobTool::new()
            .execute(r#"{"pattern":"**/.jeikcode/sessions/*"}"#, &ctx(d.path()))
            .await;
        assert!(
            conflict.content.contains("HARD_SKIP_DIRS"),
            "must redirect HARD_SKIP_DIRS pattern conflict: {}",
            conflict.content
        );

        // N4④: 命中 `.env.example` 时末尾仍附无路径泄露的敏感下限计数角标
        let env_hits = GlobTool::new()
            .execute(r#"{"pattern":".env*"}"#, &ctx(d.path()))
            .await;
        assert!(
            env_hits.content.contains(".env.example"),
            "{}",
            env_hits.content
        );
        assert!(
            env_hits
                .content
                .contains("Excluded by policy: at least 1 sensitive path(s)"),
            "must attach trailing path-free sensitive badge even on non-zero hit: {}",
            env_hits.content
        );
        assert!(
            !env_hits
                .content
                .lines()
                .any(|l| l.trim() == ".env" || l.contains("Skipped sensitive paths")),
            "must not list raw .env path: {}",
            env_hits.content
        );

        // N5①④: OS 巨型根精确拦截，而临时目录/兄弟项目目录 100% 放行
        let home = crate::pathutil::home_dir().expect("home dir");
        assert!(
            crate::tools::is_os_mega_root(&home, d.path()),
            "home dir must be classified as mega-root when not working_dir"
        );
        assert!(
            !crate::tools::is_os_mega_root(d.path(), d.path()),
            "working_dir itself must never be blocked as mega-root"
        );
        let sibling = d.path().join("sibling_project");
        std::fs::create_dir_all(&sibling).unwrap();
        assert!(
            !crate::tools::is_os_mega_root(&sibling, d.path()),
            "concrete subdirectory / sibling project must pass through"
        );
        let mega_res = GlobTool::new()
            .execute(
                &serde_json::json!({"pattern":"**/*.rs","path":home.to_string_lossy()}).to_string(),
                &ctx(d.path()),
            )
            .await;
        assert!(
            mega_res
                .content
                .contains("blocked unbounded recursive scan on OS mega-root"),
            "mega-root unbounded ** must downgrade in 1ms: {}",
            mega_res.content
        );

        // F5: 取消令牌立即中断
        let cancelled_ctx = ctx(d.path());
        cancelled_ctx.cancel.cancel();
        let cancelled = GlobTool::new()
            .execute(r#"{"pattern":"*.rs"}"#, &cancelled_ctx)
            .await;
        assert!(
            cancelled.content.contains("cancelled") || cancelled.content.contains("No files"),
            "{}",
            cancelled.content
        );
    }

    #[tokio::test]
    async fn codegraphignore_filters_and_include_ignored_bypasses_it() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".codegraphignore"), "noise.txt\n").unwrap();
        std::fs::write(d.path().join("noise.txt"), "").unwrap();
        std::fs::write(d.path().join("keep.rs"), "").unwrap();

        let default = GlobTool::new()
            .execute(r#"{"pattern":"*"}"#, &ctx(d.path()))
            .await;
        assert!(default.content.contains("keep.rs"), "{}", default.content);
        assert!(
            !default.content.contains("noise.txt"),
            "codegraphignore must filter noise by default: {}",
            default.content
        );

        let unfiltered = GlobTool::new()
            .execute(r#"{"pattern":"*","include_ignored":true}"#, &ctx(d.path()))
            .await;
        assert!(
            unfiltered.content.contains("noise.txt"),
            "include_ignored must bypass codegraphignore: {}",
            unfiltered.content
        );
    }

    #[tokio::test]
    async fn glob_lists_log_paths_by_default() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("logs")).unwrap();
        std::fs::write(d.path().join("logs/app.log"), "").unwrap();
        let r = GlobTool::new()
            .execute(r#"{"pattern":"**/*.log"}"#, &ctx(d.path()))
            .await;
        assert!(
            r.content.contains("logs/app.log"),
            "glob must list log paths by default: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn glob_unconditionally_hides_sensitive_even_with_removed_flags() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".codegraphignore.graph"), ".env\n.env.*\n").unwrap();
        std::fs::write(d.path().join(".env.local"), "").unwrap();

        let default = GlobTool::new()
            .execute(r#"{"pattern":".env*"}"#, &ctx(d.path()))
            .await;
        assert!(
            default.content.contains("No files matching")
                && default.content.contains("(scan complete)"),
            "glob must hide sensitive paths with complete status: {}",
            default.content
        );
        assert!(
            default
                .content
                .contains("Excluded by policy: at least 1 sensitive path(s)")
                && default.content.contains(".codegraphignore.graph"),
            "glob must report path-free sensitive exclusion count + rule: {}",
            default.content
        );
        assert!(
            !default.content.contains(".env.local"),
            "glob must never leak sensitive filename: {}",
            default.content
        );

        for raw_args in [
            r#"{"pattern":".env*","include_sensitive":true}"#,
            r#"{"pattern":".env*","show_sensitive":true}"#,
            r#"{"pattern":".env*","include_filtered_sensitive":true}"#,
        ] {
            let attempt = GlobTool::new().execute(raw_args, &ctx(d.path())).await;
            assert!(
                attempt.content.contains("No files matching")
                    && !attempt.content.contains(".env.local"),
                "removed flag {raw_args} must fail closed in glob: {}",
                attempt.content
            );
        }
    }

    #[tokio::test]
    async fn glob_zero_match_s1_discloses_non_sensitive_skipped_dirs_only() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".git")).unwrap();
        std::fs::create_dir_all(d.path().join("target")).unwrap();
        std::fs::create_dir_all(d.path().join("dist")).unwrap();
        std::fs::create_dir_all(d.path().join(".ssh")).unwrap();
        std::fs::write(d.path().join(".ssh/id_ed25519"), "KEY").unwrap();
        std::fs::write(d.path().join(".codegraphignore.graph"), ".ssh/\n").unwrap();
        std::fs::write(d.path().join("main.rs"), "").unwrap();

        let r = GlobTool::new()
            .execute(r#"{"pattern":"*.zig"}"#, &ctx(d.path()))
            .await;
        assert!(
            r.content
                .contains("No files matching \"*.zig\" in . (scan complete).")
                && r.content.contains("hard-skipped (.git)")
                && r.content.contains("ignored (dist, target)"),
            "glob S1 must list non-sensitive hard-skipped and ignored dirs: {}",
            r.content
        );
        assert!(
            !r.content.contains(".ssh") && !r.content.contains("id_ed25519"),
            "glob S1 must never leak sensitive dir/file names: {}",
            r.content
        );
        assert!(
            r.content.contains("Excluded by policy: at least"),
            "glob S1 must disclose sensitive count: {}",
            r.content
        );
    }

    #[test]
    fn glob_overflow_hint_shapes() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(ws.path().join("src")).unwrap();
        let full = glob_overflow_hint(400, 300, false, false, "**/*", 20, ws.path(), ws.path());
        assert!(full.contains("Output window full"), "{full}");
        assert!(full.contains("narrow"), "{full}");
        assert!(full.contains("Avoid broad patterns"), "{full}");

        let ignored = glob_overflow_hint(
            400,
            300,
            false,
            true,
            "src/**/*.rs",
            20,
            ws.path(),
            ws.path(),
        );
        assert!(ignored.contains("include_ignored=true"), "{ignored}");

        let timeout = glob_overflow_hint(0, 300, true, false, "*", 20, ws.path(), ws.path());
        assert!(timeout.contains("timed out (20s)"), "{timeout}");
        assert!(
            timeout.contains("Subdirs: src") && timeout.contains("offset=1"),
            "{timeout}"
        );
        assert!(!timeout.contains("code_explore"), "{timeout}");
    }

    #[test]
    fn test_glob_metachar_escapes_detection_and_strip() {
        assert!(has_escaped_glob_metachars(r"\*.rs"));
        assert!(has_escaped_glob_metachars(r"foo\.rs"));
        assert!(has_escaped_glob_metachars(r"\*test\*"));
        assert!(has_escaped_glob_metachars(r"\*.{ts,tsx}"));
        assert!(!has_escaped_glob_metachars("*.rs"));
        assert!(!has_escaped_glob_metachars("src/main.rs"));

        assert_eq!(strip_glob_metachar_escapes(r"\*.rs"), "*.rs");
        assert_eq!(strip_glob_metachar_escapes(r"foo\.rs"), "foo.rs");
        assert_eq!(strip_glob_metachar_escapes(r"\*test\*"), "*test*");
        assert_eq!(strip_glob_metachar_escapes(r"\*.{ts,tsx}"), "*.{ts,tsx}");
    }

    #[tokio::test]
    async fn glob_self_healing_escaped_metacharacters() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        std::fs::write(d.path().join("src/app.rs"), "").unwrap();
        std::fs::write(d.path().join("src/lib.rs"), "").unwrap();

        // 典型案例 1：LLM 防卫性转义通配符 \*.rs
        let r1 = GlobTool::new()
            .execute(r#"{"pattern":"\\*.rs"}"#, &ctx(d.path()))
            .await;
        assert!(!r1.is_error, "{}", r1.content);
        assert!(
            r1.content.contains("app.rs"),
            "应通过去转义自愈成功匹配：{}",
            r1.content
        );
        assert!(r1.content.contains("lib.rs"), "{}", r1.content);

        // 典型案例 2：LLM 防卫性转义点号 foo\.rs
        std::fs::write(d.path().join("main.ts"), "").unwrap();
        let r2 = GlobTool::new()
            .execute(r#"{"pattern":"main\\.ts"}"#, &ctx(d.path()))
            .await;
        assert!(!r2.is_error, "{}", r2.content);
        assert!(
            r2.content.contains("main.ts"),
            "应通过去转义自愈成功匹配：{}",
            r2.content
        );

        // 典型案例 3：LLM 防卫性转义 \*test\*
        std::fs::write(d.path().join("test_suite.py"), "").unwrap();
        let r3 = GlobTool::new()
            .execute(r#"{"pattern":"\\*test\\*"}"#, &ctx(d.path()))
            .await;
        assert!(!r3.is_error, "{}", r3.content);
        assert!(
            r3.content.contains("test_suite.py"),
            "应通过去转义自愈成功匹配：{}",
            r3.content
        );
    }

    #[tokio::test]
    async fn fixed_depth_pattern_prunes_deep_subtrees() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("repo_a/deep/nested")).unwrap();
        std::fs::write(d.path().join("repo_a/package.json"), "{}").unwrap();
        std::fs::write(d.path().join("repo_a/deep/nested/package.json"), "{}").unwrap();
        assert_eq!(glob_fixed_max_depth("*/package.json"), Some(2));
        assert_eq!(glob_fixed_max_depth("**/package.json"), None);
        assert_eq!(glob_fixed_max_depth("*.json"), None);
        assert_eq!(
            effective_search_timeout_secs(&d.path().join("../ext"), d.path()),
            30
        );

        let r = GlobTool::new()
            .execute(r#"{"pattern":"*/package.json"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("repo_a/package.json"), "{}", r.content);
        assert!(
            !r.content.contains("repo_a/deep/nested/package.json"),
            "fixed depth pattern must not match deeper files: {}",
            r.content
        );
    }
}
