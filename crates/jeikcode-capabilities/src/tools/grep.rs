//! `grep` — regex content search under a directory, gitignore + codegraphignore-aware.
//! Read-only ⇒ always `Safe`. Respects `.gitignore` and `.codegraphignore` / `.codegraignore`
//! noise rules by default; `include_ignored=true` bypasses build/cache/dependency/log layers,
//! while explicit log paths or `glob="*.log"` also penetrate logs automatically.
//! Sensitive paths from `.codegraphignore.graph` and hard credential baselines are
//! unconditionally excluded from ambient searches (reported only as a path-free lower-bound
//! count + rule source); explicit `read` on a target file goes through `SensitivePathGate`.
//! Smart-case when `case_insensitive` is omitted (insensitive unless the pattern has
//! an uppercase letter); `true`/`false` force the mode. Regex mode treats a bare `{`
//! as a literal (PCRE / GNU ERE semantics); other invalid patterns fail explicitly.
//! A `path` pointing at a single file ignores `glob`/`type`
//! so models that pass both do not get a spurious "0 files searched".

use super::output_artifact::ArtifactStore;
use super::read::lenient_usize;
use super::{
    check_hard_skip_pattern_conflict, effective_search_timeout_secs, err,
    for_each_project_entry_parallel, for_each_upload_store_entry, format_search_timeout_hint,
    format_skipped_sensitive_badge, format_zero_match_dir_disclosure, is_log_dir, is_os_mega_root,
    list_first_level_subdirs_suffix, mega_root_downgrade_listing, not_found_hint, ok,
    path_in_upload_store, resolve_path, ScanCompleteness, WalkReport,
};
use crate::tool_feedback::{format_path_not_found, parse_tool_args};
use async_trait::async_trait;
use globset::{GlobBuilder, GlobMatcher};
use grep::matcher::Matcher as _;
use grep::regex::{RegexMatcher, RegexMatcherBuilder};
use grep::searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkContext, SinkMatch};
use jeikcode_kernel::tool::{Tool, ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const DEFAULT_MAX_RESULTS: usize = 200;
const DEFAULT_CONTEXT: usize = 0;
const MAX_CONTEXT: usize = 10;
const DEFAULT_DISPLAY_LINE_CHARS: usize = 1000;
/// Hard upper cap on `max_results` — bounds the in-memory result buffer even if a
/// caller sends an enormous value.
const MAX_RESULTS_CAP: usize = 10_000;
/// Per-file heap cap for the searcher's line buffer. Without it the searcher would
/// grow the buffer to hold the LONGEST single line — a multi-MB minified bundle or a
/// one-line giant log would still buffer whole and OOM a small machine. Past this, the
/// file's search errors and is skipped: the absolute memory guard, independent of the
/// per-line default.
const MAX_LINE_BUF_BYTES: usize = 10 * 1024 * 1024;

/// N3 自适应双模默认直通门槛（未知窗口按 256K 锚点：40 KiB；绑定窗口后动态）。
pub const DEFAULT_INLINE_OUTPUT_BYTES: usize = 40 * 1024;
/// 单文件或显式 `context` 窗口模式的硬字节上限（未知窗口按 256K 锚点：50 KiB）。
const DEFAULT_HARD_OUTPUT_BYTES: usize = 50 * 1024;

#[derive(Clone)]
pub struct GrepTool {
    artifact_store: Option<Arc<ArtifactStore>>,
    inline_budget_bytes: usize,
    inline_budget_override: Option<usize>,
    shared_context_window: Option<std::sync::Arc<std::sync::atomic::AtomicU32>>,
}

impl Default for GrepTool {
    fn default() -> Self {
        Self::new()
    }
}

impl GrepTool {
    pub fn new() -> Self {
        Self {
            artifact_store: None,
            inline_budget_bytes: DEFAULT_INLINE_OUTPUT_BYTES,
            inline_budget_override: None,
            shared_context_window: None,
        }
    }

    pub fn with_artifact_store(mut self, store: Arc<ArtifactStore>) -> Self {
        self.artifact_store = Some(store);
        self
    }

    pub fn with_optional_artifact_store(mut self, store: Option<Arc<ArtifactStore>>) -> Self {
        self.artifact_store = store;
        self
    }

    pub fn with_inline_budget_bytes(mut self, bytes: usize) -> Self {
        if bytes > 0 {
            self.inline_budget_bytes = bytes;
            self.inline_budget_override = Some(bytes);
        }
        self
    }

    /// 绑定由 runtime 共享的模型上下文窗口，使运行期热切换时同步切换 `<= 64K: 16 KiB` / `> 64K: 20 KiB` 直通线。
    pub fn with_shared_context_window(
        mut self,
        context_window: std::sync::Arc<std::sync::atomic::AtomicU32>,
    ) -> Self {
        self.shared_context_window = Some(context_window);
        self
    }

    fn effective_inline_budget_bytes(&self) -> usize {
        if let Some(bytes) = self.inline_budget_override {
            return bytes;
        }
        if let Some(shared) = &self.shared_context_window {
            return crate::tools::output_artifact::adaptive_tool_output_budgets(
                shared.load(std::sync::atomic::Ordering::Acquire),
            )
            .grep_inline_bytes;
        }
        self.inline_budget_bytes
    }

    fn effective_hard_budget_bytes(&self) -> usize {
        if let Some(shared) = &self.shared_context_window {
            return crate::tools::output_artifact::adaptive_tool_output_budgets(
                shared.load(std::sync::atomic::Ordering::Acquire),
            )
            .grep_hard_bytes;
        }
        DEFAULT_HARD_OUTPUT_BYTES
    }

    fn effective_display_line_chars(&self) -> usize {
        if let Some(shared) = &self.shared_context_window {
            return crate::tools::output_artifact::adaptive_tool_output_budgets(
                shared.load(std::sync::atomic::Ordering::Acquire),
            )
            .grep_line_chars;
        }
        DEFAULT_DISPLAY_LINE_CHARS
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputMode {
    #[default]
    Content,
    FilesWithMatches,
    Count,
}

#[derive(Deserialize)]
struct Args {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default, alias = "head_limit", deserialize_with = "lenient_usize")]
    max_results: Option<usize>,
    #[serde(default, deserialize_with = "lenient_usize")]
    offset: Option<usize>,
    #[serde(default, alias = "-C", deserialize_with = "lenient_usize")]
    context: Option<usize>,
    /// File-name glob (`*.rs`, `*.{ts,tsx}`, `src/**/*.go`). Ripgrep-style:
    /// a pattern with no `/` matches at any depth.
    #[serde(default)]
    glob: Option<String>,
    #[serde(default, alias = "file_type")]
    r#type: Option<String>,
    #[serde(
        default,
        alias = "i",
        alias = "ignore_case",
        alias = "-i",
        deserialize_with = "lenient_bool"
    )]
    case_insensitive: Option<bool>,
    #[serde(default, alias = "regex", deserialize_with = "lenient_bool")]
    is_regex: Option<bool>,
    #[serde(
        default,
        alias = "word",
        alias = "-w",
        alias = "whole_word",
        deserialize_with = "lenient_bool"
    )]
    word_match: Option<bool>,
    #[serde(default)]
    output_mode: OutputMode,
    /// Bypass `.codegraphignore` / `.codegraignore` build/cache/dependency noise.
    /// Logs are controlled separately by `include_logs`; `.gitignore` is never
    /// applied to search.
    #[serde(
        default,
        alias = "no_ignore",
        alias = "show_filtered",
        alias = "include_filtered"
    )]
    include_ignored: bool,
    /// Include log files/directories. Merged into `include_ignored`; kept as legacy alias.
    #[serde(default, alias = "logs", alias = "include_log")]
    include_logs: bool,
}

fn lenient_bool<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Visitor;

    struct LenientBoolVisitor;

    impl<'de> Visitor<'de> for LenientBoolVisitor {
        type Value = Option<bool>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a boolean or string representation of a boolean")
        }

        fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
            Ok(Some(v))
        }

        fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
            Ok(Some(v != 0))
        }

        fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
            Ok(Some(v != 0))
        }

        fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            match v.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => Ok(Some(true)),
                "false" | "0" | "no" | "off" => Ok(Some(false)),
                _ => Ok(None),
            }
        }

        fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
    }

    deserializer.deserialize_any(LenientBoolVisitor)
}

/// 检测模式串中是否包含反斜杠转义的 ASCII 标点符号（如 `\.`、`\(`、`\)`` 等），
/// 这种模式通常来源于 LLM 在字面量匹配时的防卫性转义或正则残留。
fn has_escaped_punctuation(p: &str) -> bool {
    let mut chars = p.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(&next) = chars.peek() {
                if next.is_ascii_punctuation() {
                    return true;
                }
            }
        }
    }
    false
}

/// 剥离对 ASCII 标点符号的反斜杠转义（例如 `\.register\(` -> `.register(`），
/// 用于在默认字面量搜空时自动还原真实的检索意图。
fn unescape_punctuation_escapes(p: &str) -> String {
    let mut res = String::with_capacity(p.len());
    let mut chars = p.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(&next) = chars.peek() {
                if next.is_ascii_punctuation() {
                    res.push(next);
                    chars.next();
                    continue;
                }
            }
        }
        res.push(ch);
    }
    res
}

/// 花括号宽容化：rust regex 会把任何未转义的 `{` 强制按计数重复解析，像
/// `.sidebar {`、`function foo() {` 这类极常见的选择器/代码片段会直接让整串构建
/// 失败；而 PCRE / GNU ERE / JS 都把这些「非合法量词」的 `{` 视为字面量。
/// 该语义在此补齐：合法量词 `{n}` / `{n,}` / `{n,m}` 原样保留，其余未转义 `{`
/// 一律转义为字面量 `\{`。反斜杠转义对整体搬运，`\{`、`\\` 不受影响。
/// （`}` 无需处理：rust regex 允许未转义的 `}` 直接作为字面量。）
fn escape_bare_braces(pat: &str) -> String {
    let cs: Vec<char> = pat.chars().collect();
    let mut out = String::with_capacity(pat.len() + 8);
    let mut i = 0;
    while i < cs.len() {
        match cs[i] {
            '\\' => {
                out.push(cs[i]);
                if i + 1 < cs.len() {
                    out.push(cs[i + 1]);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '{' => match counted_repetition_chars(&cs[i..]) {
                Some(len) => {
                    out.extend(cs[i..i + len].iter());
                    i += len;
                }
                None => {
                    out.push_str("\\{");
                    i += 1;
                }
            },
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// `cs` 以 `{` 开头时，判断其能否构成 rust regex 认可的计数重复
/// （`{n}` / `{n,}` / `{n,m}`，数字紧贴花括号），是则返回子串字符数。
fn counted_repetition_chars(cs: &[char]) -> Option<usize> {
    debug_assert_eq!(cs.first(), Some(&'{'));
    let mut end = 1;
    let digits_start = end;
    while end < cs.len() && cs[end].is_ascii_digit() {
        end += 1;
    }
    if end == digits_start {
        return None; // `{}`、`{abc` 等非量词
    }
    if end < cs.len() && cs[end] == ',' {
        end += 1;
        while end < cs.len() && cs[end].is_ascii_digit() {
            end += 1;
        }
    }
    if end < cs.len() && cs[end] == '}' {
        Some(end + 1)
    } else {
        None
    }
}

/// 构建正则匹配器：raw 构建失败时，用 `escape_bare_braces` 修正后重试一次，
/// 仍失败则返回原始错误。
fn build_regex_lenient(
    pat: &str,
    case_insensitive: bool,
) -> Result<RegexMatcher, grep::regex::Error> {
    match RegexMatcherBuilder::new()
        .case_insensitive(case_insensitive)
        .build(pat)
    {
        Ok(m) => Ok(m),
        Err(orig) => {
            let fixed = escape_bare_braces(pat);
            if fixed == pat {
                return Err(orig);
            }
            RegexMatcherBuilder::new()
                .case_insensitive(case_insensitive)
                .build(&fixed)
        }
    }
}

/// 智能嗅探 pattern 是否包含明显的正则表达式复合语法特征
/// 用于在默认字面量搜空时触发同轮静默重试，绝不将单个点号或标点误判为正则
fn has_regex_indicators(p: &str) -> bool {
    has_escaped_punctuation(p)
        || p.contains(".*")
        || p.contains(".+")
        || p.contains(r"\d")
        || p.contains(r"\D")
        || p.contains(r"\w")
        || p.contains(r"\W")
        || p.contains(r"\s")
        || p.contains(r"\S")
        || p.contains(r"\b")
        || p.contains(r"\B")
        || p.contains('|')
        || p.contains("(?:")
        || p.contains("(?i")
        || p.contains("(?-i")
        || p.contains("(?=")
        || p.contains("(?!")
        || p.contains("(?<=")
        || p.contains("(?<!")
        || (p.contains('^') && !p.contains("^^"))
        || (p.contains('$') && !p.starts_with('$') && !p.contains("$$"))
        || (p.contains('[')
            && p.contains(']')
            && (p.contains("0-9") || p.contains("a-z") || p.contains("A-Z")))
}

/// 字面量搜索零命中、pattern 里带 `.` / `{` / `}` 这类「既像正则又像普通文本」的
/// 歧义字符、且不含任何显式正则特征时，附加一行引导（绝不自动按正则重试——
/// 单个点号必须按字面量处理，避免 v1.2.3 / file.txt 这类模式被误判）。
fn literal_metachar_hint(p: &str) -> Option<&'static str> {
    if has_regex_indicators(p) || !(p.contains('.') || p.contains('{') || p.contains('}')) {
        return None;
    }
    Some("[grep: exact-text search — `.` / `{` / `}` are literal characters here. Retry with is_regex=true for regex semantics.]")
}

fn file_type_to_glob(t: &str) -> String {
    match t.trim().to_ascii_lowercase().as_str() {
        "rust" | "rs" => "*.rs".to_string(),
        "typescript" | "ts" => "*.{ts,tsx,mts,cts}".to_string(),
        "javascript" | "js" => "*.{js,jsx,mjs,cjs}".to_string(),
        "react" | "jsx" | "tsx" => "*.{jsx,tsx,js,ts}".to_string(),
        "vue" => "*.vue".to_string(),
        "svelte" => "*.svelte".to_string(),
        "python" | "py" => "*.py".to_string(),
        "go" | "golang" => "*.go".to_string(),
        "c" => "*.{c,h}".to_string(),
        "cpp" | "c++" | "cxx" | "cc" => "*.{cpp,cc,cxx,hpp,h}".to_string(),
        "csharp" | "c#" | "c-sharp" | "cs" => "*.cs".to_string(),
        "java" => "*.java".to_string(),
        "kotlin" | "kt" => "*.{kt,kts}".to_string(),
        "scala" => "*.{scala,sc}".to_string(),
        "swift" => "*.swift".to_string(),
        "ruby" | "rb" => "*.rb".to_string(),
        "php" => "*.php".to_string(),
        "dart" => "*.dart".to_string(),
        "html" | "htm" => "*.{html,htm}".to_string(),
        "css" | "scss" | "sass" | "less" => "*.{css,scss,sass,less}".to_string(),
        "json" | "jsonc" => "*.{json,jsonc}".to_string(),
        "yaml" | "yml" => "*.{yaml,yml}".to_string(),
        "toml" => "*.toml".to_string(),
        "xml" => "*.xml".to_string(),
        "proto" | "protobuf" => "*.proto".to_string(),
        "markdown" | "md" => "*.md".to_string(),
        "sh" | "bash" | "zsh" => "*.{sh,bash,zsh}".to_string(),
        "sql" => "*.sql".to_string(),
        other => {
            let clean = other.trim_start_matches('.');
            format!("*.{clean}")
        }
    }
}

#[async_trait]
impl Tool for GrepTool {
    fn name(&self) -> &str {
        "grep"
    }
    fn description(&self) -> &str {
        "Search file contents by literal text or regex (smart-case by default). Respects .gitignore/.codegraphignore and skips sensitive paths; broad matches return a count table, samples, and an artifact:// handle."
    }
    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": {
                    "type": "string",
                    "description": "Text or regex pattern (smart-case by default)."
                },
                "path": {
                    "type": "string",
                    "default": ".",
                    "description": "Directory to search recursively, or a single file (default '.')."
                },
                "glob": {
                    "type": "string",
                    "description": "File glob filter (e.g. '*.rs')."
                },
                "output_mode": {
                    "type": "string",
                    "enum": ["content", "files_with_matches", "count"],
                    "default": "content",
                    "description": "Output mode: 'content', 'files_with_matches', or 'count'."
                },
                "context": {
                    "type": "integer",
                    "description": "Context lines before and after each match."
                },
                "max_results": {
                    "type": "integer",
                    "default": 200,
                    "description": "Maximum matching lines or files to return (default 200). Over-budget content becomes a file-distribution summary with an artifact:// handle."
                },
                "offset": {
                    "type": "integer",
                    "default": 0,
                    "description": "Skip N leading matches before returning results (default 0; use the next offset from the previous result)."
                },
                "is_regex": {
                    "type": "boolean",
                    "default": false,
                    "description": "Treat pattern as a regex (default false)."
                },
                "include_ignored": {
                    "type": "boolean",
                    "default": false,
                    "description": "Include non-sensitive paths filtered by .gitignore/.codegraphignore."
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
        let (a, recovered) = match parse_grep_args(args) {
            Ok(v) => v,
            Err(e) => return e.into_tool_result(),
        };
        let raw = a
            .path
            .clone()
            .unwrap_or_else(|| ".".to_string())
            .replace('\\', "/");
        let root = resolve_path(&raw, &ctx.working_dir);
        let root_meta = match tokio::fs::metadata(&root).await {
            Ok(m) => m,
            Err(_) => {
                let hint = not_found_hint(&root, &ctx.working_dir).await;
                return err(format!(
                    "{}{hint}",
                    format_path_not_found("grep", &raw, &root, &ctx.working_dir)
                ));
            }
        };
        let root_is_file = root_meta.is_file();
        let offset = a.offset.unwrap_or(0).min(MAX_RESULTS_CAP.saturating_sub(1));
        let requested_max = a
            .max_results
            .unwrap_or(DEFAULT_MAX_RESULTS)
            .clamp(1, MAX_RESULTS_CAP);
        let max = requested_max.saturating_add(offset).min(MAX_RESULTS_CAP);
        let display_line_chars = self.effective_display_line_chars();
        let hard_budget_bytes = self.effective_hard_budget_bytes();
        let context_lines = a.context.unwrap_or(DEFAULT_CONTEXT).min(MAX_CONTEXT);
        let before_ctx = context_lines;
        let after_ctx = context_lines;
        let effective_glob = a
            .glob
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .or_else(|| {
                a.r#type
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(file_type_to_glob)
            });
        // 防线 2（N5②）：若 `glob` 含 HARD_SKIP_DIRS（如 `.jeikcode/`、`.git/`）而 `path` 非该目录，0ms 快纠偏。
        if let Some(g) = effective_glob.as_deref() {
            if let Some(redirect) = check_hard_skip_pattern_conflict(g, &root, "grep") {
                return ok(redirect);
            }
        }
        // 防线 3（N5①④）：对 OS 级巨型根的递归目录 grep 1ms 降级，返回第 1 层子目录清单（最多 30 条）。
        if !root_is_file && is_os_mega_root(&root, &ctx.working_dir) {
            return ok(mega_root_downgrade_listing(&root, "grep", &a.pattern));
        }

        // A `path` that names a single file must still be searched even if the model
        // also sent `glob`/`type` (the common "path=file.rs + glob=*.rs" trap: the
        // walk root is the file, strip_prefix is empty, glob matches nothing →
        // "0 files searched"). Ignore the filter and tell the model to omit it next time.
        let glob_ignored_on_file = root_is_file && effective_glob.is_some();
        let glob_filter = if glob_ignored_on_file {
            None
        } else {
            match effective_glob.as_deref() {
                None => None,
                Some(g) => match GlobBuilder::new(g).literal_separator(true).build() {
                    Ok(glob) => Some((glob.compile_matcher(), g.to_string())),
                    Err(e) => return err(format!("grep: invalid glob '{g}': {e}")),
                },
            }
        };

        // C5: 默认 smart-case（纯小写不区分大小写，含大写字母精确区分；显式传 `case_insensitive` 时优先尊重）。
        let is_case_insensitive = a
            .case_insensitive
            .unwrap_or_else(|| !a.pattern.chars().any(|c| c.is_uppercase()));
        let explicit_regex = a.is_regex.unwrap_or(false);
        let word_bounded = a.word_match.unwrap_or(false);
        let make_pat = move |raw: &str, is_escaped: bool| -> String {
            if word_bounded {
                if is_escaped {
                    format!(r"\b{}\b", raw)
                } else {
                    format!(r"\b(?:{})\b", raw)
                }
            } else {
                raw.to_string()
            }
        };

        let initial_matcher = if explicit_regex {
            let pat = make_pat(&a.pattern, false);
            // 花括号宽容构建：`.sidebar {` / `function foo() {` 里的裸 `{` 仍按字面量
            // 处理，保住 `.`、`.*` 等真实正则语义；其余无效正则语法直接报错。
            match build_regex_lenient(&pat, is_case_insensitive) {
                Ok(m) => m,
                Err(e) => {
                    return err(format!(
                        "grep: invalid regex '{}': {e} (use default is_regex=false for literal text search)",
                        a.pattern
                    ))
                }
            }
        } else {
            let esc = regex::escape(&a.pattern);
            let pat = make_pat(&esc, true);
            match RegexMatcherBuilder::new()
                .case_insensitive(is_case_insensitive)
                .build(&pat)
            {
                Ok(m) => m,
                Err(e) => return err(format!("grep: invalid pattern '{}': {e}", a.pattern)),
            }
        };

        let base = ctx.working_dir.clone();
        let badge_base = base.clone();
        let hint_root = root.clone();
        let hint_wd = base.clone();
        let pattern = a.pattern.clone();
        let search_pattern = pattern.clone();
        let display_path = raw.clone();
        let search_secs = effective_search_timeout_secs(&root, &ctx.working_dir);
        let deadline = Instant::now() + Duration::from_secs(search_secs);
        let output_mode = a.output_mode;
        let include_ignored = a.include_ignored;
        // C5 + N4②：`include_logs` 并入 `include_ignored`，且显式指向日志目录/文件或 `glob="*.log"` 自动穿透。
        let root_targets_logs = root
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("log"))
            || root
                .components()
                .any(|c| c.as_os_str().to_str().is_some_and(is_log_dir));
        let glob_targets_logs = effective_glob
            .as_deref()
            .is_some_and(|g| g.to_ascii_lowercase().contains(".log"));
        let include_logs =
            a.include_logs || a.include_ignored || root_targets_logs || glob_targets_logs;
        let cancel = ctx.cancel.clone();
        let res = tokio::task::spawn_blocking(move || {
            let mut result = search(
                &root,
                &initial_matcher,
                max,
                before_ctx,
                after_ctx,
                output_mode,
                &base,
                glob_filter.as_ref(),
                include_ignored,
                include_logs,
                deadline,
                Some(&cancel),
                display_line_chars,
            );

            // 零额外交互静默自愈：若默认字面量搜索 0 匹配（lines 为空）且处于字面量模式（!explicit_regex），
            // 启动分层递进自愈机制：
            // 1. 优先尝试「去转义字面量重试」：模型常在字面量搜索中防卫性转义元字符（如 \.register\(、items\[0\]），
            //    剥离反斜杠转义后按字面量重新搜索，既精准又消除正则元字符副作用；
            // 2. 若仍未匹配，且具有明显正则表达式复合语法特征（如 .*、\s+、\d+、| 等），
            //    尝试作为「原生正则表达式」重试，实现免翻车救活。
            if result.0.is_empty()
                && !result.4.cancelled
                && !explicit_regex
                && Instant::now() < deadline
            {
                if has_escaped_punctuation(&search_pattern) {
                    let unescaped = unescape_punctuation_escapes(&search_pattern);
                    if unescaped != search_pattern {
                        let esc = regex::escape(&unescaped);
                        let pat = make_pat(&esc, true);
                        if let Ok(retry_matcher) = RegexMatcherBuilder::new()
                            .case_insensitive(is_case_insensitive)
                            .build(&pat)
                        {
                            let retry_res = search(
                                &root,
                                &retry_matcher,
                                max,
                                before_ctx,
                                after_ctx,
                                output_mode,
                                &base,
                                glob_filter.as_ref(),
                                include_ignored,
                                include_logs,
                                deadline,
                                Some(&cancel),
                                display_line_chars,
                            );
                            if !retry_res.0.is_empty() {
                                result = retry_res;
                            }
                        }
                    }
                }

                if result.0.is_empty()
                    && !result.4.cancelled
                    && has_regex_indicators(&search_pattern)
                    && Instant::now() < deadline
                {
                    // 花括号宽容构建：`side.*rail {` 这类含裸 `{` 的正则特征模式
                    // 此前会因构建失败被静默丢弃，现在可以正常救活。
                    if let Ok(retry_matcher) =
                        build_regex_lenient(&make_pat(&search_pattern, false), is_case_insensitive)
                    {
                        let retry_res = search(
                            &root,
                            &retry_matcher,
                            max,
                            before_ctx,
                            after_ctx,
                            output_mode,
                            &base,
                            glob_filter.as_ref(),
                            include_ignored,
                            include_logs,
                            deadline,
                            Some(&cancel),
                            display_line_chars,
                        );
                        if !retry_res.0.is_empty() {
                            result = retry_res;
                        }
                    }
                }
            }

            // N4②：主遍历 0 命中时兜底扫描 `<root>/.jeikcode_store`（显式指向或零命中才触达）。
            if result.0.is_empty()
                && !result.3
                && !result.4.cancelled
                && !root_is_file
                && !path_in_upload_store(&root)
                && Instant::now() < deadline
            {
                let mut searcher = SearcherBuilder::new()
                    .line_number(true)
                    .before_context(before_ctx)
                    .after_context(after_ctx)
                    .binary_detection(BinaryDetection::quit(b'\x00'))
                    .heap_limit(Some(MAX_LINE_BUF_BYTES))
                    .build();
                for_each_upload_store_entry(&root, Some(&cancel), |entry| {
                    if Instant::now() >= deadline {
                        result.3 = true;
                        return false;
                    }
                    if result.1 >= max {
                        return false;
                    }
                    let path = entry.path();
                    if !path.is_file() {
                        return true;
                    }
                    if let Some((glob, pat)) = glob_filter.as_ref() {
                        let rel = path.strip_prefix(&root).unwrap_or(path);
                        if !grep_glob_matches(rel, glob, pat) {
                            return true;
                        }
                    }
                    result.2 += 1;
                    let rel = crate::pathnorm::to_display(path.strip_prefix(&base).unwrap_or(path));
                    let mut file_matches = 0usize;
                    {
                        let mut sink = GrepSink {
                            rel: &rel,
                            out: &mut result.0,
                            match_count: &mut result.1,
                            max,
                            output_mode,
                            file_matches: &mut file_matches,
                            display_line_chars,
                        };
                        let _ = searcher.search_path(&initial_matcher, path, &mut sink);
                    }
                    if output_mode == OutputMode::Count && file_matches > 0 {
                        result.0.push(format!("{}: {} matches", rel, file_matches));
                    }
                    true
                });
            }

            // 仅完整零命中目录搜索运行 400ms 有界内容兜底提示（不完整扫描禁止明细枚举；敏感文件绝不读内容也不留路径）。
            let hint = (result.0.is_empty()
                && !result.3
                && !result.4.cancelled
                && !result.4.hit_entry_cap
                && !root_is_file)
                .then(|| {
                    super::search_visibility_hint(&root, &base, include_logs, |path| {
                        file_matches_pattern(&initial_matcher, path)
                    })
                });
            (result, hint)
        })
        .await;
        match res {
            Ok(((lines, _, files, timed_out, walk_report), hint)) if lines.is_empty() => {
                let completeness =
                    ScanCompleteness::from_walk(timed_out, search_secs, &walk_report, None);
                let mut msg = match completeness {
                    ScanCompleteness::Cancelled => {
                        let mut s = format!(
                            "Search cancelled after {files} files (0 matches; partial scan, remainder unscanned).\n\
                             Next: re-run the search with a narrower `path`/`glob`."
                        );
                        if let Some(note) = recovered {
                            s = format!("{note}\n{s}");
                        }
                        return ok(s);
                    }
                    ScanCompleteness::TimedOut { secs } => {
                        let mut s = format!(
                            "No matches in a partial scan for '{pattern}' in {display_path} \u{2014} timed out after {secs}s ({files} files searched, remainder unscanned). Absence is NOT established."
                        );
                        if let Some(dir_note) = format_zero_match_dir_disclosure(
                            &hint_root,
                            &display_path,
                            &hint_wd,
                            include_ignored,
                            include_logs,
                            false,
                        ) {
                            s.push('\n');
                            s.push_str(&dir_note);
                        }
                        if let Some(badge) = format_skipped_sensitive_badge(
                            walk_report.skipped_sensitive_total,
                            None,
                            &badge_base,
                            false,
                        ) {
                            s.push('\n');
                            s.push_str(&badge);
                        }
                        let mut disable = String::new();
                        if include_ignored {
                            disable.push_str(", set include_ignored=false");
                        }
                        if a.include_logs {
                            disable.push_str(", set include_logs=false");
                        }
                        s.push('\n');
                        s.push_str(&format_search_timeout_hint(
                            &hint_root,
                            &hint_wd,
                            secs,
                            "`path`/`glob`",
                            &disable,
                            include_ignored,
                        ));
                        s
                    }
                    ScanCompleteness::WalkCap { max_entries } => {
                        let mut s = format!(
                            "No matches in a partial scan for '{pattern}' in {display_path} \u{2014} walk entry cap reached ({max_entries} entries, remainder unscanned). Absence is NOT established."
                        );
                        if let Some(dir_note) = format_zero_match_dir_disclosure(
                            &hint_root,
                            &display_path,
                            &hint_wd,
                            include_ignored,
                            include_logs,
                            false,
                        ) {
                            s.push('\n');
                            s.push_str(&dir_note);
                        }
                        if let Some(badge) = format_skipped_sensitive_badge(
                            walk_report.skipped_sensitive_total,
                            None,
                            &badge_base,
                            false,
                        ) {
                            s.push('\n');
                            s.push_str(&badge);
                        }
                        let subdirs = list_first_level_subdirs_suffix(&hint_root, 15);
                        s.push_str(&format!(
                            "\n[Walk cap reached ({max_entries} entries); narrow `path` or `glob`.{subdirs}]"
                        ));
                        s
                    }
                    ScanCompleteness::Complete | ScanCompleteness::MaxResultsCap { .. } => {
                        if root_is_file {
                            let mut s = format!(
                                "No matches found for '{pattern}' in {display_path} (file scanned completely)."
                            );
                            if !explicit_regex {
                                if let Some(meta_hint) = literal_metachar_hint(&pattern) {
                                    s.push('\n');
                                    s.push_str(meta_hint);
                                }
                            }
                            s
                        } else {
                            let mut s = format!(
                                "No matches found for '{pattern}' in {display_path} ({files} files searched; scan complete)."
                            );
                            // ③ S1 三档克制目录/忽略披露（< 1ms 单次 read_dir，绝不泄露敏感目录名）
                            if let Some(dir_note) = format_zero_match_dir_disclosure(
                                &hint_root,
                                &display_path,
                                &hint_wd,
                                include_ignored,
                                include_logs,
                                true,
                            ) {
                                s.push('\n');
                                s.push_str(&dir_note);
                            }
                            // ④ 排除披露：敏感路径仅下限计数 + 规则来源（零路径泄露）；忽略/日志最多 3 示例。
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
                            let sens_total = walk_report
                                .skipped_sensitive_total
                                .max(hint.sensitive_count);
                            let sens_source = hint
                                .sensitive_source
                                .as_deref()
                                .or(walk_report.skipped_sensitive_source.as_deref());
                            if let Some(badge) = format_skipped_sensitive_badge(
                                sens_total,
                                sens_source,
                                &badge_base,
                                true,
                            ) {
                                s.push('\n');
                                s.push_str(&badge);
                            }
                            if !include_logs && !hint.logs.is_empty() {
                                s.push_str(&format!(
                                    "\n[Log search hint: {} log file(s) under this path are excluded from grep by default (e.g. {}). Pass `path=\"logs\"`, `glob=\"*.log\"`, or `include_ignored=true` to search them.]",
                                    hint.logs.len(),
                                    examples(&hint.logs)
                                ));
                            }
                            if !include_ignored && !hint.noise.is_empty() {
                                s.push_str(&format!(
                                    "\n[Search ignore hint: {} file(s) under this path are excluded by `.gitignore` / `.codegraphignore` (e.g. {}).{} If the target is one of them, retry with include_ignored=true.]",
                                    hint.noise.len(),
                                    examples(&hint.noise),
                                    rule(&hint.noise_source)
                                ));
                            }
                            // ⑤ 字面量元字符提示
                            if !explicit_regex {
                                if let Some(meta_hint) = literal_metachar_hint(&pattern) {
                                    s.push('\n');
                                    s.push_str(meta_hint);
                                }
                            }
                            s
                        }
                    }
                };
                if let Some(note) = recovered {
                    msg = format!("{note}\n{msg}");
                }
                ok(msg)
            }
            Ok(((mut lines, matches, files, timed_out, walk_report), _)) => {
                let collected_matches = matches;
                let matches = collected_matches.saturating_sub(offset);
                if offset > 0 {
                    lines = match a.output_mode {
                        OutputMode::Content => skip_grep_content_matches(&lines, offset),
                        _ => lines.into_iter().skip(offset).collect(),
                    };
                }
                let truncated_by_max_results = (collected_matches >= max).then_some(requested_max);
                let completeness = ScanCompleteness::from_walk(
                    timed_out,
                    search_secs,
                    &walk_report,
                    truncated_by_max_results,
                );
                let sensitive_badge = format_skipped_sensitive_badge(
                    walk_report.skipped_sensitive_total,
                    walk_report.skipped_sensitive_source.as_deref(),
                    &badge_base,
                    completeness.is_complete(),
                );
                let full_out = match a.output_mode {
                    OutputMode::FilesWithMatches => {
                        format!("{} files with matches:\n{}", lines.len(), lines.join("\n"))
                    }
                    OutputMode::Count | OutputMode::Content => lines.join("\n"),
                };
                // N3 自适应双模输出 + artifact:// 无损落盘：
                // - 单文件 `path` 直接走正文窗口（40 KiB 硬上限）；
                // - `files_with_matches` / `count` 不进入分布表降级，仍受 `max_results` 与 40 KiB 硬上限保护；
                // - 目录搜索下所有 `content` 模式（含显式传 `context > 0` 的宽搜）：
                //   <= inline_budget_bytes 直出完整正文；
                //   > inline_budget_bytes 一律完整落盘当前会话 `ArtifactStore`，上下文仅返回按文件计数分布表 + 样本 + `artifact://` 句柄。
                let inline_budget_bytes = self.effective_inline_budget_bytes();
                let adaptive_degrade = a.output_mode == OutputMode::Content
                    && !root_is_file
                    && full_out.len() > inline_budget_bytes;
                let mut out = if adaptive_degrade {
                    render_adaptive_grep_summary(
                        &lines,
                        &full_out,
                        matches,
                        files,
                        inline_budget_bytes,
                        completeness,
                        truncated_by_max_results,
                        sensitive_badge.as_deref(),
                        self.artifact_store.as_deref(),
                    )
                } else {
                    let byte_overflow = full_out.len() > hard_budget_bytes;
                    let hint = grep_overflow_hint(&GrepOverflow {
                        matches,
                        max: requested_max,
                        lines: &lines,
                        mode: a.output_mode,
                        timed_out,
                        byte_overflow,
                        include_ignored,
                        include_logs,
                        has_context: before_ctx > 0 || after_ctx > 0,
                        root: Some(&hint_root),
                        working_dir: Some(&hint_wd),
                        search_secs,
                    });
                    // ① 状态行（仅不完整或截断时出现，完整内联 S9 直接给结果）
                    let mut status_lines: Vec<String> = Vec::new();
                    match completeness {
                        ScanCompleteness::Complete => {}
                        ScanCompleteness::TimedOut { secs } => {
                            status_lines.push(format!(
                                "Found {matches} matches in a partial scan ({files} files searched before {secs}s timeout, remainder unscanned; results are not ordered by relevance). Absence elsewhere is NOT established."
                            ));
                        }
                        ScanCompleteness::WalkCap { max_entries } => {
                            status_lines.push(format!(
                                "Found {matches} matches in a partial scan ({files} files searched before walk entry cap of {max_entries} entries, remainder unscanned; results are not ordered by relevance)."
                            ));
                        }
                        ScanCompleteness::Cancelled => {
                            status_lines.push(format!(
                                "Search cancelled after {files} files ({matches} matches; partial results, remainder unscanned)."
                            ));
                        }
                        ScanCompleteness::MaxResultsCap { max_results } => {
                            status_lines.push(format!(
                                "[Truncated at max_results={max_results}: stopped after {matches} matches (remaining files unscanned).]"
                            ));
                        }
                    }
                    if !matches!(completeness, ScanCompleteness::MaxResultsCap { .. }) {
                        if let Some(max_results) = truncated_by_max_results {
                            status_lines.push(format!(
                                "[Truncated at max_results={max_results}: stopped after {matches} matches (remaining files unscanned).]"
                            ));
                        }
                    }

                    // ② 结果主体（S4 超时且 n > 10 时单行裁剪至 160 字符保留上下文摘要；不裸退为 path:line）
                    if byte_overflow {
                        let spilled_id = self
                            .artifact_store
                            .as_deref()
                            .and_then(|s| s.put(full_out.as_bytes()).ok());
                        let mut truncated =
                            truncate_grep_output(&lines, a.output_mode, &hint, hard_budget_bytes);
                        if !status_lines.is_empty() {
                            truncated = format!("{}\n{truncated}", status_lines.join("\n"));
                        }
                        // ④ 排除披露（先于 ⑤ artifact/下一步）
                        if let Some(badge) = sensitive_badge.as_deref() {
                            truncated.push('\n');
                            truncated.push_str(badge);
                        }
                        // ⑤ artifact 句柄与下一步
                        if let Some(id) = spilled_id {
                            truncated.push_str(&format!(
                                "\n[Full grep output saved as artifact {id}. Inspect via `read(path=\"artifact://{id}\", keyword=\"<keyword>\")`.]"
                            ));
                        }
                        truncated
                    } else {
                        let body =
                            if timed_out && a.output_mode == OutputMode::Content && matches > 10 {
                                lines
                                    .iter()
                                    .map(|l| clip_line_chars(l, 160))
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            } else {
                                full_out
                            };
                        let mut parts: Vec<String> = Vec::new();
                        if !status_lines.is_empty() {
                            parts.push(status_lines.join("\n"));
                        }
                        parts.push(body);
                        // ④ 排除披露
                        if let Some(badge) = sensitive_badge.as_deref() {
                            parts.push(badge.to_string());
                        }
                        // ⑤ 下一步（永远最后一行）
                        match completeness {
                            ScanCompleteness::Cancelled => {
                                parts.push(
                                    "Next: re-run the search with a narrower `path`/`glob`."
                                        .to_string(),
                                );
                            }
                            ScanCompleteness::TimedOut { .. } => {
                                if !hint.is_empty() {
                                    parts.push(hint);
                                }
                                parts.push(
                                    "Next: narrow `path`/`glob` to confirm; use output_mode=\"files_with_matches\" for a full file list."
                                        .to_string(),
                                );
                            }
                            ScanCompleteness::WalkCap { max_entries } => {
                                if !hint.is_empty() {
                                    parts.push(hint);
                                }
                                parts.push(format!(
                                    "[Walk cap reached ({max_entries} entries). Next: narrow `path` or `glob` for complete results.]"
                                ));
                            }
                            ScanCompleteness::Complete | ScanCompleteness::MaxResultsCap { .. } => {
                                if !hint.is_empty() {
                                    parts.push(hint);
                                }
                            }
                        }
                        parts.join("\n")
                    }
                };
                if offset > 0 || truncated_by_max_results.is_some() {
                    out.push_str(&format!(
                        "\n[Paging: offset={offset}, returned {matches}; next offset={} with the same search args.]",
                        offset + matches
                    ));
                }
                if let Some(note) = recovered {
                    out = format!("{note}\n{out}");
                }
                ok(out)
            }
            Err(_) => err("grep: search task failed".to_string()),
        }
    }
}

const GREP_SHAPE: &str = r#"{"pattern":"<regex>","path":"<dir>"}"#;

fn parse_grep_args(args: &str) -> Result<(Args, Option<String>), crate::tool_feedback::ParamError> {
    if let Ok(a) = parse_tool_args::<Args>("grep", args, GREP_SHAPE) {
        if !a.pattern.trim().is_empty() {
            return Ok((a, None));
        }
    }
    let mut v: Value = serde_json::from_str(args).unwrap_or_else(|_| json!({}));
    let note = recover_pattern_into(&mut v);
    let dumped = serde_json::to_string(&v).unwrap_or_else(|_| args.to_string());
    match parse_tool_args::<Args>("grep", &dumped, GREP_SHAPE) {
        Ok(a) if !a.pattern.trim().is_empty() => Ok((a, note)),
        _ => parse_tool_args::<Args>("grep", args, GREP_SHAPE).map(|a| (a, None)),
    }
}

/// Weak models put `pattern`/`path` inside `description` as
/// `[Constraint: path: foo.cs, pattern: Bar]` (or only `pattern:`) instead of
/// JSON fields. Recover both so grep does not bounce with `missing_field`.
fn recover_pattern_into(v: &mut Value) -> Option<String> {
    let obj = v.as_object_mut()?;
    let constraint = obj
        .get("description")
        .and_then(|p| p.as_str())
        .map(extract_constraint_fields)
        .unwrap_or_default();

    let mut recovered_from = Vec::new();
    let has_pattern = obj
        .get("pattern")
        .and_then(|p| p.as_str())
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if !has_pattern {
        let mut found: Option<(String, String)> = None;
        for key in ["query", "regex", "search", "q"] {
            if let Some(s) = obj
                .get(key)
                .and_then(|p| p.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                found = Some((key.to_string(), s.to_string()));
                break;
            }
        }
        if found.is_none() {
            if let Some(p) = constraint.pattern.clone() {
                found = Some(("description".into(), p));
            }
        }
        if let Some((src, pat)) = found {
            obj.insert("pattern".into(), Value::String(pat.clone()));
            recovered_from.push(format!("pattern←{src}({pat})"));
        }
    }

    let has_path = obj
        .get("path")
        .and_then(|p| p.as_str())
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if !has_path {
        if let Some(p) = constraint.path.clone() {
            obj.insert("path".into(), Value::String(p.clone()));
            recovered_from.push(format!("path←description({p})"));
        }
    }

    let has_glob = obj
        .get("glob")
        .and_then(|p| p.as_str())
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if !has_glob {
        if let Some(g) = constraint.glob.clone() {
            obj.insert("glob".into(), Value::String(g));
        }
    }

    if recovered_from.is_empty() {
        return None;
    }
    let pat = obj
        .get("pattern")
        .and_then(|p| p.as_str())
        .unwrap_or("<regex>");
    let path = obj.get("path").and_then(|p| p.as_str()).unwrap_or("<dir>");
    Some(format!(
        "[grep: recovered {} — next call use {{\"pattern\":\"{pat}\",\"path\":\"{path}\"}}]",
        recovered_from.join(", ")
    ))
}

#[derive(Default)]
struct ConstraintFields {
    pattern: Option<String>,
    path: Option<String>,
    glob: Option<String>,
}

fn extract_constraint_fields(desc: &str) -> ConstraintFields {
    let mut out = ConstraintFields::default();
    for key in ["pattern", "query", "regex", "path", "glob"] {
        if let Some(val) = extract_constraint_value(desc, key) {
            match key {
                "pattern" | "query" | "regex" if out.pattern.is_none() => {
                    out.pattern = Some(val);
                }
                "path" if out.path.is_none() => out.path = Some(val),
                "glob" if out.glob.is_none() => out.glob = Some(val),
                _ => {}
            }
        }
    }
    out
}

fn extract_constraint_value(desc: &str, key: &str) -> Option<String> {
    let lower = desc.to_ascii_lowercase();
    let needle = format!("{key}:");
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find(&needle) {
        let abs = search_from + rel;
        let boundary_ok = abs == 0
            || desc.as_bytes()[abs - 1].is_ascii_whitespace()
            || matches!(desc.as_bytes()[abs - 1], b'[' | b',' | b'{' | b'(');
        if !boundary_ok {
            search_from = abs + 1;
            continue;
        }
        let rest = desc[abs + needle.len()..].trim_start();
        let end = next_constraint_field_start(rest);
        let raw = rest.get(..end).unwrap_or(rest);
        let val = raw
            .trim()
            .trim_end_matches([']', '}', ')'])
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .trim();
        if !val.is_empty() {
            return Some(val.to_string());
        }
        search_from = abs + 1;
    }
    None
}

/// End of a Constraint value: next `, <known-key>:` or closing bracket.
fn next_constraint_field_start(rest: &str) -> usize {
    const KEYS: &[&str] = &["pattern:", "query:", "regex:", "path:", "glob:", "search:"];
    let mut cut = rest
        .find(']')
        .or_else(|| rest.find('}'))
        .unwrap_or(rest.len());
    for (i, ch) in rest.char_indices() {
        if i >= cut {
            break;
        }
        if ch != ',' {
            continue;
        }
        let after = rest[i + 1..].trim_start();
        let after_l = after.to_ascii_lowercase();
        if KEYS.iter().any(|k| after_l.starts_with(k)) {
            cut = i;
            break;
        }
    }
    cut
}

/// Shape of a grep result that filled the display window. The hint tells the
/// model which strategy to switch to instead of blindly raising `max_results`.
struct GrepOverflow<'a> {
    matches: usize,
    max: usize,
    lines: &'a [String],
    mode: OutputMode,
    timed_out: bool,
    byte_overflow: bool,
    include_ignored: bool,
    include_logs: bool,
    has_context: bool,
    root: Option<&'a Path>,
    working_dir: Option<&'a Path>,
    search_secs: u64,
}

fn grep_overflow_hint(o: &GrepOverflow<'_>) -> String {
    let mut files: Vec<&str> = Vec::new();
    for line in o.lines {
        if let Some(path) = grep_match_path(line) {
            if !files.contains(&path) {
                files.push(path);
            }
        }
    }
    let file_count = files.len();
    let first = files.first().copied().unwrap_or("<file>");
    let mut broad_scan = String::new();
    if o.include_ignored {
        broad_scan.push_str(
            " include_ignored=true expanded the scan to build artifacts/caches/dependencies; narrow path/glob to keep it focused.",
        );
    }
    if o.include_logs {
        broad_scan.push_str(
            " include_logs=true expanded the scan to log files; narrow path/glob (e.g. path=\"logs\") to keep it focused.",
        );
    }

    if o.timed_out {
        let mut disable = String::new();
        if o.include_ignored {
            disable.push_str(", set include_ignored=false");
        }
        if o.include_logs {
            disable.push_str(", set include_logs=false");
        }
        if let (Some(root), Some(wd)) = (o.root, o.working_dir) {
            return format_search_timeout_hint(
                root,
                wd,
                o.search_secs,
                "`path`/`glob`",
                &disable,
                o.include_ignored,
            );
        }
        return format!(
            "[Search timed out ({}s); narrow `path`/`glob`{disable}.]",
            o.search_secs
        );
    }

    if o.byte_overflow {
        if file_count <= 1 {
            return format!(
                "[Output exceeded the byte budget in {first}. Next: grep(path=\"{first}\", max_results=50) or read(path=\"{first}\", keyword=\"...\", upward=20, downward=60); use output_mode=\"count\" to gauge volume.]{broad_scan}"
            );
        }
        return format!(
            "[Output exceeded the byte budget across {file_count} files. Next: switch output_mode to \"files_with_matches\" or \"count\", then grep one path at a time; remove -C context if not needed.]{broad_scan}"
        );
    }

    if o.matches < o.max {
        return String::new();
    }

    let mode_hint = match o.mode {
        OutputMode::FilesWithMatches => {
            "The file list itself hit the cap; narrow path/glob or use output_mode=\"count\"."
        }
        OutputMode::Count => {
            "The count rows hit the cap; narrow path/glob or add a more specific pattern."
        }
        OutputMode::Content if file_count <= 1 => "",
        OutputMode::Content if file_count <= 3 => {
            "Next: switch output_mode=\"files_with_matches\" or \"count\", then grep one path at a time."
        }
        OutputMode::Content => {
            "Next: switch output_mode=\"files_with_matches\", pick 1-2 paths, and narrow with path/glob."
        }
    };

    let content_hint = if o.mode == OutputMode::Content && file_count <= 1 {
        format!(
            "Next: grep(path=\"{first}\", max_results=50) or read(path=\"{first}\", keyword=\"...\", upward=20, downward=60) for a focused window."
        )
    } else {
        mode_hint.to_string()
    };
    let context_hint = if o.has_context {
        " Drop -C context if not needed."
    } else {
        ""
    };
    format!(
        "[Output window full: {} matches across {file_count} files. {content_hint}{context_hint}{broad_scan}]",
        o.matches
    )
}

/// When content mode blows the byte display budget, return a file-list summary plus a
/// short prefix of matches. Raising `max_results` cannot increase this byte cap.
fn truncate_grep_output(
    lines: &[String],
    mode: OutputMode,
    hint: &str,
    max_bytes: usize,
) -> String {
    let mut files: Vec<String> = Vec::new();
    for line in lines {
        if let Some(path) = grep_match_path(line) {
            if !files.iter().any(|f| f == path) {
                files.push(path.to_string());
            }
        }
    }
    let mut summary = if hint.is_empty() {
        format!(
            "[Content exceeded {}KiB ({} output lines across {} files).]\nFiles with matches:\n",
            max_bytes / 1024,
            lines.len(),
            files.len()
        )
    } else {
        format!("{hint}\nFiles with matches:\n")
    };
    const FILE_LIST_CAP: usize = 80;
    for f in files.iter().take(FILE_LIST_CAP) {
        summary.push_str(f);
        summary.push('\n');
    }
    if files.len() > FILE_LIST_CAP {
        summary.push_str(&format!("… +{} more files\n", files.len() - FILE_LIST_CAP));
    }
    if mode == OutputMode::FilesWithMatches {
        return summary;
    }
    summary.push_str("\nFirst matches (byte-capped):\n");
    let budget = max_bytes.saturating_sub(summary.len().saturating_add(80));
    let mut body = String::new();
    for line in lines {
        if body.len().saturating_add(line.len()).saturating_add(1) > budget {
            break;
        }
        body.push_str(line);
        body.push('\n');
    }
    summary.push_str(&body);
    summary
}

/// Best-effort path extraction from a grep output line (`(path, is_context)`):
/// - `path:12:text` (match -> `is_context = false`)
/// - `path-12-text` (context -> `is_context = true`)
/// - `path: 3 matches` (count) / `path` (files_with_matches)
fn grep_line_path_and_kind(line: &str) -> Option<(&str, bool)> {
    if line == "--" || line.is_empty() {
        return None;
    }
    if let Some(idx) = line.find(": ") {
        if line[idx + 2..].contains("match") {
            return Some((&line[..idx], false));
        }
    }
    for (i, ch) in line.char_indices() {
        if ch != ':' && ch != '-' {
            continue;
        }
        let rest = &line[i + 1..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            continue;
        }
        let after = rest.get(digits..).unwrap_or("");
        match (ch, after.chars().next()) {
            (':', Some(':')) | (':', None) => return Some((&line[..i], false)),
            ('-', Some('-')) => return Some((&line[..i], true)),
            _ => {}
        }
    }
    Some((line, false))
}

fn grep_match_path(line: &str) -> Option<&str> {
    grep_line_path_and_kind(line).map(|(p, _)| p)
}

/// Content mode 分页：跳过前 `offset` 个匹配行及其上下文，保留后续匹配与上下文。
fn skip_grep_content_matches(lines: &[String], offset: usize) -> Vec<String> {
    if offset == 0 {
        return lines.to_vec();
    }
    let mut out = Vec::new();
    let mut seen_matches = 0usize;
    let mut keeping = false;
    for line in lines {
        if line == "--" {
            if keeping {
                out.push(line.clone());
            }
            continue;
        }
        let is_match = grep_line_path_and_kind(line).is_some_and(|(_, is_ctx)| !is_ctx);
        if is_match {
            seen_matches += 1;
            if seen_matches > offset {
                keeping = true;
            }
        }
        if keeping {
            out.push(line.clone());
        }
    }
    out
}

/// Returns (formatted match+context lines, match count, files searched). Stops once
/// `max` matches are collected. Each file is searched by a STREAMING searcher (never
/// loads the whole file into memory; `heap_limit` caps the per-line buffer), so a huge
/// file — or a huge single line — can't OOM the process.
/// Ripgrep-style glob: `*.rs` matches at any depth; `src/**/*.rs` is path-relative.
fn grep_glob_matches(rel: &Path, matcher: &GlobMatcher, pattern: &str) -> bool {
    // WalkBuilder on a single-file root yields that file; strip_prefix is empty, and
    // `*.rs` would otherwise match nothing. An explicitly named file always searches.
    if rel.as_os_str().is_empty() {
        return true;
    }
    if matcher.is_match(rel) {
        return true;
    }
    if !pattern.contains('/') && !pattern.contains('\\') {
        if let Some(name) = rel.file_name() {
            return matcher.is_match(Path::new(name));
        }
    }
    false
}

/// Content check for a zero-match visibility hint. Only `.codegraphignore`
/// noise files reach this helper; sensitive files are never read for a hint.
fn file_matches_pattern(matcher: &RegexMatcher, path: &Path) -> bool {
    const MAX_HINT_FILE_BYTES: u64 = 2 * 1024 * 1024;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() > MAX_HINT_FILE_BYTES {
        return false;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    if bytes.contains(&0) {
        return false;
    }
    matcher.is_match(&bytes).unwrap_or(false)
}

/// UTF-8 安全单行字符裁剪（超出 `max_chars` 追加 `...`）。
fn clip_line_chars(line: &str, max_chars: usize) -> String {
    if line.chars().count() <= max_chars {
        return line.to_string();
    }
    let truncated: String = line.chars().take(max_chars).collect();
    format!("{truncated}...")
}

/// N3 自适应双模降级渲染：当宽泛匹配超过直通线（默认 20 KiB / 小窗 16 KiB）时，
/// 完整结果写入当前会话 `ArtifactStore`（不打 `.pin`），上下文仅返回高信噪比
/// 「状态行（含扫描完整性标记）+ 按文件计数分布表（最多 30 文件 / 3 KiB）+ 样本（最多 8 行 / 2 KiB / 单行 160 字符）+ 排除角标 + artifact:// 句柄与下一步」。
#[allow(clippy::too_many_arguments)]
fn render_adaptive_grep_summary(
    lines: &[String],
    full_out: &str,
    matches: usize,
    files_searched: usize,
    inline_budget_bytes: usize,
    completeness: ScanCompleteness,
    truncated_by_max_results: Option<usize>,
    sensitive_badge: Option<&str>,
    store: Option<&ArtifactStore>,
) -> String {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for line in lines {
        if let Some((path, is_context)) = grep_line_path_and_kind(line) {
            if !is_context {
                *counts.entry(path).or_insert(0) += 1;
            }
        }
    }
    let mut by_count: Vec<(&str, usize)> = counts.into_iter().collect();
    by_count.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));

    const MAX_DIST_FILES: usize = 30;
    const MAX_DIST_BYTES: usize = 3 * 1024;
    const MAX_SAMPLE_LINES: usize = 8;
    const MAX_SAMPLE_BYTES: usize = 2 * 1024;
    const MAX_SAMPLE_LINE_CHARS: usize = 160;
    let total_files = by_count.len();
    let total_kb = (full_out.len() + 512) / 1024;
    let budget_kb = inline_budget_bytes / 1024;

    let mut completeness_tag = match completeness {
        ScanCompleteness::Complete => "scan complete".to_string(),
        ScanCompleteness::TimedOut { secs } => format!(
            "partial scan: timed out after {secs}s after {files_searched} files, remainder unscanned; results are not ordered by relevance"
        ),
        ScanCompleteness::WalkCap { max_entries } => format!(
            "partial scan: walk entry cap reached ({max_entries} entries), remainder unscanned; results are not ordered by relevance"
        ),
        ScanCompleteness::Cancelled => format!(
            "partial scan: cancelled after {files_searched} files, remainder unscanned"
        ),
        ScanCompleteness::MaxResultsCap { max_results } => format!(
            "partial scan: truncated at max_results={max_results}, remainder unscanned"
        ),
    };
    if !matches!(completeness, ScanCompleteness::MaxResultsCap { .. }) {
        if let Some(max_results) = truncated_by_max_results {
            completeness_tag.push_str(&format!("; truncated at max_results={max_results}"));
        }
    }

    let mut out = format!(
        "[Broad grep result ({matches} matches across {total_files} files, ~{total_kb} KiB > {budget_kb} KiB inline budget; {completeness_tag}).]\n\
         Matches by file:\n"
    );
    let mut dist_bytes = 0usize;
    let mut dist_shown = 0usize;
    for (file, cnt) in by_count.iter().take(MAX_DIST_FILES) {
        let row = format!("  {file}: {cnt}\n");
        if dist_shown > 0 && dist_bytes + row.len() > MAX_DIST_BYTES {
            break;
        }
        out.push_str(&row);
        dist_bytes += row.len();
        dist_shown += 1;
    }
    if total_files > dist_shown {
        out.push_str(&format!(
            "  ... (+{} more files; use output_mode=\"files_with_matches\" for the full file list)\n",
            total_files - dist_shown
        ));
    }

    out.push_str("\nSample matches:\n");
    let mut sample_bytes = 0usize;
    let mut shown_lines = 0usize;
    for line in lines.iter().take(MAX_SAMPLE_LINES) {
        let truncated = clip_line_chars(line, MAX_SAMPLE_LINE_CHARS);
        if shown_lines > 0 && sample_bytes + truncated.len() + 1 > MAX_SAMPLE_BYTES {
            break;
        }
        out.push_str(&truncated);
        out.push('\n');
        sample_bytes += truncated.len() + 1;
        shown_lines += 1;
    }
    if lines.len() > shown_lines {
        out.push_str(&format!(
            "... (+{} more lines)\n",
            lines.len() - shown_lines
        ));
    }

    // ④ 排除披露（位于 ⑤ 下一步之前）
    if let Some(badge) = sensitive_badge {
        out.push('\n');
        out.push_str(badge);
    }

    // ⑤ artifact 句柄与下一步（永远在末尾）
    if let Some(id) = store.and_then(|s| s.put(full_out.as_bytes()).ok()) {
        out.push_str(&format!(
            "\n[Full grep output saved as artifact {id}. Inspect via `read(path=\"artifact://{id}\", keyword=\"<keyword>\")`.]\n\
             Next: use output_mode=\"files_with_matches\" for a full file list, or narrow `path`/`glob`."
        ));
    } else {
        out.push_str(
            "\nNext: use output_mode=\"files_with_matches\" for a full file list, narrow `path`/`glob`, or run `grep(path=\"<file>\")` on a specific file.",
        );
    }
    out
}

/// 未显式传入 `glob` 过滤时按扩展名免 `open()` 直接跳过编译产物/多媒体/压缩包等明显二进制文件，
/// 防止扫描 `target/` 或大资源目录时把 20s 全耗在打开 `.rlib`/`.rmeta`/`.pdb` 等文件上。
fn is_known_binary_extension(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "rlib"
            | "rmeta"
            | "pdb"
            | "exe"
            | "dll"
            | "lib"
            | "obj"
            | "o"
            | "a"
            | "so"
            | "dylib"
            | "class"
            | "pyc"
            | "pyo"
            | "wasm"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "ico"
            | "bmp"
            | "pdf"
            | "zip"
            | "tar"
            | "gz"
            | "7z"
            | "xz"
            | "zst"
            | "woff"
            | "woff2"
            | "ttf"
            | "otf"
            | "mp3"
            | "mp4"
            | "mov"
            | "sqlite"
            | "db"
    )
}

#[allow(clippy::too_many_arguments)]
fn search(
    root: &std::path::Path,
    matcher: &RegexMatcher,
    max: usize,
    before_ctx: usize,
    after_ctx: usize,
    output_mode: OutputMode,
    base: &std::path::Path,
    glob_filter: Option<&(GlobMatcher, String)>,
    include_ignored: bool,
    include_logs: bool,
    deadline: Instant,
    cancel: Option<&tokio_util::sync::CancellationToken>,
    display_line_chars: usize,
) -> (Vec<String>, usize, usize, bool, WalkReport) {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;

    struct SharedGrepState {
        out: Vec<String>,
        match_count: usize,
    }

    let shared = Mutex::new(SharedGrepState {
        out: Vec::new(),
        match_count: 0,
    });
    let global_matches = AtomicUsize::new(0);
    let files_searched = AtomicUsize::new(0);
    let timed_out = AtomicBool::new(false);

    let report = for_each_project_entry_parallel(
        root,
        base,
        false,
        include_ignored,
        include_logs,
        None,
        cancel,
        || {
            SearcherBuilder::new()
                .line_number(true)
                .before_context(before_ctx)
                .after_context(after_ctx)
                // Treat NUL-containing files as binary and stop (ripgrep-standard). Non-UTF-8
                // text is searched lossily rather than skipped, so ASCII patterns still match in
                // e.g. a GBK-encoded file (the old whole-file read skipped those entirely).
                .binary_detection(BinaryDetection::quit(b'\x00'))
                // Absolute memory guard: cap the per-file line buffer so a single huge line
                // (minified bundle / one-line log) can't grow the buffer without bound.
                .heap_limit(Some(MAX_LINE_BUF_BYTES))
                .build()
        },
        |searcher, entry| {
            if Instant::now() >= deadline {
                timed_out.store(true, Ordering::Relaxed);
                return ignore::WalkState::Quit;
            }
            let current_global = global_matches.load(Ordering::Acquire);
            if current_global >= max {
                return ignore::WalkState::Quit;
            }
            let path = entry.path();
            if !path.is_file() {
                return ignore::WalkState::Continue;
            }
            if let Some((glob, pat)) = glob_filter {
                let rel = path.strip_prefix(root).unwrap_or(path);
                if !grep_glob_matches(rel, glob, pat) {
                    return ignore::WalkState::Continue;
                }
            } else if is_known_binary_extension(path) {
                return ignore::WalkState::Continue;
            }
            // Log contents are high-cost and high-noise. `include_logs=true` / `include_ignored=true`
            // / explicit log path or `glob="*.log"` opens them.
            if !include_logs
                && path
                    .extension()
                    .map(|x| x.eq_ignore_ascii_case("log"))
                    .unwrap_or(false)
            {
                return ignore::WalkState::Continue;
            }
            files_searched.fetch_add(1, Ordering::Relaxed);

            let rel = crate::pathnorm::to_display(path.strip_prefix(base).unwrap_or(path));
            let local_budget = max.saturating_sub(current_global).max(1);
            let mut file_out = Vec::new();
            let mut file_sink_matches = 0usize;
            let mut file_matches = 0usize;
            {
                let mut sink = GrepSink {
                    rel: &rel,
                    out: &mut file_out,
                    match_count: &mut file_sink_matches,
                    max: local_budget,
                    output_mode,
                    file_matches: &mut file_matches,
                    display_line_chars,
                };
                // io / binary / decode errors ⇒ skip the file (same as the old read failure).
                let _ = searcher.search_path(matcher, path, &mut sink);
            }
            if file_matches == 0 {
                return ignore::WalkState::Continue;
            }

            let Ok(mut guard) = shared.lock() else {
                return ignore::WalkState::Quit;
            };
            if guard.match_count >= max {
                return ignore::WalkState::Quit;
            }
            let remaining = max - guard.match_count;
            match output_mode {
                OutputMode::FilesWithMatches => {
                    guard.out.extend(file_out.into_iter().take(1));
                    guard.match_count += 1;
                }
                OutputMode::Count => {
                    let counted = file_matches.min(remaining);
                    guard.out.push(format!("{}: {} matches", rel, counted));
                    guard.match_count += counted;
                }
                OutputMode::Content => {
                    if file_sink_matches <= remaining {
                        guard.out.extend(file_out);
                        guard.match_count += file_sink_matches;
                    } else {
                        // 按剩余额度裁剪，保持与串行 GrepSink 一致的 max_results 精确上限。
                        let mut kept = 0usize;
                        for line in file_out {
                            let is_match_line =
                                grep_line_path_and_kind(&line).is_some_and(|(_, is_ctx)| !is_ctx);
                            if is_match_line {
                                if kept >= remaining {
                                    break;
                                }
                                kept += 1;
                            }
                            guard.out.push(line);
                        }
                        guard.match_count += kept;
                    }
                }
            }
            global_matches.store(guard.match_count, Ordering::Release);
            if guard.match_count >= max {
                ignore::WalkState::Quit
            } else {
                ignore::WalkState::Continue
            }
        },
    );

    let state = shared.into_inner().unwrap_or(SharedGrepState {
        out: Vec::new(),
        match_count: 0,
    });
    (
        state.out,
        state.match_count,
        files_searched.load(Ordering::Relaxed),
        timed_out.load(Ordering::Relaxed),
        report,
    )
}

/// Render a raw line (bytes from the searcher) for display: strip the trailing line
/// ending, lossily decode, and truncate an over-long (e.g. minified) line.
fn render_line(bytes: &[u8], display_line_chars: usize) -> String {
    let cow = String::from_utf8_lossy(bytes);
    let line = cow.strip_suffix('\n').unwrap_or(&cow);
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.chars().count() > display_line_chars {
        line.chars().take(display_line_chars).collect::<String>() + "…"
    } else {
        line.to_string()
    }
}

/// Sink that formats each match/context line:
/// - OutputMode::Content: `rel:num:content` for a match, `rel-num-content` for context, `--` between non-contiguous groups.
/// - OutputMode::FilesWithMatches: pushes `rel` once, stops file search immediately.
/// - OutputMode::Count: tallies matches in the file.
struct GrepSink<'a> {
    rel: &'a str,
    out: &'a mut Vec<String>,
    match_count: &'a mut usize,
    max: usize,
    output_mode: OutputMode,
    file_matches: &'a mut usize,
    display_line_chars: usize,
}

impl<'a> Sink for GrepSink<'a> {
    type Error = std::io::Error;

    fn matched(&mut self, _s: &Searcher, mat: &SinkMatch<'_>) -> Result<bool, std::io::Error> {
        *self.file_matches += 1;
        match self.output_mode {
            OutputMode::FilesWithMatches => {
                self.out.push(self.rel.to_string());
                *self.match_count += 1;
                Ok(false) // stop searching this file immediately upon 1st match
            }
            OutputMode::Count => {
                *self.match_count += 1;
                Ok(*self.match_count < self.max)
            }
            OutputMode::Content => {
                let n = mat.line_number().unwrap_or(0);
                self.out.push(format!(
                    "{}:{n}:{}",
                    self.rel,
                    render_line(mat.bytes(), self.display_line_chars)
                ));
                *self.match_count += 1;
                Ok(*self.match_count < self.max) // stop this file at the cap
            }
        }
    }

    fn context(&mut self, _s: &Searcher, ctx: &SinkContext<'_>) -> Result<bool, std::io::Error> {
        if self.output_mode == OutputMode::Content {
            let n = ctx.line_number().unwrap_or(0);
            self.out.push(format!(
                "{}-{n}-{}",
                self.rel,
                render_line(ctx.bytes(), self.display_line_chars)
            ));
        }
        Ok(true)
    }

    fn context_break(&mut self, _s: &Searcher) -> Result<bool, std::io::Error> {
        if self.output_mode == OutputMode::Content {
            self.out.push("--".to_string());
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::tool::ToolContext;
    use tokio_util::sync::CancellationToken;

    fn ctx(dir: &std::path::Path) -> ToolContext {
        ToolContext {
            working_dir: dir.to_path_buf(),
            cancel: CancellationToken::new(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            requester: None,
        }
    }

    #[tokio::test]
    async fn grep_offset_paginates_matches_with_next_hint() {
        let d = tempfile::tempdir().unwrap();
        let body = (1..=12)
            .map(|i| format!("hit_{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(d.path().join("a.txt"), body).unwrap();
        let tool = GrepTool::new();

        let r1 = tool
            .execute(
                r#"{"pattern":"hit_","path":"a.txt","max_results":4}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r1.is_error, "{}", r1.content);
        assert!(
            r1.content.contains("hit_1") && r1.content.contains("hit_4"),
            "{}",
            r1.content
        );
        assert!(!r1.content.contains("hit_5"), "{}", r1.content);
        assert!(r1.content.contains("next offset=4"), "{}", r1.content);

        let r2 = tool
            .execute(
                r#"{"pattern":"hit_","path":"a.txt","max_results":4,"offset":4}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r2.is_error, "{}", r2.content);
        assert!(
            r2.content.contains("hit_5") && r2.content.contains("hit_8"),
            "{}",
            r2.content
        );
        assert!(!r2.content.contains("hit_1"), "{}", r2.content);
        assert!(!r2.content.contains("hit_9"), "{}", r2.content);
        assert!(r2.content.contains("next offset=8"), "{}", r2.content);

        let r3 = tool
            .execute(
                r#"{"pattern":"hit_","path":"a.txt","max_results":4,"offset":8}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r3.is_error, "{}", r3.content);
        assert!(
            r3.content.contains("hit_9") && r3.content.contains("hit_12"),
            "{}",
            r3.content
        );
    }

    #[tokio::test]
    async fn finds_matches_with_line_numbers() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("a.rs"),
            "fn main() {\n    let TODO = 1;\n    other();\n}\n",
        )
        .unwrap();
        let r = GrepTool::new()
            .execute(r#"{"pattern":"TODO","path":"."}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("a.rs:2:"), "{}", r.content);
    }

    /// 不存在的目录路径直接报错并附带最近存在目录提示，不再向上扩大搜索父目录。
    #[tokio::test]
    async fn missing_directory_path_errors_with_nearest_directory_hint() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("app")).unwrap();
        std::fs::write(d.path().join("app/build.gradle"), "dependencies { Serial }").unwrap();
        let r = GrepTool::new()
            .execute(
                r#"{"pattern":"Serial","path":"app/src/main/java"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r.is_error,
            "missing dir path must error instead of searching ancestor dir: {}",
            r.content
        );
        assert!(r.content.contains("does not exist"), "{}", r.content);
        assert!(
            r.content.contains("Nearest existing directory") && r.content.contains("build.gradle"),
            "{}",
            r.content
        );
        assert!(
            !r.content.contains("dependencies { Serial }"),
            "{}",
            r.content
        );
    }

    /// 缺失路径即使工作区内存在同名文件也直接报错，保持与 read/glob 一致的边界。
    #[tokio::test]
    async fn missing_file_path_errors_even_with_same_named_entry_elsewhere() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("nested/deep")).unwrap();
        std::fs::write(d.path().join("nested/deep/target.ts"), "NEEDLE here\n").unwrap();
        let r = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE","path":"target.ts"}"#, &ctx(d.path()))
            .await;
        assert!(
            r.is_error,
            "missing file path must error instead of jumping elsewhere: {}",
            r.content
        );
        assert!(r.content.contains("does not exist"), "{}", r.content);
        assert!(!r.content.contains("NEEDLE here"), "{}", r.content);
    }

    /// 工作区之外的落空路径不兜底（即使工作区内有同名目录也不得跨仓替换）：保留原有报错语义。
    #[tokio::test]
    async fn missing_path_outside_the_workspace_still_errors() {
        let root = tempfile::tempdir().unwrap();
        let ws = root.path().join("jeikcode");
        std::fs::create_dir_all(ws.join("src/tools")).unwrap();
        std::fs::write(ws.join("src/tools/dummy.rs"), "pub fn ask_user() {}\n").unwrap();

        let missing_ext = root.path().join("opencode/packages/opencode/src/tools");
        let args = serde_json::json!({
            "pattern": "ask_user",
            "path": missing_ext.to_string_lossy()
        })
        .to_string();
        let r = GrepTool::new().execute(&args, &ctx(&ws)).await;
        assert!(
            r.is_error,
            "external missing path must error even when workspace has same-named 'tools' dir: {}",
            r.content
        );
        assert!(r.content.contains("does not exist"), "{}", r.content);
        assert!(
            !r.content.contains("dummy.rs"),
            "must not search workspace: {}",
            r.content
        );
    }

    /// 明确带扩展名的工作区内单文件路径缺失（且无唯一同名条目）时，直接报错并列出同级目录，
    /// 不再自动退回父目录把其他文件（如 `ar.ts`）的命中当成成功返回。
    #[tokio::test]
    async fn missing_explicit_file_path_errors_instead_of_searching_parent_dir() {
        let d = tempfile::tempdir().unwrap();
        let locales = d.path().join("webui/src/locales");
        std::fs::create_dir_all(&locales).unwrap();
        std::fs::write(locales.join("ar.ts"), "Explore Strategy\n").unwrap();
        std::fs::write(locales.join("de.ts"), "Explore Strategy\n").unwrap();

        let r = GrepTool::new()
            .execute(
                r#"{"pattern":"Explore Strategy","path":"webui/src/locales/en.ts"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r.is_error,
            "missing explicit file must error instead of returning sibling matches: {}",
            r.content
        );
        assert!(r.content.contains("path does not exist"), "{}", r.content);
        assert!(
            r.content.contains("Nearest existing directory") && r.content.contains("ar.ts"),
            "should surface nearest directory entries for quick recovery: {}",
            r.content
        );
        assert!(
            !r.content
                .contains("searched from the nearest existing directory"),
            "{}",
            r.content
        );
    }

    // Issue #722 parity (v2): weak models send max_results/context as a string ("50")
    // or float (50.0 / "3.0") instead of an integer; the args must still deserialize.
    #[test]
    fn args_accept_lenient_numeric_max_results_and_context() {
        let a: Args = serde_json::from_str(r#"{"pattern":"x","max_results":"50","context":3.0}"#)
            .expect("string max_results + float context must deserialize");
        assert_eq!(a.max_results, Some(50));
        assert_eq!(a.context, Some(3));

        let b: Args = serde_json::from_str(r#"{"pattern":"x","max_results":"50.0"}"#)
            .expect("float-string max_results must deserialize");
        assert_eq!(b.max_results, Some(50));
    }

    #[tokio::test]
    async fn smart_case_is_insensitive_for_lowercase_pattern() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "Hello World\n").unwrap();
        let r = GrepTool::new()
            .execute(r#"{"pattern":"hello"}"#, &ctx(d.path()))
            .await;
        assert!(r.content.contains("a.txt:1:"), "{}", r.content);
    }

    #[tokio::test]
    async fn zero_matches_is_success() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "nothing here\n").unwrap();
        let r = GrepTool::new()
            .execute(r#"{"pattern":"absent_xyz"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "zero matches must be a success: {}", r.content);
        assert!(r.content.contains("No matches found"), "{}", r.content);
    }

    #[tokio::test]
    async fn default_literal_matches_parenthesis_while_explicit_invalid_regex_errors() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "value = foo(bar)\n").unwrap();
        // 默认字面量模式下，未转义的 `foo(bar` 直接按文本命中。
        let literal = GrepTool::new()
            .execute(r#"{"pattern":"foo(bar"}"#, &ctx(d.path()))
            .await;
        assert!(!literal.is_error, "{}", literal.content);
        assert!(literal.content.contains("a.txt:1:"), "{}", literal.content);

        // 显式开启 is_regex=true 时，非法正则直接报错而不再静默退回字面量。
        let regex_err = GrepTool::new()
            .execute(r#"{"pattern":"foo(bar","is_regex":true}"#, &ctx(d.path()))
            .await;
        assert!(
            regex_err.is_error,
            "explicit invalid regex must error: {}",
            regex_err.content
        );
        assert!(
            regex_err.content.contains("invalid regex"),
            "{}",
            regex_err.content
        );
        assert!(
            regex_err.content.contains("is_regex=false"),
            "{}",
            regex_err.content
        );
    }

    #[tokio::test]
    async fn code_symbols_with_parentheses_and_brackets_matched_by_default() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("code.rs"),
            "if status.is_success() {\n    let val = arr[0];\n}\n",
        )
        .unwrap();

        // 1. 默认精确字面量：带圆括号的代码调用绝不被捕获组吞掉
        let r1 = GrepTool::new()
            .execute(r#"{"pattern":"status.is_success()"}"#, &ctx(d.path()))
            .await;
        assert!(!r1.is_error, "{}", r1.content);
        assert!(r1.content.contains("code.rs:1:"), "{}", r1.content);

        // 2. 默认精确字面量：带方括号的数组索引绝不被字符集匹配误杀
        let r2 = GrepTool::new()
            .execute(r#"{"pattern":"arr[0]"}"#, &ctx(d.path()))
            .await;
        assert!(!r2.is_error, "{}", r2.content);
        assert!(r2.content.contains("code.rs:2:"), "{}", r2.content);
    }

    #[tokio::test]
    async fn auto_fallback_to_regex_when_literal_misses() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("log.rs"), "let log_fatal_error = true;\n").unwrap();

        // 未显式传 is_regex，但 pattern 包含明显的 .* 正则语法，字面量搜空后自动静默自愈
        let r = GrepTool::new()
            .execute(r#"{"pattern":"log.*error"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("log.rs:1:"), "{}", r.content);
    }

    #[tokio::test]
    async fn lenient_bool_deserialization_test() {
        let a: Args =
            serde_json::from_str(r#"{"pattern":"x","is_regex":"true","case_insensitive":"false"}"#)
                .expect("string booleans must deserialize smoothly");
        assert_eq!(a.is_regex, Some(true));
        assert_eq!(a.case_insensitive, Some(false));
    }

    #[tokio::test]
    async fn context_lines_are_marked_and_groups_separated() {
        let d = tempfile::tempdir().unwrap();
        // 10 lines, matches on line 2 and line 8 → two non-contiguous groups at context 1.
        let content = (1..=10)
            .map(|i| match i {
                2 => "NEEDLE two".to_string(),
                8 => "NEEDLE eight".to_string(),
                _ => format!("line {i}"),
            })
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(d.path().join("f.txt"), content + "\n").unwrap();
        let r = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE","context":1}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        // Match lines use `:`, context lines use `-`.
        assert!(
            r.content.contains("f.txt:2:NEEDLE two"),
            "match line: {}",
            r.content
        );
        assert!(
            r.content.contains("f.txt-1-line 1"),
            "before-context: {}",
            r.content
        );
        assert!(
            r.content.contains("f.txt-3-line 3"),
            "after-context: {}",
            r.content
        );
        assert!(
            r.content.contains("f.txt:8:NEEDLE eight"),
            "second match: {}",
            r.content
        );
        // Non-contiguous groups are separated by `--`.
        assert!(
            r.content.contains("\n--\n"),
            "group separator: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn searches_a_large_file_via_streaming_not_whole_read() {
        let d = tempfile::tempdir().unwrap();
        // ~3 MB of filler + one match near the end. The streaming searcher finds it
        // WITHOUT a whole-file `read_to_string` (which was the OOM/freeze risk).
        let mut big = "filler line\n".repeat(250_000); // ~3 MB
        big.push_str("HAYSTACK_NEEDLE at the end\n");
        std::fs::write(d.path().join("big.txt"), big).unwrap();
        let r = GrepTool::new()
            .execute(r#"{"pattern":"HAYSTACK_NEEDLE"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(
            r.content.contains("big.txt:250001:HAYSTACK_NEEDLE"),
            "{}",
            r.content
        );
    }

    #[tokio::test]
    async fn giant_single_line_file_is_skipped_not_buffered_whole() {
        let d = tempfile::tempdir().unwrap();
        // One line LARGER than the heap cap (e.g. a minified bundle). The searcher errors
        // on it and skips it, instead of buffering the whole line into memory (the OOM case).
        let mut giant = String::from("NEEDLE ");
        giant.push_str(&"x".repeat(MAX_LINE_BUF_BYTES + 1024)); // > cap, no newline
        std::fs::write(d.path().join("min.js"), &giant).unwrap();
        std::fs::write(d.path().join("ok.txt"), "NEEDLE\n").unwrap();
        let r = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "grep must not error/hang on a giant line");
        assert!(
            r.content.contains("ok.txt:1:"),
            "normal match found: {}",
            &r.content[..r.content.len().min(120)]
        );
        assert!(
            !r.content.contains("min.js"),
            "over-cap single-line file must be skipped"
        );
    }

    #[tokio::test]
    async fn capped_message_counts_matches_not_output_rows() {
        let d = tempfile::tempdir().unwrap();
        // 3 scattered matches at context 3 → ~23 output ROWS but only 3 MATCHES.
        let lines: Vec<String> = (1..=30)
            .map(|i| {
                if i % 10 == 5 {
                    format!("HIT {i}")
                } else {
                    format!("line {i}")
                }
            })
            .collect();
        std::fs::write(d.path().join("f.txt"), lines.join("\n") + "\n").unwrap();
        // max_results 10: output rows (23) >= 10 but matches (3) < 10 → must NOT report capped.
        let r = GrepTool::new()
            .execute(
                r#"{"pattern":"HIT","max_results":10,"context":3}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            r.content.matches("HIT").count(),
            3,
            "exactly 3 matches: {}",
            r.content
        );
        assert!(
            !r.content.contains("Results capped"),
            "false 'capped' with only 3<10 matches: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn skips_binary_files() {
        let d = tempfile::tempdir().unwrap();
        // A NUL byte ⇒ binary ⇒ the searcher quits and reports nothing for it.
        std::fs::write(d.path().join("blob"), b"\x00 NEEDLE inside binary\n").unwrap();
        std::fs::write(d.path().join("text.txt"), "NEEDLE\n").unwrap();
        let r = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE"}"#, &ctx(d.path()))
            .await;
        assert!(
            r.content.contains("text.txt:1:"),
            "text match: {}",
            r.content
        );
        assert!(
            !r.content.contains("blob"),
            "binary file must be skipped: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn skips_gitignored_and_build_dirs() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("target")).unwrap();
        std::fs::write(d.path().join("target/junk.rs"), "NEEDLE\n").unwrap();
        std::fs::write(d.path().join("keep.rs"), "NEEDLE\n").unwrap();
        let r = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE"}"#, &ctx(d.path()))
            .await;
        assert!(r.content.contains("keep.rs:1:"), "{}", r.content);
        assert!(
            !r.content.contains("junk.rs"),
            "target/ should be skipped: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn finds_gitignored_upload_store() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".git")).unwrap();
        std::fs::write(
            d.path().join(".gitignore"),
            ".jeikcode_store/\nhidden.txt\n",
        )
        .unwrap();
        std::fs::write(d.path().join("hidden.txt"), "NEEDLE hidden\n").unwrap();
        std::fs::write(d.path().join("keep.rs"), "NEEDLE keep\n").unwrap();
        std::fs::create_dir_all(d.path().join(".jeikcode_store")).unwrap();
        std::fs::write(
            d.path().join(".jeikcode_store/upload.txt"),
            "NEEDLE upload\n",
        )
        .unwrap();
        let r = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("keep.rs"), "{}", r.content);
        // N4: 默认遵循 `.gitignore`（隐藏 hidden.txt），有命中时不无谓扫描 `.jeikcode_store`
        assert!(
            !r.content.contains("hidden.txt"),
            ".gitignore must filter ignored files by default: {}",
            r.content
        );
        // 显式指向 `.jeikcode_store` 或 0 命中兜底可搜到上传附件
        let store_direct = GrepTool::new()
            .execute(
                r#"{"pattern":"NEEDLE","path":".jeikcode_store"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            store_direct.content.contains("upload.txt"),
            "explicit path=.jeikcode_store must search upload store: {}",
            store_direct.content
        );
        let zero_fallback = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE upload"}"#, &ctx(d.path()))
            .await;
        assert!(
            zero_fallback.content.contains("upload.txt"),
            "zero-match fallback must search upload store: {}",
            zero_fallback.content
        );
        // `include_ignored=true` 穿透 `.gitignore`
        let ignored_open = GrepTool::new()
            .execute(
                r#"{"pattern":"NEEDLE","include_ignored":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            ignored_open.content.contains("hidden.txt"),
            "include_ignored=true must penetrate .gitignore: {}",
            ignored_open.content
        );
    }

    #[tokio::test]
    async fn codegraphignore_filters_and_include_ignored_bypasses_it() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".codegraphignore"), "noise.txt\n").unwrap();
        std::fs::write(d.path().join("noise.txt"), "NEEDLE noise\n").unwrap();
        std::fs::write(d.path().join("keep.rs"), "NEEDLE keep\n").unwrap();

        let default = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE"}"#, &ctx(d.path()))
            .await;
        assert!(default.content.contains("keep.rs"), "{}", default.content);
        assert!(
            !default.content.contains("noise.txt"),
            "codegraphignore must filter noise by default: {}",
            default.content
        );

        let unfiltered = GrepTool::new()
            .execute(
                r#"{"pattern":"NEEDLE","include_ignored":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            unfiltered.content.contains("noise.txt"),
            "include_ignored must bypass codegraphignore: {}",
            unfiltered.content
        );
    }

    #[tokio::test]
    async fn project_jeikcode_noise_filters_and_include_ignored_opens_it() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".jeikcode")).unwrap();
        std::fs::write(
            d.path().join(".jeikcode").join(".codegraphignore"),
            "noise.txt\n",
        )
        .unwrap();
        std::fs::write(d.path().join("noise.txt"), "NEEDLE noise\n").unwrap();
        std::fs::write(d.path().join("keep.rs"), "NEEDLE keep\n").unwrap();

        let default = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE"}"#, &ctx(d.path()))
            .await;
        assert!(default.content.contains("keep.rs"), "{}", default.content);
        assert!(
            !default.content.contains("noise.txt"),
            "project .jeikcode noise must filter grep: {}",
            default.content
        );

        let opened = GrepTool::new()
            .execute(
                r#"{"pattern":"NEEDLE","include_ignored":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            opened.content.contains("noise.txt"),
            "include_ignored must open project .jeikcode noise: {}",
            opened.content
        );
    }

    #[tokio::test]
    async fn project_jeikcode_sensitive_filters_by_default() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".jeikcode")).unwrap();
        std::fs::write(
            d.path().join(".jeikcode").join(".codegraphignore.graph"),
            "secret.txt\n",
        )
        .unwrap();
        std::fs::write(d.path().join("secret.txt"), "NEEDLE secret\n").unwrap();
        std::fs::write(d.path().join("keep.rs"), "NEEDLE keep\n").unwrap();

        let default = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE"}"#, &ctx(d.path()))
            .await;
        assert!(default.content.contains("keep.rs"), "{}", default.content);
        // 敏感文件内容绝不被搜索，末尾仅附零路径泄露的下限计数与规则来源
        assert!(
            !default.content.contains("NEEDLE secret"),
            "project .jeikcode sensitive file content must not be searched: {}",
            default.content
        );
        assert!(
            !default.content.contains("secret.txt"),
            "sensitive filename must never leak into tool output: {}",
            default.content
        );
        assert!(
            default
                .content
                .contains("Excluded by policy: at least 1 sensitive path(s)")
                && default.content.contains(".codegraphignore.graph"),
            "must append path-free sensitive count and rule source: {}",
            default.content
        );

        let ignored_only = GrepTool::new()
            .execute(
                r#"{"pattern":"NEEDLE","include_ignored":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            !ignored_only.content.contains("NEEDLE secret")
                && !ignored_only.content.contains("secret.txt"),
            "include_ignored must never search or leak sensitive paths: {}",
            ignored_only.content
        );

        // `include_sensitive` 已彻底删除：原始 JSON 传入未知键必须 fail-closed 忽略。
        let legacy_flag = GrepTool::new()
            .execute(
                r#"{"pattern":"NEEDLE","include_sensitive":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            !legacy_flag.content.contains("NEEDLE secret")
                && !legacy_flag.content.contains("secret.txt"),
            "removed include_sensitive key must fail closed: {}",
            legacy_flag.content
        );
    }

    #[tokio::test]
    async fn workspace_jeikcode_rule_applies_to_subdir_search() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".jeikcode")).unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        std::fs::write(
            d.path().join(".jeikcode").join(".codegraphignore"),
            "src/noise.txt\n",
        )
        .unwrap();
        std::fs::write(d.path().join("src/noise.txt"), "NEEDLE noise\n").unwrap();
        std::fs::write(d.path().join("src/keep.rs"), "NEEDLE keep\n").unwrap();

        let r = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE","path":"src"}"#, &ctx(d.path()))
            .await;
        assert!(r.content.contains("keep.rs"), "{}", r.content);
        assert!(
            !r.content.contains("noise.txt"),
            "workspace .jeikcode rules must apply to subdir searches: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn project_jeikcode_rule_overrides_root_noise_rule() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".codegraphignore"), "*.generated.txt\n").unwrap();
        std::fs::create_dir_all(d.path().join(".jeikcode")).unwrap();
        std::fs::write(
            d.path().join(".jeikcode").join(".codegraphignore"),
            "!keep.generated.txt\n",
        )
        .unwrap();
        std::fs::write(d.path().join("keep.generated.txt"), "NEEDLE keep\n").unwrap();
        std::fs::write(d.path().join("other.generated.txt"), "NEEDLE other\n").unwrap();

        let r = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE"}"#, &ctx(d.path()))
            .await;
        assert!(r.content.contains("keep.generated.txt"), "{}", r.content);
        assert!(
            !r.content.contains("other.generated.txt"),
            "root rule must still hide other.generated.txt: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn nested_codegraphignore_whitelist_reopens_parent_rule() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("sub")).unwrap();
        std::fs::write(d.path().join(".codegraphignore"), "sub/noise.txt\n").unwrap();
        std::fs::write(
            d.path().join("sub").join(".codegraphignore"),
            "!noise.txt\n",
        )
        .unwrap();
        std::fs::write(d.path().join("sub/noise.txt"), "NEEDLE noise\n").unwrap();
        std::fs::write(d.path().join("sub/keep.rs"), "NEEDLE keep\n").unwrap();

        let r = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE","path":"sub"}"#, &ctx(d.path()))
            .await;
        assert!(r.content.contains("keep.rs"), "{}", r.content);
        assert!(
            r.content.contains("noise.txt"),
            "nested whitelist must re-open the parent rule: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn searches_hidden_dotfiles_by_default() {
        let d = tempfile::tempdir().unwrap();
        // Non-credential dotfile: sensitive paths remain hard-excluded below.
        std::fs::write(d.path().join(".hidden-notes"), "NEEDLE dotfile\n").unwrap();
        let r = GrepTool::new()
            .execute(
                r#"{"pattern":"NEEDLE","include_ignored":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r.content.contains(".hidden-notes"),
            "grep must search hidden files by default: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn zero_match_hints_codegraphignore() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".codegraphignore"), "noise.txt\n").unwrap();
        std::fs::write(d.path().join("noise.txt"), "NEEDLE_NOISE\n").unwrap();

        let noise = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE_NOISE"}"#, &ctx(d.path()))
            .await;
        assert!(
            noise.content.contains("No matches found"),
            "{}",
            noise.content
        );
        assert!(
            noise.content.contains("Search ignore hint"),
            "noise zero-match must guide include_ignored: {}",
            noise.content
        );
        assert!(
            noise.content.contains("include_ignored=true"),
            "{}",
            noise.content
        );

        // Regex mode must also drive the hint through the real matcher.
        let regex = GrepTool::new()
            .execute(
                r#"{"pattern":"NEEDLE_\\w+","is_regex":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            regex.content.contains("Search ignore hint"),
            "regex zero-match must use the same hint path: {}",
            regex.content
        );

        // A pattern that does not occur in the ignored file must NOT produce
        // the ignore hint: the response stays the ordinary zero-match message.
        let unrelated = GrepTool::new()
            .execute(r#"{"pattern":"NO_SUCH_TOKEN_ANYWHERE"}"#, &ctx(d.path()))
            .await;
        assert!(
            !unrelated.content.contains("Search ignore hint"),
            "unrelated zero-match must keep the plain message: {}",
            unrelated.content
        );
    }

    #[tokio::test]
    async fn zero_match_hints_sensitive_paths() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".codegraphignore.graph"), ".env\n.env.*\n").unwrap();
        std::fs::write(d.path().join(".env.local"), "SECRET_TOKEN\n").unwrap();

        let sensitive = GrepTool::new()
            .execute(r#"{"pattern":"SECRET_TOKEN"}"#, &ctx(d.path()))
            .await;
        assert!(
            sensitive
                .content
                .contains("Excluded by policy: at least 1 sensitive path(s)")
                && sensitive.content.contains(".codegraphignore.graph"),
            "sensitive zero-match must explain the hard exclusion with count + rule: {}",
            sensitive.content
        );
        assert!(
            !sensitive.content.contains(".env.local"),
            "sensitive zero-match must never leak sensitive filenames: {}",
            sensitive.content
        );
        assert!(
            sensitive.content.contains("read"),
            "sensitive hint must point to approval-based read: {}",
            sensitive.content
        );
        assert!(
            !sensitive
                .content
                .contains("retry with include_ignored=true"),
            "sensitive files must not be offered through include_ignored: {}",
            sensitive.content
        );

        let still_hidden = GrepTool::new()
            .execute(
                r#"{"pattern":"SECRET_TOKEN","include_ignored":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            still_hidden
                .content
                .contains("Excluded by policy: at least 1 sensitive path(s)")
                && !still_hidden.content.contains(".env.local"),
            "include_ignored must not expose sensitive files or paths: {}",
            still_hidden.content
        );
    }

    #[tokio::test]
    async fn logs_are_default_skipped_and_include_logs_opens_them() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("logs")).unwrap();
        std::fs::write(d.path().join("logs/app.log"), "NEEDLE_LOG\n").unwrap();
        std::fs::write(d.path().join("keep.rs"), "NEEDLE_LOG\n").unwrap();

        let default = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE_LOG"}"#, &ctx(d.path()))
            .await;
        assert!(default.content.contains("keep.rs"), "{}", default.content);
        assert!(
            !default.content.contains("logs/app.log"),
            "log files are default-excluded from grep: {}",
            default.content
        );

        // C5: `include_logs` 已并入 `include_ignored`，且显式 `path="logs"` / `glob="*.log"` 也可直接打开日志。
        let ignored = GrepTool::new()
            .execute(
                r#"{"pattern":"NEEDLE_LOG","include_ignored":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            ignored.content.contains("logs/app.log"),
            "include_ignored=true must open log files: {}",
            ignored.content
        );

        let by_glob = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE_LOG","glob":"*.log"}"#, &ctx(d.path()))
            .await;
        assert!(
            by_glob.content.contains("logs/app.log"),
            "explicit glob=*.log must auto-open log files: {}",
            by_glob.content
        );

        let opened = GrepTool::new()
            .execute(
                r#"{"pattern":"NEEDLE_LOG","include_logs":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            opened.content.contains("logs/app.log"),
            "legacy include_logs alias must still open log files: {}",
            opened.content
        );
    }

    #[tokio::test]
    async fn zero_match_hints_logs() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("logs")).unwrap();
        std::fs::write(d.path().join("logs/app.log"), "NEEDLE_LOG\n").unwrap();
        std::fs::write(d.path().join(".codegraphignore.graph"), ".env\n.env.*\n").unwrap();
        std::fs::write(d.path().join(".env.local"), "SECRET\n").unwrap();

        let r = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE_LOG"}"#, &ctx(d.path()))
            .await;
        assert!(r.content.contains("No matches found"), "{}", r.content);
        assert!(
            r.content.contains("Log search hint"),
            "zero-match must explain the default log exclusion: {}",
            r.content
        );
        assert!(
            r.content.contains("include_ignored=true") && r.content.contains("glob=\"*.log\""),
            "{}",
            r.content
        );
        assert!(
            r.content
                .contains("Excluded by policy: at least 1 sensitive path(s)")
                && !r.content.contains(".env.local"),
            "sensitive and log hints must coexist without leaking sensitive paths: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn sensitive_paths_are_unconditionally_skipped_and_fail_closed_on_removed_flags() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".codegraphignore.graph"), ".env\n.env.*\n").unwrap();
        std::fs::write(d.path().join(".env.local"), "NEEDLE_SECRET\n").unwrap();
        std::fs::write(d.path().join("keep.rs"), "NEEDLE_SECRET\n").unwrap();

        let default = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE_SECRET"}"#, &ctx(d.path()))
            .await;
        assert!(default.content.contains("keep.rs"), "{}", default.content);
        assert!(
            !default.content.contains(".env.local"),
            "sensitive files and filenames must never appear in grep output: {}",
            default.content
        );
        assert!(
            default
                .content
                .contains("Excluded by policy: at least 1 sensitive path(s)")
                && default.content.contains(".codegraphignore.graph"),
            "trailing sensitive badge must report lower-bound count and rule source: {}",
            default.content
        );

        for raw_args in [
            r#"{"pattern":"NEEDLE_SECRET","include_sensitive":true}"#,
            r#"{"pattern":"NEEDLE_SECRET","show_sensitive":true}"#,
            r#"{"pattern":"NEEDLE_SECRET","include_filtered_sensitive":true}"#,
        ] {
            let attempt = GrepTool::new().execute(raw_args, &ctx(d.path())).await;
            assert!(
                !attempt.content.contains(".env.local"),
                "removed flag {raw_args} must fail closed and never open or leak sensitive files: {}",
                attempt.content
            );
        }
    }

    #[tokio::test]
    async fn uncapped_sensitive_count_tracks_beyond_five_without_leaking_paths() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".codegraphignore.graph"), ".env\n.env.*\n").unwrap();
        for i in 1..=8 {
            std::fs::write(d.path().join(format!(".env.s{i}")), "SECRET_VAL\n").unwrap();
        }
        std::fs::write(d.path().join("keep.rs"), "PUBLIC_HIT\n").unwrap();

        let hit = GrepTool::new()
            .execute(r#"{"pattern":"PUBLIC_HIT"}"#, &ctx(d.path()))
            .await;
        assert!(
            hit.content
                .contains("Excluded by policy: at least 8 sensitive path(s)"),
            "uncapped atomic counter must report all 8 skipped sensitive files: {}",
            hit.content
        );
        for i in 1..=8 {
            assert!(
                !hit.content.contains(&format!(".env.s{i}")),
                "sensitive filename .env.s{i} must never appear: {}",
                hit.content
            );
        }

        let zero = GrepTool::new()
            .execute(r#"{"pattern":"NO_MATCH_ANYWHERE"}"#, &ctx(d.path()))
            .await;
        assert!(
            zero.content
                .contains("Excluded by policy: at least 8 sensitive path(s)"),
            "zero-match must also report uncapped count >= 8: {}",
            zero.content
        );
        for i in 1..=8 {
            assert!(
                !zero.content.contains(&format!(".env.s{i}")),
                "zero-match must never leak .env.s{i}: {}",
                zero.content
            );
        }
    }

    #[test]
    fn adaptive_summary_propagates_completeness_and_tightens_sample_budget() {
        let lines: Vec<String> = (0..15)
            .map(|i| format!("src/file_{i}.rs:10:{}", "x".repeat(220)))
            .collect();
        let full_out = lines.join("\n");

        let timed_out = render_adaptive_grep_summary(
            &lines,
            &full_out,
            15,
            120,
            20 * 1024,
            ScanCompleteness::TimedOut { secs: 10 },
            None,
            Some("[Excluded by policy (partial scan): at least 2 sensitive path(s) skipped.]"),
            None,
        );
        assert!(
            timed_out.contains("partial scan: timed out after 10s after 120 files"),
            "timed-out degraded summary must carry partial marker: {timed_out}"
        );
        assert!(
            timed_out.contains("not ordered by relevance"),
            "timed-out summary must warn about traversal ordering: {timed_out}"
        );
        assert!(
            timed_out.contains("output_mode=\"files_with_matches\""),
            "summary must recommend files_with_matches: {timed_out}"
        );
        // 样本区限制最多 8 行且单行不超过 160 字符 + "..."
        let sample_section = timed_out
            .split("Sample matches:\n")
            .nth(1)
            .unwrap()
            .split("\n[Excluded by policy")
            .next()
            .unwrap();
        let sample_rows: Vec<&str> = sample_section
            .lines()
            .filter(|l| l.starts_with("src/file_"))
            .collect();
        assert!(
            sample_rows.len() <= 8,
            "samples must be capped at 8 lines, got {}",
            sample_rows.len()
        );
        assert!(
            sample_rows.iter().all(|l| l.chars().count() <= 163),
            "each sample line must clip to 160 chars + '...': {sample_rows:?}"
        );
        // 槽位顺序：④ 排除角标必须在 ⑤ Next: 之前
        let badge_pos = timed_out.find("[Excluded by policy").unwrap();
        let next_pos = timed_out.rfind("Next:").unwrap();
        assert!(
            badge_pos < next_pos,
            "slot order must place Next: last: {timed_out}"
        );

        let capped = render_adaptive_grep_summary(
            &lines,
            &full_out,
            200,
            40,
            20 * 1024,
            ScanCompleteness::MaxResultsCap { max_results: 200 },
            Some(200),
            None,
            None,
        );
        assert!(capped.contains("truncated at max_results=200"), "{capped}");

        let complete = render_adaptive_grep_summary(
            &lines,
            &full_out,
            15,
            15,
            20 * 1024,
            ScanCompleteness::Complete,
            None,
            None,
            None,
        );
        assert!(
            complete.contains("scan complete") && !complete.contains("partial scan"),
            "{complete}"
        );
    }

    #[tokio::test]
    async fn max_results_cap_marks_truncation_and_files_with_matches_bypasses_distribution_table() {
        let d = tempfile::tempdir().unwrap();
        for f in 0..8 {
            let mut body = String::new();
            for line in 0..30 {
                body.push_str(&format!(
                    "needle_cap_{f}_{line}: {}\n",
                    "payload_chunk_".repeat(10)
                ));
            }
            std::fs::write(d.path().join(format!("m_{f}.rs")), body).unwrap();
        }

        let capped = GrepTool::new()
            .execute(
                r#"{"pattern":"needle_cap_","max_results":3}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            capped
                .content
                .contains("[Truncated at max_results=3: stopped after 3 matches (remaining files unscanned).]"),
            "max_results early stop must explicitly disclose truncation: {}",
            capped.content
        );

        let files_mode = GrepTool::new()
            .with_inline_budget_bytes(1024)
            .execute(
                r#"{"pattern":"needle_cap_","output_mode":"files_with_matches"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            files_mode.content.contains("8 files with matches:")
                && !files_mode.content.contains("Matches by file:"),
            "files_with_matches must bypass Content distribution-table degradation: {}",
            files_mode.content
        );
    }

    #[tokio::test]
    async fn zero_match_s1_three_tier_disclosure_and_s2_single_file() {
        // Tier 1: 顶层含非敏感硬跳过目录 + 忽略目录 + 敏感目录（敏感目录绝不点名）
        let d1 = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d1.path().join(".git")).unwrap();
        std::fs::create_dir_all(d1.path().join(".jeikcode")).unwrap();
        std::fs::create_dir_all(d1.path().join("target")).unwrap();
        std::fs::create_dir_all(d1.path().join("node_modules")).unwrap();
        std::fs::create_dir_all(d1.path().join("dist")).unwrap();
        std::fs::create_dir_all(d1.path().join(".ssh")).unwrap();
        std::fs::write(d1.path().join(".ssh/id_rsa"), "PRIVATE").unwrap();
        std::fs::write(d1.path().join(".codegraphignore.graph"), ".ssh/\n").unwrap();
        std::fs::create_dir_all(d1.path().join("src")).unwrap();
        std::fs::write(d1.path().join("src/main.rs"), "fn main() {}\n").unwrap();

        let r1 = GrepTool::new()
            .execute(r#"{"pattern":"NO_SUCH_SYMBOL"}"#, &ctx(d1.path()))
            .await;
        assert!(r1.content.contains("scan complete"), "{}", r1.content);
        assert!(
            r1.content.contains("Not searched at '.'")
                && r1.content.contains("hard-skipped (.git, .jeikcode)")
                && r1.content.contains("ignored (dist, node_modules, target)"),
            "S1 Tier 1 must list all non-sensitive skipped/ignored 1st-level dirs: {}",
            r1.content
        );
        assert!(
            !r1.content.contains(".ssh") && !r1.content.contains("id_rsa"),
            "S1 Tier 1 must never disclose sensitive dir/file names: {}",
            r1.content
        );
        assert!(
            r1.content.contains("Excluded by policy: at least"),
            "sensitive count badge must still be present: {}",
            r1.content
        );

        // Tier 2a: 无跳过目录且 <= 15 项 -> 紧凑 1 行 Entries（不含敏感文件）
        let d2 = tempfile::tempdir().unwrap();
        std::fs::write(d2.path().join("a.rs"), "fn a() {}\n").unwrap();
        std::fs::write(d2.path().join("b.rs"), "fn b() {}\n").unwrap();
        std::fs::write(d2.path().join(".env"), "SECRET=1\n").unwrap();
        let r2 = GrepTool::new()
            .execute(r#"{"pattern":"NO_SUCH_SYMBOL"}"#, &ctx(d2.path()))
            .await;
        assert!(
            r2.content.contains("[Entries (2): a.rs, b.rs]"),
            "S1 Tier 2a must list compact non-sensitive entries: {}",
            r2.content
        );
        assert!(
            !r2.content.contains(".env"),
            "S1 Tier 2a must never expose .env in Entries: {}",
            r2.content
        );

        // Tier 2b: 无跳过目录且 > 15 项 -> 仅附 1 句 read(..., offset=1) 引导
        let d3 = tempfile::tempdir().unwrap();
        for i in 0..18 {
            std::fs::write(d3.path().join(format!("file_{i:02}.rs")), "fn x() {}\n").unwrap();
        }
        let r3 = GrepTool::new()
            .execute(r#"{"pattern":"NO_SUCH_SYMBOL"}"#, &ctx(d3.path()))
            .await;
        assert!(
            r3.content
                .contains("Use read(path=\".\", offset=1) to inspect directory entries.")
                && !r3.content.contains("file_17.rs"),
            "S1 Tier 2b must guide read paging without dumping >15 files: {}",
            r3.content
        );

        // S2: 单文件 0 命中 -> 不附目录探测或跳过披露
        let r_file = GrepTool::new()
            .execute(
                r#"{"pattern":"NO_SUCH_SYMBOL","path":"a.rs"}"#,
                &ctx(d2.path()),
            )
            .await;
        assert!(
            r_file.content.contains("(file scanned completely)")
                && !r_file.content.contains("[Entries")
                && !r_file.content.contains("Not searched"),
            "S2 single-file zero-match must stay minimal: {}",
            r_file.content
        );
    }

    #[test]
    fn clip_line_chars_caps_at_160_utf8_safely() {
        let short = "src/a.rs:1:hello";
        assert_eq!(clip_line_chars(short, 160), short);

        let long_cjk = format!("src/a.rs:1:{}", "中".repeat(200));
        let clipped = clip_line_chars(&long_cjk, 160);
        assert!(clipped.ends_with("..."));
        assert_eq!(clipped.chars().count(), 163);
    }

    #[test]
    fn grep_overflow_hint_shapes() {
        let many_files = vec![
            "a.rs:1:needle".to_string(),
            "b.rs:1:needle".to_string(),
            "c.rs:1:needle".to_string(),
        ];
        let many = grep_overflow_hint(&GrepOverflow {
            matches: 3,
            max: 3,
            lines: &many_files,
            mode: OutputMode::Content,
            timed_out: false,
            byte_overflow: false,
            include_ignored: false,
            include_logs: false,
            has_context: false,
            root: None,
            working_dir: None,
            search_secs: 20,
        });
        assert!(many.contains("files_with_matches"), "{many}");

        let one_file = vec!["a.rs:1:needle".to_string(), "a.rs:2:needle".to_string()];
        let single = grep_overflow_hint(&GrepOverflow {
            matches: 2,
            max: 2,
            lines: &one_file,
            mode: OutputMode::Content,
            timed_out: false,
            byte_overflow: false,
            include_ignored: false,
            include_logs: false,
            has_context: false,
            root: None,
            working_dir: None,
            search_secs: 20,
        });
        assert!(single.contains("read(path=\"a.rs\""), "{single}");

        let byte = grep_overflow_hint(&GrepOverflow {
            matches: 10,
            max: 200,
            lines: &many_files,
            mode: OutputMode::Content,
            timed_out: false,
            byte_overflow: true,
            include_ignored: true,
            include_logs: true,
            has_context: true,
            root: None,
            working_dir: None,
            search_secs: 20,
        });
        assert!(byte.contains("byte budget"), "{byte}");
        assert!(byte.contains("include_ignored=true"), "{byte}");
        assert!(byte.contains("include_logs=true"), "{byte}");

        let ws = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(ws.path().join("crates")).unwrap();
        std::fs::create_dir_all(ws.path().join("webui")).unwrap();
        let timeout = grep_overflow_hint(&GrepOverflow {
            matches: 0,
            max: 200,
            lines: &[],
            mode: OutputMode::Content,
            timed_out: true,
            byte_overflow: false,
            include_ignored: false,
            include_logs: false,
            has_context: false,
            root: Some(ws.path()),
            working_dir: Some(ws.path()),
            search_secs: 20,
        });
        assert!(timeout.contains("timed out (20s)"), "{timeout}");
        assert!(
            timeout.contains("narrow `path`/`glob`")
                && timeout.contains("Subdirs: crates, webui")
                && timeout.contains("offset=1"),
            "{timeout}"
        );
        assert!(
            !timeout.contains("code_explore") && !timeout.contains("`rg`"),
            "normal dir timeout must omit code_explore and rg: {timeout}"
        );

        let target_dir = ws.path().join("target");
        std::fs::create_dir_all(target_dir.join("debug")).unwrap();
        std::fs::create_dir_all(target_dir.join("doc")).unwrap();
        let ignored_timeout = grep_overflow_hint(&GrepOverflow {
            matches: 0,
            max: 200,
            lines: &[],
            mode: OutputMode::Content,
            timed_out: true,
            byte_overflow: false,
            include_ignored: false,
            include_logs: false,
            has_context: false,
            root: Some(&target_dir),
            working_dir: Some(ws.path()),
            search_secs: 20,
        });
        assert!(
            ignored_timeout.contains("ignored dir")
                && ignored_timeout.contains("Subdirs: debug, doc")
                && ignored_timeout.contains("offset=1")
                && ignored_timeout.contains("`rg`"),
            "ignored dir timeout should suggest subdirs, read paging, and rg fallback: {ignored_timeout}"
        );
        assert!(
            !ignored_timeout.contains("code_explore"),
            "{ignored_timeout}"
        );

        let files_only = ws.path().join("target/deps_files");
        std::fs::create_dir_all(&files_only).unwrap();
        std::fs::write(files_only.join("a.txt"), "x").unwrap();
        let files_hint = super::super::list_first_level_subdirs_suffix(&files_only, 15);
        assert!(
            !files_hint.contains("Subdirs:") && files_hint.contains("offset=1"),
            "files-only dir should still offer read paging hint: {files_hint}"
        );
    }

    #[tokio::test]
    async fn glob_restricts_files_at_any_depth() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        std::fs::write(d.path().join("src/a.rs"), "NEEDLE rust\n").unwrap();
        std::fs::write(d.path().join("src/a.txt"), "NEEDLE text\n").unwrap();
        std::fs::write(d.path().join("top.rs"), "NEEDLE top\n").unwrap();
        let r = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE","glob":"*.rs"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("a.rs"), "{}", r.content);
        assert!(r.content.contains("top.rs"), "{}", r.content);
        assert!(
            !r.content.contains("a.txt"),
            "*.rs must not match .txt: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn default_context_is_zero() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("f.txt"), "line 1\nNEEDLE two\nline 3\n").unwrap();
        let r = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE"}"#, &ctx(d.path()))
            .await;
        assert!(r.content.contains("f.txt:2:NEEDLE two"), "{}", r.content);
        assert!(
            !r.content.contains("f.txt-1-") && !r.content.contains("f.txt-3-"),
            "default context must be 0: {}",
            r.content
        );
    }

    #[test]
    fn description_and_schema_steer_to_code_explore() {
        let tool = GrepTool::new();
        let d = tool.description();
        assert!(d.contains("Search file contents"), "{d}");
        let schema = GrepTool::new().parameters_schema();
        let pat = schema["properties"]["pattern"]["description"]
            .as_str()
            .unwrap_or("");
        assert!(pat.contains("regex pattern"), "{pat}");
    }

    #[tokio::test]
    async fn recovers_pattern_from_query_alias_and_constraint_description() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "首次运行 ok\n").unwrap();
        let r = GrepTool::new()
            .execute(
                r#"{"path":".","description":" [Constraint: pattern: 首次运行]"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("recovered"), "{}", r.content);
        assert!(r.content.contains("a.txt:1:"), "{}", r.content);

        let r2 = GrepTool::new()
            .execute(r#"{"path":".","query":"首次运行"}"#, &ctx(d.path()))
            .await;
        assert!(!r2.is_error, "{}", r2.content);
        assert!(r2.content.contains("query"), "{}", r2.content);

        // Weak-model payload: path+pattern both stuffed into description.
        std::fs::create_dir_all(d.path().join("Models/Service")).unwrap();
        std::fs::write(
            d.path().join("Models/Service/CustomerRelationService.cs"),
            "GetSalePostSettingData() {}\n",
        )
        .unwrap();
        let r3 = GrepTool::new()
            .execute(
                r#"{"description":" [Constraint: path: Models/Service/CustomerRelationService.cs, pattern: GetSalePostSettingData]"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r3.is_error, "{}", r3.content);
        assert!(
            r3.content.contains("GetSalePostSettingData"),
            "{}",
            r3.content
        );
        assert!(
            r3.content.contains("CustomerRelationService.cs"),
            "{}",
            r3.content
        );

        // Weak-model payload: pattern-only Constraint, no top-level pattern.
        std::fs::write(d.path().join("track.txt"), "positionTracking here\n").unwrap();
        let r4 = GrepTool::new()
            .execute(
                r#"{"description":" [Constraint: pattern: positionTracking]"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r4.is_error, "{}", r4.content);
        assert!(r4.content.contains("positionTracking"), "{}", r4.content);
    }

    #[tokio::test]
    async fn case_insensitive_flag_overrides_uppercase_pattern() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("file.txt"), "hello world\n").unwrap();

        // C5 smart-case: 纯小写不区分大小写，含大写字母精确区分大小写
        let r_lower = GrepTool::new()
            .execute(r#"{"pattern":"hello"}"#, &ctx(d.path()))
            .await;
        assert!(
            r_lower.content.contains("hello world"),
            "{}",
            r_lower.content
        );

        let r_upper = GrepTool::new()
            .execute(r#"{"pattern":"HELLO"}"#, &ctx(d.path()))
            .await;
        assert!(
            r_upper.content.contains("No matches found"),
            "smart-case must treat uppercase pattern as case-sensitive: {}",
            r_upper.content
        );

        // Explicit case_insensitive=true / alias "i" overrides smart-case:
        let r3 = GrepTool::new()
            .execute(r#"{"pattern":"HELLO","i":true}"#, &ctx(d.path()))
            .await;
        assert!(!r3.is_error, "{}", r3.content);
        assert!(r3.content.contains("hello world"), "{}", r3.content);
    }

    #[tokio::test]
    async fn grep_schema_10_params_and_adaptive_artifact_spill_over_20kib() {
        // C5: 9 个业务参数 + priority，保留 is_regex（只读工具不再暴露 require_prior_success）
        let tool = GrepTool::new();
        let schema = tool.parameters_schema();
        let props = schema["properties"].as_object().unwrap();
        assert_eq!(
            props.len(),
            10,
            "grep schema must expose 10 params: {props:?}"
        );
        for k in [
            "pattern",
            "path",
            "glob",
            "output_mode",
            "context",
            "max_results",
            "offset",
            "is_regex",
            "include_ignored",
            "priority",
        ] {
            assert!(props.contains_key(k), "missing {k}");
        }
        assert!(props.get("require_prior_success").is_none());
        let priority_args = r#"{"pattern":"x","priority":-3}"#;
        assert_eq!(tool.execution_priority(priority_args), -3);
        assert!(!tool.require_prior_success(r#"{"pattern":"x","require_prior_success":true}"#));

        // N3: > 20 KiB 自适应双模降级落盘 ArtifactStore，返回分布表 + 样本 + artifact:// 句柄
        let d = tempfile::tempdir().unwrap();
        let art_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ArtifactStore::new(art_dir.path()));
        for f in 0..5 {
            let mut body = String::new();
            for line in 0..40 {
                body.push_str(&format!(
                    "needle_token_line_{f}_{line}: {}\n",
                    "payload_data_".repeat(12)
                ));
            }
            std::fs::write(d.path().join(format!("mod_{f}.rs")), body).unwrap();
        }
        let grep = GrepTool::new()
            .with_artifact_store(Arc::clone(&store))
            .with_inline_budget_bytes(20 * 1024);
        let r = grep
            .execute(r#"{"pattern":"needle_token_line"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(
            r.content.contains("Matches by file:")
                && r.content.contains("Sample matches:")
                && r.content.contains("read(path=\"artifact://"),
            "broad grep > 20 KiB must degrade to distribution table + samples + artifact handle: {}",
            r.content
        );
        assert!(
            r.content.len() < 8 * 1024,
            "degraded summary must stay compact, got {} bytes",
            r.content.len()
        );
    }

    #[tokio::test]
    async fn broad_grep_with_context_over_inline_budget_degrades_to_artifact_summary() {
        let d = tempfile::tempdir().unwrap();
        let art_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ArtifactStore::new(art_dir.path()));
        for f in 0..4 {
            let mut body = String::new();
            for g in 0..10 {
                body.push_str(&format!("before_a_{f}_{g}: {}\n", "pad_".repeat(20)));
                body.push_str(&format!("before_b_{f}_{g}: {}\n", "pad_".repeat(20)));
                body.push_str(&format!("hit_ctx_needle_{f}_{g}: {}\n", "pad_".repeat(20)));
                body.push_str(&format!("after_a_{f}_{g}: {}\n", "pad_".repeat(20)));
                body.push_str(&format!("after_b_{f}_{g}: {}\n", "pad_".repeat(20)));
            }
            std::fs::write(d.path().join(format!("ctx_{f}.rs")), body).unwrap();
        }
        let grep = GrepTool::new()
            .with_artifact_store(Arc::clone(&store))
            .with_inline_budget_bytes(20 * 1024);
        let r = grep
            .execute(
                r#"{"pattern":"hit_ctx_needle","context":2}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(
            r.content.contains("Matches by file:")
                && r.content.contains("ctx_0.rs: 10")
                && r.content.contains("read(path=\"artifact://"),
            "broad grep with context > 0 must still degrade to summary + artifact handle and count true matches: {}",
            r.content
        );
        assert!(
            r.content.len() < 8 * 1024,
            "degraded context summary must stay compact, got {} bytes",
            r.content.len()
        );

        // 单文件显式精确搜索保留上下文直出窗口
        let single_file = d.path().join("ctx_0.rs");
        let r_single = grep
            .execute(
                &serde_json::json!({
                    "pattern": "hit_ctx_needle_0_0",
                    "path": single_file,
                    "context": 2
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;
        assert!(!r_single.is_error, "{}", r_single.content);
        assert!(
            !r_single.content.contains("Matches by file:")
                && r_single.content.contains("before_a_0_0")
                && r_single.content.contains("after_b_0_0"),
            "single-file context grep must keep inline context: {}",
            r_single.content
        );
    }

    #[tokio::test]
    async fn output_mode_files_with_matches() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "NEEDLE once\nNEEDLE twice\n").unwrap();
        std::fs::write(d.path().join("b.rs"), "no match\n").unwrap();
        std::fs::write(d.path().join("c.rs"), "NEEDLE here\n").unwrap();

        let r = GrepTool::new()
            .execute(
                r#"{"pattern":"NEEDLE","output_mode":"files_with_matches"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("2 files with matches:"), "{}", r.content);
        assert!(r.content.contains("a.rs"), "{}", r.content);
        assert!(r.content.contains("c.rs"), "{}", r.content);
        assert!(!r.content.contains("b.rs"), "{}", r.content);
        // Must NOT contain line content
        assert!(!r.content.contains("once"), "{}", r.content);
        assert!(!r.content.contains("twice"), "{}", r.content);
    }

    #[tokio::test]
    async fn type_filter_matches_file_type() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("app.rs"), "TOKEN\n").unwrap();
        std::fs::write(d.path().join("app.txt"), "TOKEN\n").unwrap();

        let r = GrepTool::new()
            .execute(r#"{"pattern":"TOKEN","type":"rust"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("app.rs"), "{}", r.content);
        assert!(!r.content.contains("app.txt"), "{}", r.content);
    }

    #[tokio::test]
    async fn type_filter_supports_extended_aliases() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("Program.cs"), "COMMON_MARKER\n").unwrap();
        std::fs::write(d.path().join("App.vue"), "COMMON_MARKER\n").unwrap();
        std::fs::write(d.path().join("Component.tsx"), "COMMON_MARKER\n").unwrap();
        std::fs::write(d.path().join("Service.java"), "COMMON_MARKER\n").unwrap();
        std::fs::write(d.path().join("main.c"), "COMMON_MARKER\n").unwrap();
        std::fs::write(d.path().join("index.js"), "COMMON_MARKER\n").unwrap();
        std::fs::write(d.path().join("ignore.txt"), "COMMON_MARKER\n").unwrap();

        // c# / cs
        let r_csharp = GrepTool::new()
            .execute(r#"{"pattern":"COMMON_MARKER","type":"c#"}"#, &ctx(d.path()))
            .await;
        assert!(
            r_csharp.content.contains("Program.cs"),
            "{}",
            r_csharp.content
        );
        assert!(
            !r_csharp.content.contains("App.vue"),
            "{}",
            r_csharp.content
        );

        // vue
        let r_vue = GrepTool::new()
            .execute(
                r#"{"pattern":"COMMON_MARKER","type":"vue"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r_vue.content.contains("App.vue"), "{}", r_vue.content);
        assert!(!r_vue.content.contains("Program.cs"), "{}", r_vue.content);

        // react (tsx/jsx/ts/js)
        let r_react = GrepTool::new()
            .execute(
                r#"{"pattern":"COMMON_MARKER","type":"react"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r_react.content.contains("Component.tsx"),
            "{}",
            r_react.content
        );
        assert!(
            !r_react.content.contains("Program.cs"),
            "{}",
            r_react.content
        );

        // java
        let r_java = GrepTool::new()
            .execute(
                r#"{"pattern":"COMMON_MARKER","type":"java"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r_java.content.contains("Service.java"),
            "{}",
            r_java.content
        );
        assert!(!r_java.content.contains("Program.cs"), "{}", r_java.content);

        // c
        let r_c = GrepTool::new()
            .execute(r#"{"pattern":"COMMON_MARKER","type":"c"}"#, &ctx(d.path()))
            .await;
        assert!(r_c.content.contains("main.c"), "{}", r_c.content);
        assert!(!r_c.content.contains("Program.cs"), "{}", r_c.content);

        let r_alias = GrepTool::new()
            .execute(r#"{"pattern":"COMMON_MARKER","type":"js"}"#, &ctx(d.path()))
            .await;
        assert!(r_alias.content.contains("index.js"), "{}", r_alias.content);
    }

    /// P0: `path` naming a file + `glob` used to yield "0 files searched" because
    /// strip_prefix of the file against itself is empty and `*.rs` matches nothing.
    #[tokio::test]
    async fn file_path_with_glob_still_searches_the_file() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("event.rs"), "cached tokens here\n").unwrap();
        let r = GrepTool::new()
            .execute(
                r#"{"pattern":"cached","path":"event.rs","glob":"*.rs"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(
            r.content.contains("event.rs:1:"),
            "must search the named file: {}",
            r.content
        );
        assert!(
            !r.content.contains("0 files searched"),
            "must not report zero files: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn glob_matching_nothing_explains_zero_files() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "NEEDLE\n").unwrap();
        let r = GrepTool::new()
            .execute(r#"{"pattern":"NEEDLE","glob":"*.zig"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("0 files searched"), "{}", r.content);
    }

    #[tokio::test]
    async fn explicit_case_sensitive_false_disables_smart_case() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "Hello\nhello\n").unwrap();
        let r_smart = GrepTool::new()
            .execute(r#"{"pattern":"hello"}"#, &ctx(d.path()))
            .await;
        assert!(r_smart.content.contains("Hello"), "{}", r_smart.content);
        assert!(r_smart.content.contains("hello"), "{}", r_smart.content);
        let r_strict = GrepTool::new()
            .execute(
                r#"{"pattern":"hello","case_insensitive":false}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r_strict.content.contains(":hello"), "{}", r_strict.content);
        assert!(
            !r_strict.content.contains("Hello"),
            "explicit false must not match Hello: {}",
            r_strict.content
        );
    }

    #[tokio::test]
    async fn explicit_path_under_skip_dirs_can_be_searched() {
        let d = tempfile::tempdir().unwrap();
        let nm = d.path().join("node_modules").join("my-lib");
        std::fs::create_dir_all(&nm).unwrap();
        std::fs::write(nm.join("index.js"), "export const TARGET = 42;\n").unwrap();

        // Searching root directory ignores node_modules by default (zero noise):
        let r_root = GrepTool::new()
            .execute(r#"{"pattern":"TARGET"}"#, &ctx(d.path()))
            .await;
        assert!(
            r_root.content.contains("No matches found"),
            "{}",
            r_root.content
        );

        // Explicitly targeting the sub-package path allows searching it:
        let r_pkg = GrepTool::new()
            .execute(
                r#"{"pattern":"TARGET","path":"node_modules/my-lib"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r_pkg
                .content
                .contains("index.js:1:export const TARGET = 42;"),
            "{}",
            r_pkg.content
        );
    }

    #[test]
    fn grep_match_path_parses_content_context_and_count() {
        assert_eq!(grep_match_path("src/foo.rs:12:hello"), Some("src/foo.rs"));
        assert_eq!(grep_match_path("src/foo.rs-12-hello"), Some("src/foo.rs"));
        assert_eq!(grep_match_path("src/foo.rs: 3 matches"), Some("src/foo.rs"));
        assert_eq!(grep_match_path("src/foo.rs"), Some("src/foo.rs"));
        assert_eq!(grep_match_path("--"), None);
    }

    #[test]
    fn test_escaped_punctuation_and_unescape() {
        assert!(has_escaped_punctuation(r"\.register\("));
        assert_eq!(unescape_punctuation_escapes(r"\.register\("), ".register(");
        assert_eq!(
            unescape_punctuation_escapes(r"Foo\.bar\(baz\)"),
            "Foo.bar(baz)"
        );
        assert_eq!(unescape_punctuation_escapes(r"items\[0\]"), "items[0]");
        assert_eq!(
            unescape_punctuation_escapes(r"C:\\path\\file"),
            r"C:\path\file"
        );
        // \s 不是标点符号，保留原始转义
        assert_eq!(unescape_punctuation_escapes(r"fn\s+test"), r"fn\s+test");
    }

    #[tokio::test]
    async fn self_healing_escaped_punctuation_with_regex_false() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("commands.rs"),
            "custom.register(crate::custom_commands::CustomCommand {\n",
        )
        .unwrap();

        // 精确复现用户上报案例：模型习惯性对标点加转义并且传递 regex: false
        let r = GrepTool::new()
            .execute(
                r#"{"pattern":"\\.register\\(","regex":false}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(
            r.content.contains("commands.rs:1:custom.register("),
            "应通过去转义自愈成功匹配：{}",
            r.content
        );

        // 默认字面量模式（未传 regex 字段）时带有反斜杠转义，同样自愈救活
        let r_default = GrepTool::new()
            .execute(r#"{"pattern":"\\.register\\("}"#, &ctx(d.path()))
            .await;
        assert!(!r_default.is_error, "{}", r_default.content);
        assert!(
            r_default.content.contains("commands.rs:1:custom.register("),
            "应在默认字面量模式下自愈匹配：{}",
            r_default.content
        );
    }

    #[tokio::test]
    async fn self_healing_unclosed_parenthesis_literal() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("app.ts"), "function setupApp(config) {\n").unwrap();

        // 模型传入 setupApp\(，未闭合括号在正则中是非法的，但去转义字面量能完美救活
        let r = GrepTool::new()
            .execute(
                r#"{"pattern":"setupApp\\(","is_regex":false}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(
            r.content.contains("app.ts:1:function setupApp(config) {"),
            "{}",
            r.content
        );
    }

    #[tokio::test]
    async fn self_healing_raw_regex_fallback() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("service.rs"),
            "pub fn    register_handler() {}\n",
        )
        .unwrap();

        // 模型在字面量模式下传递复合正则 fn\s+register
        let r = GrepTool::new()
            .execute(
                r#"{"pattern":"fn\\s+register","regex":false}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(
            r.content
                .contains("service.rs:1:pub fn    register_handler() {}"),
            "{}",
            r.content
        );
    }

    #[tokio::test]
    async fn preserve_literal_backslash_when_file_contains_it() {
        let d = tempfile::tempdir().unwrap();
        // 源码中字面上确实包含反斜杠 \.register\(
        std::fs::write(
            d.path().join("regex_util.rs"),
            r#"let pattern = "\.register\("; "#,
        )
        .unwrap();

        let r = GrepTool::new()
            .execute(
                r#"{"pattern":"\\.register\\(","regex":false}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(
            r.content.contains("regex_util.rs:1:"),
            "字面量命中优先，原样匹配：{}",
            r.content
        );
    }

    /// 用户上报回归：`.sidebar {`（CSS 选择器 / 代码片段形状）里的 `{` 不是合法量词，
    /// rust regex 会因它构建失败，曾被静默降级为字面量搜索 → 正则模式下也 0 命中。
    /// 现在按 PCRE / GNU ERE 语义把非法量词 `{` 当字面量，`.` 等正则语义保留。
    #[tokio::test]
    async fn regex_mode_tolerates_bare_brace_as_literal() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("app.css"),
            ".app-sidebar {\n  width: 12px;\n}\n",
        )
        .unwrap();
        let r = GrepTool::new()
            .execute(
                r#"{"pattern":".sidebar {","is_regex":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        // `.` 保持通配：`-sidebar {` 命中 `.app-sidebar {`
        assert!(r.content.contains("app.css:1:"), "{}", r.content);

        // 合法量词不受影响，仍按重复语义工作
        std::fs::write(d.path().join("rep.txt"), "aab\n").unwrap();
        let r2 = GrepTool::new()
            .execute(r#"{"pattern":"a{2}b","is_regex":true}"#, &ctx(d.path()))
            .await;
        assert!(!r2.is_error, "{}", r2.content);
        assert!(r2.content.contains("rep.txt:1:"), "{}", r2.content);
    }

    /// 自愈回归：默认字面量搜空 + 含 `.*` 正则特征 + 含裸 `{` 时，正则重试不再
    /// 因花括号构建失败而夭折（此前 `side.*rail {` 会静默失败收场）。
    #[tokio::test]
    async fn self_healing_brace_pattern_regex_retry_fires() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("app.css"),
            ".sidebar-rail {\n  width: 48px;\n}\n",
        )
        .unwrap();
        let r = GrepTool::new()
            .execute(
                r#"{"pattern":"side.*rail {","regex":false}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("app.css:1:"), "{}", r.content);
    }

    /// 零命中且 pattern 带单点号/花括号（歧义字符）时，提示可改走 is_regex=true；
    /// 纯词搜零命中不附加该提示，保持原文案稳定。
    #[tokio::test]
    async fn zero_match_with_ambiguous_metachars_hints_is_regex() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.css"), ".other {\n}\n").unwrap();
        let r = GrepTool::new()
            .execute(r#"{"pattern":".sidebar {","path":"a.css"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("No matches found"), "{}", r.content);
        assert!(r.content.contains("is_regex=true"), "{}", r.content);

        let plain = GrepTool::new()
            .execute(r#"{"pattern":"absent_xyz"}"#, &ctx(d.path()))
            .await;
        assert!(!plain.content.contains("is_regex"), "{}", plain.content);
    }

    #[test]
    fn escape_bare_braces_keeps_valid_quantifiers() {
        assert_eq!(escape_bare_braces(".sidebar {"), ".sidebar \\{");
        assert_eq!(escape_bare_braces("a{2}b{2,}c{2,3}"), "a{2}b{2,}c{2,3}");
        assert_eq!(escape_bare_braces(r"foo\{bar{"), r"foo\{bar\{");
        assert_eq!(escape_bare_braces(".x{abc}"), ".x\\{abc}");
        assert_eq!(escape_bare_braces("{}"), "\\{}");
    }
}
