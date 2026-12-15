pub mod instructions;
pub mod memory;
pub mod offline;
pub mod provider;
pub mod provider_preset;
pub mod runtime_state;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::proxy::ProxyConfig;
use crate::security::SecurityConfig;
use jeikcode_telemetry::TelemetryConfig;
use provider::{ModelProfileConfig, ProviderAccountConfig, ProviderConfig, ResolvedModelConfig};

// DEFAULT_SYSTEM_PROMPT removed — the single source of truth is
// `crates/jeikcode-coding/assets/prompts/rules.yaml` (bundled seed), with the
// optional user override at `~/.jeikcode/prompts/rules.yaml`.
// Do NOT add prompt rules here.

/// Windows-specific rules appended to the system prompt.
/// Only injected on Windows builds — macOS/Linux never see these.
#[allow(clippy::needless_raw_string_hashes)]
pub const WINDOWS_RULES: &str = r##"\

## WINDOWS PLATFORM RULES:

- Bash runs via cmd.exe, NOT WSL. Use Windows syntax: dir (not ls), where (not which), type (not cat).
- Path separators: use \\ in commands. Example: cd src\\components
- Install tools: use winget, choco, or direct download. NOT apt/brew.
- Check tools: where <tool_name> (not which).
- PowerShell: for complex scripts, use powershell -Command "..."
- Virtual environments: check for Scripts\\ subdirectory (not bin/)"##;

/// macOS-specific rules (minimal — macOS is the primary dev platform).
pub const MACOS_RULES: &str = "";

/// Linux-specific rules.
pub const LINUX_RULES: &str = "";

/// Get platform-specific rules for the current OS.
pub fn platform_rules() -> &'static str {
    if cfg!(target_os = "windows") {
        WINDOWS_RULES
    } else if cfg!(target_os = "macos") {
        MACOS_RULES
    } else {
        LINUX_RULES
    }
}

/// `[coding]` table. Turn-level knobs for the main coding agent. `max_rounds` is
/// the per-turn round cap (the interactive checkpoint threshold); `0` = unbounded.
/// Env `JEIKCODE_TURN_MAX_ROUNDS` overrides this.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CodingConfig {
    pub max_rounds: u32,
    /// TCP/TLS connect budget. Env `JEIKCODE_CONNECT_TIMEOUT_SECS`. Default 10.
    pub connect_timeout_secs: u64,
    /// Wait for HTTP response headers (TTFB). Env `JEIKCODE_OPEN_TIMEOUT_SECS`.
    /// Default 180. Does not cap a streaming body.
    pub open_timeout_secs: u64,
    /// First business token (thinking / text / tool). `0` disables the arm.
    /// Env `JEIKCODE_TTFT_SECS` / `JEIKCODE_FIRST_TOKEN_TIMEOUT_SECS`.
    /// TOML alias `first_token_timeout_secs`. Default 180.
    #[serde(alias = "first_token_timeout_secs")]
    pub ttft_secs: u64,
    /// After thinking, wait for the first text/tool token.
    /// Env `JEIKCODE_TRANSITION_SECS`. Default 360.
    pub transition_secs: u64,
    /// Sliding window between adjacent business tokens.
    /// Env `JEIKCODE_STREAMING_SECS` / `JEIKCODE_STREAM_TIMEOUT_SECS`. Default 360.
    pub streaming_sliding_secs: u64,
    /// How many times the round is re-issued after a first-token timeout.
    /// Env `JEIKCODE_FIRST_TOKEN_RETRIES` overrides. Default 6.
    pub first_token_timeout_retries: u32,
    /// Auto-compaction trigger as a fraction of the model's watermark input budget.
    /// Stored as `f64` so decimals serialize cleanly in TOML (`0.9` vs `f32` drift).
    /// Default `0.88`; values `>= 1.0` disable percentage-triggered auto-compaction.
    #[serde(default = "default_compact_threshold")]
    pub compact_threshold: f64,
    /// Optional fixed token ceiling for auto-compaction (legacy TOML compatibility only;
    /// runtime watermarks follow the 6 frontend Context & Compact fields as single source of truth).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_max_tokens: Option<u32>,
    /// 上下文压缩策略：`precompute`（预压缩，默认）或 `legacy`（传统同步压缩）。
    #[serde(default)]
    pub compaction_strategy: CompactionStrategyMode,
    /// 预压缩提前量（单位 Token；`0` 表示自动按模型窗口动态推算且封顶 48K，非 `0` 可自定义 `5K～200K`，仅 `precompute` 生效）。
    #[serde(default = "default_precompact_lead_tokens")]
    pub precompact_lead_tokens: u32,
    /// 预压缩期间的最大压缩水位（默认 0.95，范围 `[compact_threshold, 0.99]`，仅 `precompute` 生效）。
    #[serde(default = "default_precompact_max_threshold")]
    pub precompact_max_threshold: f64,
    /// 预压缩最大压缩水位超限后等待预压缩结果的最大超时时间（秒，默认 10，范围 `0~180`，仅 `precompute` 生效）。
    #[serde(default = "default_precompact_max_wait_secs")]
    pub precompact_max_wait_secs: u32,
    /// 新鲜会话保底比例（默认 0.25，范围 `0.00～0.50` 且不高于 `max(0.10, compact_threshold - 0.10)`）。
    #[serde(default = "default_fresh_keep_ratio")]
    pub fresh_keep_ratio: f64,
    /// 多模态超限时的历史清理范围：`synthetic_only`（默认，只清理工具图）或 `all`（含用户图）。
    #[serde(default)]
    pub image_clean_scope: ImageCleanScopeMode,
    /// 单次请求最大图片张数（用于前端/TUI/提问上传拦截；默认 `10`，范围 `1..=100`）。
    #[serde(default = "default_max_single_request_images")]
    pub max_single_request_images: u32,
    /// 历史最大图片张数（发送时裁剪触发线；`0` = 不限，默认 `0`，非 0 范围 `1..=500`）。
    #[serde(default = "default_max_history_images")]
    pub max_history_images: u32,
    /// 历史累积图片内存上限（MB，按解码字节估算；`0` = 不限，默认 `32`，非 0 范围 `1..=512`）。
    #[serde(default = "default_max_history_image_mb")]
    pub max_history_image_mb: u32,
    /// 图片压缩模式：`auto`（默认，高质量比例压缩）或 `none`（原始透传）。
    #[serde(default)]
    pub image_compression_mode: ImageCompressionMode,
}

/// 上下文压缩运行模式（以前端「上下文与压缩」设置为唯一基准）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompactionStrategyMode {
    /// 预压缩模式：启用后台异步预压缩、智能折叠协同、热缓存禁折、侧文件持久化、巨型单轮切分与 0ms 静默换入。
    #[default]
    Precompute,
    /// 传统模式：保持原生同步压缩节奏、原生折叠与原生事件广播，仅底层摘要升级为自然对话上下文。
    Legacy,
}

impl CompactionStrategyMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Precompute => "precompute",
            Self::Legacy => "legacy",
        }
    }
}

/// 多模态超限历史清理范围（`synthetic_only` 默认仅清理工具图，`all` 同时涵盖历史用户图）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageCleanScopeMode {
    #[default]
    SyntheticOnly,
    All,
}

/// 图片压缩模式（`auto` 自动按比例高质量压缩，`none` 不压缩原始透传）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageCompressionMode {
    #[default]
    Auto,
    None,
}

/// 前端「上下文与压缩 / 多模态裁剪」规范化设置契约（与 `webui/src/api.ts` 一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextCompactionSettings {
    pub compaction_strategy: CompactionStrategyMode,
    pub compact_threshold: f64,
    pub precompact_lead_tokens: u32,
    pub precompact_max_threshold: f64,
    pub precompact_max_wait_secs: u32,
    pub fresh_keep_ratio: f64,
    pub image_clean_scope: ImageCleanScopeMode,
    pub max_single_request_images: u32,
    pub max_history_images: u32,
    pub max_history_image_mb: u32,
    pub image_compression_mode: ImageCompressionMode,
}

impl Default for ContextCompactionSettings {
    fn default() -> Self {
        Self {
            compaction_strategy: CompactionStrategyMode::Precompute,
            compact_threshold: DEFAULT_COMPACT_THRESHOLD,
            precompact_lead_tokens: DEFAULT_PRECOMPACT_LEAD_TOKENS,
            precompact_max_threshold: DEFAULT_PRECOMPACT_MAX_THRESHOLD,
            precompact_max_wait_secs: DEFAULT_PRECOMPACT_MAX_WAIT_SECS,
            fresh_keep_ratio: DEFAULT_FRESH_KEEP_RATIO,
            image_clean_scope: ImageCleanScopeMode::SyntheticOnly,
            max_single_request_images: DEFAULT_MAX_SINGLE_REQUEST_IMAGES,
            max_history_images: DEFAULT_MAX_HISTORY_IMAGES,
            max_history_image_mb: DEFAULT_MAX_HISTORY_IMAGE_MB,
            image_compression_mode: ImageCompressionMode::Auto,
        }
    }
}

impl ContextCompactionSettings {
    /// 按前端与内核约束规范化全部字段，确保水位、提前量、超时、保底比例与多模态预算永不冲突。
    pub fn normalized(self) -> Self {
        let round2 = |v: f64| (v * 100.0).round() / 100.0;
        let compact_threshold = if self.compact_threshold.is_finite() {
            round2(
                self.compact_threshold
                    .clamp(MIN_UI_COMPACT_THRESHOLD, MAX_UI_COMPACT_THRESHOLD),
            )
        } else {
            DEFAULT_COMPACT_THRESHOLD
        };
        let precompact_lead_tokens = if self.precompact_lead_tokens == 0 {
            0
        } else {
            self.precompact_lead_tokens
                .clamp(MIN_PRECOMPACT_LEAD_TOKENS, MAX_PRECOMPACT_LEAD_TOKENS)
        };
        let raw_max = if self.precompact_max_threshold.is_finite() {
            round2(self.precompact_max_threshold)
        } else {
            DEFAULT_PRECOMPACT_MAX_THRESHOLD
        };
        let precompact_max_threshold = raw_max
            .max(compact_threshold)
            .min(MAX_PRECOMPACT_MAX_THRESHOLD);
        let precompact_max_wait_secs = self
            .precompact_max_wait_secs
            .min(MAX_PRECOMPACT_MAX_WAIT_SECS);
        let max_fresh = round2((compact_threshold - 0.10).max(0.10)).min(MAX_FRESH_KEEP_RATIO);
        let fresh_keep_ratio = if self.fresh_keep_ratio.is_finite() {
            round2(self.fresh_keep_ratio).clamp(0.0, max_fresh)
        } else {
            DEFAULT_FRESH_KEEP_RATIO.min(max_fresh)
        };
        let max_single_request_images = if self.max_single_request_images == 0 {
            DEFAULT_MAX_SINGLE_REQUEST_IMAGES
        } else {
            self.max_single_request_images
                .clamp(MIN_MAX_SINGLE_REQUEST_IMAGES, MAX_MAX_SINGLE_REQUEST_IMAGES)
        };
        let max_history_images = if self.max_history_images == 0 {
            0
        } else {
            self.max_history_images
                .clamp(MIN_MAX_HISTORY_IMAGES, MAX_MAX_HISTORY_IMAGES)
        };
        let max_history_image_mb = if self.max_history_image_mb == 0 {
            0
        } else {
            self.max_history_image_mb
                .clamp(MIN_MAX_HISTORY_IMAGE_MB, MAX_MAX_HISTORY_IMAGE_MB)
        };
        Self {
            compaction_strategy: self.compaction_strategy,
            compact_threshold,
            precompact_lead_tokens,
            precompact_max_threshold,
            precompact_max_wait_secs,
            fresh_keep_ratio,
            image_clean_scope: self.image_clean_scope,
            max_single_request_images,
            max_history_images,
            max_history_image_mb,
            image_compression_mode: self.image_compression_mode,
        }
    }
}

impl CodingConfig {
    /// 导出规范化后的「上下文与压缩 / 多模态裁剪」前端配置快照。
    pub fn context_compaction_settings(&self) -> ContextCompactionSettings {
        ContextCompactionSettings {
            compaction_strategy: self.compaction_strategy,
            compact_threshold: self.compact_threshold,
            precompact_lead_tokens: self.precompact_lead_tokens,
            precompact_max_threshold: self.precompact_max_threshold,
            precompact_max_wait_secs: self.precompact_max_wait_secs,
            fresh_keep_ratio: self.fresh_keep_ratio,
            image_clean_scope: self.image_clean_scope,
            max_single_request_images: self.max_single_request_images,
            max_history_images: self.max_history_images,
            max_history_image_mb: self.max_history_image_mb,
            image_compression_mode: self.image_compression_mode,
        }
        .normalized()
    }

    /// 将前端保存的设置写回 `[coding]`，并清理历史遗留的 `compact_max_tokens`。
    pub fn apply_context_compaction_settings(
        &mut self,
        settings: ContextCompactionSettings,
    ) -> ContextCompactionSettings {
        let norm = settings.normalized();
        self.compaction_strategy = norm.compaction_strategy;
        self.compact_threshold = norm.compact_threshold;
        self.precompact_lead_tokens = norm.precompact_lead_tokens;
        self.precompact_max_threshold = norm.precompact_max_threshold;
        self.precompact_max_wait_secs = norm.precompact_max_wait_secs;
        self.fresh_keep_ratio = norm.fresh_keep_ratio;
        self.image_clean_scope = norm.image_clean_scope;
        self.max_single_request_images = norm.max_single_request_images;
        self.max_history_images = norm.max_history_images;
        self.max_history_image_mb = norm.max_history_image_mb;
        self.image_compression_mode = norm.image_compression_mode;
        self.compact_max_tokens = None;
        norm
    }
}

/// How aggressively the coding agent should start a structured todo list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TodoEagerness {
    /// Prefer todo tracking only for models known to benefit from a stronger nudge.
    #[default]
    Auto,
    /// Add a high-recency reminder for a new task when no todo list exists.
    Preferred,
    /// Require the first model request for a new task to use `todowrite`.
    Always,
}

/// `[tools.todo]` policy.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TodoToolConfig {
    pub enabled: bool,
    pub eager: TodoEagerness,
}

impl Default for TodoToolConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            eager: TodoEagerness::Auto,
        }
    }
}

/// Tool-specific policies. Persisted as `[tools.*]` tables.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolsConfig {
    pub todo: TodoToolConfig,
    /// Shared command-spawn timeout and bash execution policy. Persisted as `[tools.bash]`.
    #[serde(default)]
    pub bash: BashToolConfig,
    /// Short budgets for in-process search, HTTP, skill `!cmd`, and hooks.
    /// Persisted as `[tools.timeouts]`. Distinct from `[tools.bash] max_timeout_secs`.
    #[serde(default)]
    pub timeouts: ToolTimeoutsConfig,
    /// Tool-result fold threshold. Persisted as `[tools.tool_output]`.
    #[serde(default)]
    pub tool_output: ToolOutputConfig,
}

/// `[tools.bash]` — configuration for the bash tool execution timeouts.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BashToolConfig {
    /// Default wall-clock for user `!cmd` when that path omits a timeout. Agent `bash` ignores this.
    pub default_timeout_secs: u64,
    /// Hard process lifetime from spawn, in seconds, for every tool that waits
    /// on a spawned command (`bash`, `git clone`, `web_fetch` curl fallback,
    /// `parallel_edit` build probe). Also the ceiling
    /// for user `!cmd` / `run_shell`. Agent `bash` has no per-call timeout arg.
    pub max_timeout_secs: u64,
    /// Idle kill for short commands on agent `bash` and user `!cmd`: no new
    /// stdout/stderr for this many seconds, then sample CPU. Compile/test
    /// families skip this (`looks_like_long_job`) and wait on `max_timeout_secs`.
    /// `0` disables first-level idle.
    pub silent_kill_secs: u64,
    /// Second-level idle (seconds). Used after a short command had output but
    /// CPU was idle (grace for a following silent compile), and after
    /// auto-promote. Disk/network IO is not auto-promoted and uses this grace
    /// then asks the model. `0` skips the grace (output+idle → model decision).
    #[serde(default = "default_second_levell_secs")]
    pub second_levell_secs: u64,
    /// Extra command tokens treated as long jobs. Overrides a built-in short
    /// classification (whole-word match on the command line). Hot-reloaded from
    /// disk; `long_bash_keyword_actions` with `global=true` writes here.
    #[serde(default)]
    pub long_bash_command_keyword: Vec<String>,
}

fn default_second_levell_secs() -> u64 {
    120
}

impl Default for BashToolConfig {
    fn default() -> Self {
        Self {
            default_timeout_secs: 120,
            max_timeout_secs: 1800,
            silent_kill_secs: 60,
            second_levell_secs: 120,
            long_bash_command_keyword: Vec::new(),
        }
    }
}

/// Append `keyword` to `[tools.bash] long_bash_command_keyword` in `path`.
/// Returns `Ok(true)` if it was inserted, `Ok(false)` if it was already present
/// (case-insensitive). Preserves the rest of the file via `toml_edit`.
pub fn append_long_bash_command_keyword_at(path: &Path, keyword: &str) -> Result<bool> {
    let keyword = keyword.trim();
    if keyword.is_empty() {
        anyhow::bail!("bash keyword must not be empty");
    }
    let contents = if path.is_file() {
        std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?
    } else {
        String::new()
    };
    let mut doc = contents
        .parse::<toml_edit::DocumentMut>()
        .with_context(|| format!("parse {}", path.display()))?;
    if !doc.contains_key("tools") || !doc["tools"].is_table() {
        doc["tools"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let tools = doc["tools"].as_table_mut().expect("tools table");
    if !tools.contains_key("bash") || !tools["bash"].is_table() {
        tools.insert("bash", toml_edit::Item::Table(toml_edit::Table::new()));
    }
    let bash = tools["bash"].as_table_mut().expect("bash table");
    if !bash.contains_key("long_bash_command_keyword")
        || !bash["long_bash_command_keyword"].is_array()
    {
        let mut arr = toml_edit::Array::new();
        arr.set_trailing_comma(false);
        bash.insert("long_bash_command_keyword", toml_edit::value(arr));
    }
    let arr = bash["long_bash_command_keyword"]
        .as_array_mut()
        .expect("keyword array");
    let already = arr
        .iter()
        .any(|v| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(keyword)));
    if already {
        return Ok(false);
    }
    arr.push(keyword);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    std::fs::write(path, doc.to_string()).with_context(|| format!("write {}", path.display()))?;
    Ok(true)
}

/// Append to the user `~/.jeikcode/config.toml`.
pub fn append_long_bash_command_keyword(keyword: &str) -> Result<bool> {
    append_long_bash_command_keyword_at(&Config::default_path(), keyword)
}

/// Remove `keyword` from `[tools.bash] long_bash_command_keyword` in `path`.
/// Returns `Ok(true)` if something was removed.
pub fn remove_long_bash_command_keyword_at(path: &Path, keyword: &str) -> Result<bool> {
    let keyword = keyword.trim();
    if keyword.is_empty() {
        anyhow::bail!("bash keyword must not be empty");
    }
    if !path.is_file() {
        return Ok(false);
    }
    let contents =
        std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let mut doc = contents
        .parse::<toml_edit::DocumentMut>()
        .with_context(|| format!("parse {}", path.display()))?;
    let Some(arr) = doc
        .get_mut("tools")
        .and_then(|t| t.get_mut("bash"))
        .and_then(|b| b.get_mut("long_bash_command_keyword"))
        .and_then(|v| v.as_array_mut())
    else {
        return Ok(false);
    };
    let before = arr.len();
    let mut i = 0;
    while i < arr.len() {
        if arr
            .get(i)
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.eq_ignore_ascii_case(keyword))
        {
            arr.remove(i);
        } else {
            i += 1;
        }
    }
    if arr.len() == before {
        return Ok(false);
    }
    std::fs::write(path, doc.to_string()).with_context(|| format!("write {}", path.display()))?;
    Ok(true)
}

pub fn remove_long_bash_command_keyword(keyword: &str) -> Result<bool> {
    remove_long_bash_command_keyword_at(&Config::default_path(), keyword)
}

/// `[tools.timeouts]` — short wall-clock budgets for tools that are NOT spawned-command
/// hard-lifetime (`max_timeout_secs`). Missing section → these defaults.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolTimeoutsConfig {
    /// In-process `grep` / `glob` walk (seconds).
    /// Grok: 20s native / 60s WSL; default is WSL +20%.
    pub search_secs: u64,
    /// HTTP connect budget for `web_fetch` (seconds).
    pub web_connect_secs: u64,
    /// HTTP body idle / API request budget (seconds). `web_fetch` treats this as
    /// "no new bytes for this long"; `web_search` treats it as the whole-request
    /// budget. Slow-but-progressing downloads are not killed by this.
    pub web_request_secs: u64,
    /// Default MCP JSON-RPC / tool-call budget (seconds) when `mcp.json` omits
    /// `timeout_ms`. Ceiling is still `[tools.bash] max_timeout_secs`.
    pub mcp_secs: u64,
    /// Skill template `` !`cmd` `` expansion (seconds).
    pub skill_cmd_secs: u64,
    /// CC hook default and ceiling (seconds).
    pub hook_secs: u64,
    /// Hung-filesystem canonicalize in permission gates (seconds).
    /// Grok uses 30s; default is ~20% more lenient.
    pub fs_gate_secs: u64,
}

/// `[mcp]` — process-level MCP client policy. Server lists still live in `mcp.json`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct McpClientConfig {
    pub session: McpSessionConfig,
}

impl McpClientConfig {
    /// Load `[mcp]` from `~/.jeikcode/config.toml`, else defaults.
    pub fn load_effective() -> Self {
        let path = Config::default_path();
        if path.is_file() {
            if let Ok(cfg) = Config::load(&path) {
                return cfg.mcp.sanitized();
            }
        }
        Self::default().sanitized()
    }

    pub fn sanitized(&self) -> Self {
        Self {
            session: self.session.sanitized(),
        }
    }
}

/// `[mcp.session]` — lifecycle for `scope=session` MCP processes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct McpSessionConfig {
    /// Sliding-window seconds since the last `call_tool` before a session-scoped
    /// MCP transport is parked. The window refreshes on tool-call begin/end only
    /// (not connect, `tools/list`, or schema probes). Entries still held by a
    /// runtime lease are never parked. In-flight calls are never reaped.
    /// `0` disables idle reclaim. Default 600 (10 minutes).
    pub idle_ttl_secs: u64,
}

impl Default for McpSessionConfig {
    fn default() -> Self {
        Self { idle_ttl_secs: 600 }
    }
}

impl McpSessionConfig {
    pub fn sanitized(&self) -> Self {
        Self {
            idle_ttl_secs: self.idle_ttl_secs,
        }
    }
}

impl Default for ToolTimeoutsConfig {
    fn default() -> Self {
        Self {
            search_secs: 20,
            web_connect_secs: 12,
            web_request_secs: 72,
            mcp_secs: 180,
            skill_cmd_secs: 40,
            hook_secs: 30,
            fs_gate_secs: 36,
        }
    }
}

impl ToolTimeoutsConfig {
    /// Clamp every field to at least 1 second.
    pub fn sanitized(&self) -> Self {
        Self {
            search_secs: self.search_secs.max(1),
            web_connect_secs: self.web_connect_secs.max(1),
            web_request_secs: self.web_request_secs.max(1),
            mcp_secs: self.mcp_secs.max(1),
            skill_cmd_secs: self.skill_cmd_secs.max(1),
            hook_secs: self.hook_secs.max(1),
            fs_gate_secs: self.fs_gate_secs.max(1),
        }
    }

    /// Load `[tools.timeouts]` from `~/.jeikcode/config.toml`, else defaults.
    pub fn load_effective() -> Self {
        let path = Config::default_path();
        if path.is_file() {
            if let Ok(cfg) = Config::load(&path) {
                return cfg.tools.timeouts.sanitized();
            }
        }
        Self::default()
    }
}

/// `[tools.tool_output]` — where oversized tool results are compressed into a
/// preview plus an artifact handle (the full text stays on disk and
/// is recoverable via read(path="artifact://<id>")). Tools listed in `no_fold_tools` (or
/// declaring `never_truncate_result()`) bypass this entirely.
///
/// 旧版静态字节阈值 `max_bytes` / `terminal_max_bytes` 已由新版按模型窗口自适应的动态压缩机制取代，
/// 运行时不再从 `config.toml` 读取（字段仅保留用于历史配置无报错反序列化兼容）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolOutputConfig {
    /// Deprecated / superseded: 旧版配置已由新版按模型上下文窗口动态压缩机制取代，不再从 config.toml 读取。
    /// Kept only so legacy `config.toml` files deserialize without errors (`None` by default).
    #[serde(
        default = "default_tool_output_max_bytes",
        skip_serializing_if = "Option::is_none"
    )]
    pub max_bytes: Option<usize>,
    /// Deprecated / superseded: 旧版配置已由新版按模型上下文窗口动态压缩机制取代，不再从 config.toml 读取。
    /// Kept only so legacy `config.toml` files deserialize without errors (`None` by default).
    #[serde(
        default = "default_tool_output_terminal_max_bytes",
        skip_serializing_if = "Option::is_none"
    )]
    pub terminal_max_bytes: Option<usize>,
    /// Tool names whose output must reach the model verbatim (never folded),
    /// regardless of size. Batch whitelist: list any built-in tool name
    /// (see `.jeikcode/builtin-tools.txt` for the full catalog) and its
    /// results skip the fold preview entirely — like the intrinsic
    /// `never_truncate_result()` contract (code_explore).
    #[serde(
        default = "default_no_fold_tools",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub no_fold_tools: Vec<String>,
}

fn default_tool_output_max_bytes() -> Option<usize> {
    None
}

fn default_tool_output_terminal_max_bytes() -> Option<usize> {
    None
}

fn default_no_fold_tools() -> Vec<String> {
    ["code_explore", "web_search"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

fn default_auto_update_interval_mins() -> u64 {
    30
}

pub const DEFAULT_COMPACT_THRESHOLD: f64 = 0.88;
pub const MIN_COMPACT_THRESHOLD: f64 = 0.1;
pub const MIN_UI_COMPACT_THRESHOLD: f64 = 0.50;
pub const MAX_UI_COMPACT_THRESHOLD: f64 = 0.95;
pub const MIN_COMPACT_MAX_TOKENS: u32 = 8_000;
pub const DEFAULT_PRECOMPACT_LEAD_TOKENS: u32 = 0;
pub const MIN_PRECOMPACT_LEAD_TOKENS: u32 = 5_000;
pub const MAX_PRECOMPACT_LEAD_TOKENS: u32 = 200_000;
pub const DEFAULT_PRECOMPACT_MAX_THRESHOLD: f64 = 0.95;
pub const MAX_PRECOMPACT_MAX_THRESHOLD: f64 = 0.99;
pub const DEFAULT_PRECOMPACT_MAX_WAIT_SECS: u32 = 10;
pub const MAX_PRECOMPACT_MAX_WAIT_SECS: u32 = 180;
pub const DEFAULT_FRESH_KEEP_RATIO: f64 = 0.25;
pub const MAX_FRESH_KEEP_RATIO: f64 = 0.50;

pub const DEFAULT_MAX_SINGLE_REQUEST_IMAGES: u32 = 10;
pub const MIN_MAX_SINGLE_REQUEST_IMAGES: u32 = 1;
pub const MAX_MAX_SINGLE_REQUEST_IMAGES: u32 = 100;

pub const DEFAULT_MAX_HISTORY_IMAGES: u32 = 0;
pub const MIN_MAX_HISTORY_IMAGES: u32 = 1;
pub const MAX_MAX_HISTORY_IMAGES: u32 = 500;

pub const DEFAULT_MAX_HISTORY_IMAGE_MB: u32 = 32;
pub const MIN_MAX_HISTORY_IMAGE_MB: u32 = 1;
pub const MAX_MAX_HISTORY_IMAGE_MB: u32 = 512;

fn default_compact_threshold() -> f64 {
    DEFAULT_COMPACT_THRESHOLD
}

fn default_precompact_lead_tokens() -> u32 {
    DEFAULT_PRECOMPACT_LEAD_TOKENS
}

fn default_precompact_max_threshold() -> f64 {
    DEFAULT_PRECOMPACT_MAX_THRESHOLD
}

fn default_precompact_max_wait_secs() -> u32 {
    DEFAULT_PRECOMPACT_MAX_WAIT_SECS
}

fn default_fresh_keep_ratio() -> f64 {
    DEFAULT_FRESH_KEEP_RATIO
}

fn default_max_single_request_images() -> u32 {
    DEFAULT_MAX_SINGLE_REQUEST_IMAGES
}

fn default_max_history_images() -> u32 {
    DEFAULT_MAX_HISTORY_IMAGES
}

fn default_max_history_image_mb() -> u32 {
    DEFAULT_MAX_HISTORY_IMAGE_MB
}

/// Validate a percentage/fraction threshold for auto-compaction.
/// Accepts finite values >= `MIN_COMPACT_THRESHOLD`; values >= 1.0 normalize to `1.0` (disabled).
pub fn sanitize_compact_threshold(value: f64) -> Option<f64> {
    if !value.is_finite() || value < MIN_COMPACT_THRESHOLD {
        return None;
    }
    if value >= 1.0 {
        Some(1.0)
    } else {
        // Round to 4 decimals to prevent float representation drift in TOML.
        Some((value * 10_000.0).round() / 10_000.0)
    }
}

/// Validate a fixed auto-compaction token ceiling.
pub fn sanitize_compact_max_tokens(tokens: u32) -> Option<u32> {
    (tokens >= MIN_COMPACT_MAX_TOKENS).then_some(tokens)
}

impl Default for ToolOutputConfig {
    fn default() -> Self {
        Self {
            max_bytes: None,
            terminal_max_bytes: None,
            no_fold_tools: default_no_fold_tools(),
        }
    }
}
impl Default for CodingConfig {
    fn default() -> Self {
        Self {
            max_rounds: 0,
            connect_timeout_secs: 10,
            open_timeout_secs: 180,
            ttft_secs: 180,
            transition_secs: 360,
            streaming_sliding_secs: 360,
            first_token_timeout_retries: 6,
            compact_threshold: DEFAULT_COMPACT_THRESHOLD,
            compact_max_tokens: None,
            compaction_strategy: CompactionStrategyMode::Precompute,
            precompact_lead_tokens: DEFAULT_PRECOMPACT_LEAD_TOKENS,
            precompact_max_threshold: DEFAULT_PRECOMPACT_MAX_THRESHOLD,
            precompact_max_wait_secs: DEFAULT_PRECOMPACT_MAX_WAIT_SECS,
            fresh_keep_ratio: DEFAULT_FRESH_KEEP_RATIO,
            image_clean_scope: ImageCleanScopeMode::SyntheticOnly,
            max_single_request_images: DEFAULT_MAX_SINGLE_REQUEST_IMAGES,
            max_history_images: DEFAULT_MAX_HISTORY_IMAGES,
            max_history_image_mb: DEFAULT_MAX_HISTORY_IMAGE_MB,
            image_compression_mode: ImageCompressionMode::Auto,
        }
    }
}

/// /loop command configuration. Persisted as the `[loop_config]` table
/// (NOT `[loop]` — `loop` is a Rust keyword and is rejected by toml_edit).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LoopConfig {
    /// Hard cap on /loop iterations (both modes) before auto-stop; `0` is unbounded.
    pub max_rounds: u32,
}

impl Default for LoopConfig {
    fn default() -> Self {
        Self { max_rounds: 0 }
    }
}

/// `[subagent]` execution policy for the `task` subagent tool.
///
/// `max_concurrent` and `max_rounds` are the LIVE knobs: `coding::parts` reads them via
/// `subagent_runtime_knobs` and wires them into `TaskTool`.
/// The tool's master ON/OFF is the env gate `JEIKCODE_SUBAGENT`
/// (default OFF while experimental; opt in with `JEIKCODE_SUBAGENT=1`) — NOT `enabled`
/// here; `enabled`, `initial_turns`, and `max_turns` are vestigial from the retired
/// `parallel_edit` dispatch path and are not currently consulted.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SubAgentConfig {
    /// Vestigial: the live master switch is the env gate `JEIKCODE_SUBAGENT` (default OFF),
    /// not this field. Kept for config back-compat.
    pub enabled: bool,
    /// Vestigial (retired resilience path); not currently read.
    pub initial_turns: usize,
    /// Vestigial (retired resilience path); not currently read.
    pub max_turns: usize,
    /// Max parallel subagents the `task` tool runs at once. Default `0` =
    /// unbounded (every dispatched subtask starts immediately); set `N > 0`
    /// to cap the batch at N concurrent children.
    pub max_concurrent: usize,
    /// Deprecated compatibility field. Subtasks no longer have a total wall-clock limit;
    /// provider idle timeouts, `max_rounds`, and explicit cancellation own liveness.
    pub timeout_secs: u64,
    /// Per-subtask model-round high-water mark. Default 300; `0` means unbounded.
    /// Overridden by `JEIKCODE_SUBAGENT_MAX_ROUNDS` when set.
    pub max_rounds: u32,
}

impl Default for SubAgentConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            initial_turns: 4,
            max_turns: 12,
            max_concurrent: 0,
            // Retained only so existing config files continue to deserialize unchanged.
            timeout_secs: 900,
            max_rounds: 300,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Legacy default selection (a `[providers.*]` key). `#[serde(default)]` so a
    /// pure new-schema config selecting via `default_model` needs neither legacy
    /// field. Superseded by `default_model` (design §14.1).
    #[serde(default)]
    pub default_provider: String,
    /// Optional provider key for /goal evaluator (fast model like Haiku).
    /// Falls back to `default_provider` when not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluator_provider: Option<String>,
    /// Default working directory. Saved on /cd, restored on startup.
    pub default_workdir: Option<String>,
    /// Legacy flattened providers. `#[serde(default)]` so a pure new-schema
    /// config (accounts + models only, no `[providers]`) loads (design §4).
    #[serde(default)]
    pub providers: HashMap<String, ProviderConfig>,
    /// Provider accounts (connection + credential), keyed by account id. New
    /// schema (design §3.2); empty when only legacy `[providers.*]` are used.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub provider_accounts: HashMap<String, ProviderAccountConfig>,
    /// Model profiles (selectable model + limits), keyed by selection id
    /// (recommended `<account>/<model>`). New schema (design §3.3).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub models: HashMap<String, ModelProfileConfig>,
    /// Canonical model selection (new schema, design §14.1). When set it
    /// supersedes `default_provider` for resolution (wired in Task 4). Optional
    /// so legacy configs (`default_provider` only) keep working unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// Per-turn datalog settings. Missing from older configs → defaults to
    /// enabled=false, dir="$JEIKCODE_HOME/datalog" (project slug appended underneath).
    ///
    /// `skip_serializing` intentionally suppresses serde's automatic output;
    /// `save()` writes this section manually with explanatory comments and
    /// the resolved default `dir` value so users can see and edit it without
    /// having to know the field names in advance.
    #[serde(default, skip_serializing)]
    pub datalog: DatalogConfig,
    /// Task-finished notifications. Saved manually with help comments so users
    /// can discover the terminal-first strategy and platform fallbacks.
    #[serde(default, skip_serializing)]
    pub notifications: NotificationConfig,
    /// Network behavior shared by every outbound HTTP client.
    #[serde(default, skip_serializing)]
    pub network: NetworkConfig,
    /// Outbound network & SSRF security policies (`[security.network]`).
    #[serde(default, skip_serializing)]
    pub security: SecurityConfig,
    /// When true, jeikcode polls for new releases every hour while running
    /// and stages any newer version it finds. The stage is applied on the
    /// next startup (see `self_update::apply_pending_upgrade`).
    ///
    /// **Default is `false`.** Auto-applying official packages over a running
    /// TUI (especially self-built / source binaries) has repeatedly frozen
    /// input and left half-migrated config. Opt in with `auto_update = true`;
    /// `/upgrade` still works manually either way. Missing from older configs
    /// → defaults to `false` (safe).
    #[serde(default)]
    pub auto_update: bool,
    /// Background auto-update check interval in minutes (default: 30 minutes).
    /// Supports `auto_update_interval_mins`, `auto_update_mins`, `auto-update-mins`,
    /// `auto_update_sec`, `auto-update-sec`, `auto_update_interval`, `auto-update-interval`.
    #[serde(
        default = "default_auto_update_interval_mins",
        alias = "auto_update_mins",
        alias = "auto-update-mins",
        alias = "auto_update_sec",
        alias = "auto-update-sec",
        alias = "auto_update_interval",
        alias = "auto-update-interval"
    )]
    pub auto_update_interval_mins: u64,
    /// Self-update source overrides. When set, these take precedence over the
    /// built-in official GitHub Release channel but LOSE to the env vars
    /// `JEIKCODE_UPDATE_MANIFEST_URL` / `JEIKCODE_UPDATE_DOWNLOAD_BASE`.
    /// Leave unset to use the built-in official release channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_manifest_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_download_base: Option<String>,
    /// Update source region: `"global"` (official GitHub) or `"china"` (mirror).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_region: Option<String>,
    /// Active mirror URL persisted across updates when `update_region == "china"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_mirror: Option<String>,
    /// User-added custom mirror URLs persisted across updates.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub update_custom_mirrors: Vec<String>,
    /// Telemetry configuration. Missing from older configs → defaults to
    /// enabled=None (consent-pending), endpoint=None (use the built-in default).
    /// Uses `#[serde(default)]` because `TelemetryConfig` has its own `Default`
    /// impl that matches the no-section-present semantics.
    #[serde(default, skip_serializing)]
    pub telemetry: TelemetryConfig,
    /// Automatically commit edited files after each agent turn completes.
    /// Only applies when working inside a git repository.
    #[serde(default)]
    pub auto_commit: bool,
    /// `task` subagent tool policy. Missing from older configs uses the defaults in
    /// [`SubAgentConfig`], including a configurable 300-round high-water mark.
    #[serde(default)]
    pub subagent: SubAgentConfig,
    /// /loop command policy. Missing from older configs → max_rounds=0 (unbounded).
    /// TOML section is `[loop_config]` (bare `loop` is a Rust keyword).
    #[serde(default)]
    pub loop_config: LoopConfig,
    /// `[coding]` turn-level policy. Missing from older configs → max_rounds=0 (unbounded).
    #[serde(default)]
    pub coding: CodingConfig,
    /// Tool-specific behavior. Missing from older configs keeps todo enabled with
    /// model-aware automatic eagerness.
    #[serde(default)]
    pub tools: ToolsConfig,
    /// Process-level MCP client policy (`[mcp]` / `[mcp.session]`). Distinct from
    /// `mcp.json` server lists and from `[tools.timeouts] mcp_secs` (per-call idle).
    #[serde(default)]
    pub mcp: McpClientConfig,
    /// Provider key (matches a key in `Config.providers`) of a vision-language
    /// model used to preprocess images before forwarding to a non-vision main
    /// provider. When `None` or empty, image preprocessing is disabled — pasted
    /// images either go directly to a vision-capable main provider, or get
    /// degraded to `"[image attached]"` placeholder by the existing path.
    ///
    /// Example value: `"JeikCode-Qwen-Qwen3-VL-32B-Instruct"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision_preprocessor_provider: Option<String>,
    /// UI / prompt language. `Some` is the global switch (TUI, WebUI, desktop,
    /// tool text, serve prompts). `None` means the user has not chosen yet:
    /// WebUI, desktop, and the daemon use English. The TUI "Auto" choice
    /// clears this field and still consults `LC_ALL` / `LANG` for the terminal
    /// only. Persisted as `Locale`'s serde key (`"en"` / `"zh_CN"`).
    #[serde(default)]
    pub language: Option<crate::locale::Locale>,
    /// UI rendering preferences. Currently exposes the light/dark theme
    /// switch driving the TUIX colour palette (markdown headings, code
    /// block syntax highlight, session-name pill). Missing from older
    /// configs → defaults to `dark` (legacy behaviour).
    #[serde(default)]
    pub ui: UiConfig,
    /// Plugin marketplace bootstrap + auto-update behaviour. Missing
    /// from older configs → both knobs default to `true`, matching the
    /// "ship batteries included" UX: first-startup auto-installs the
    /// official `jeikcode-plugins-official` marketplace, and an in-place
    /// version upgrade silently `git pull`s every installed marketplace so
    /// plugins track the binary.
    #[serde(default)]
    pub plugin: PluginConfig,
    /// Web search backend. Missing from older configs → defaults to the
    /// `exa` provider (reachable without a VPN, returns LLM-ready result
    /// text). Set `provider = "duckduckgo"` to restore the legacy
    /// HTML-scraping backend.
    #[serde(default)]
    pub web_search: WebSearchConfig,
    /// On Ctrl-C / cancel: `true` (default) ⇒ PRESERVE the partial turn (backfill
    /// dangling tool_calls, inject an interruption marker) so the next message continues
    /// with that context. `false` ⇒ CANCEL = UNDO (the interrupted turn is rolled back).
    /// Missing from config → `true` (preserve). Set `keep_interrupted_context = false`
    /// to restore the legacy undo-on-cancel behaviour.
    #[serde(default = "default_true")]
    pub keep_interrupted_context: bool,
    /// Whether to display the GitHub repository logo in the UI.
    /// Defaults to `true` (on/show). Set `github_logo = "off"` or `false` to hide it.
    #[serde(
        default = "default_true",
        deserialize_with = "deserialize_lenient_bool"
    )]
    pub github_logo: bool,
    /// 当 Agent 通过 shell 工具（run_command/bash）执行完会改动分支 / 引用 / 远端的 git
    /// 命令后，自动向该项目所有会话广播一次 Git 状态刷新（远端/引用类命令再由客户端按节拍
    /// 补一次 `git fetch`，只更新 remote-tracking refs，绝不动工作区）。默认开启。
    #[serde(default = "default_true")]
    pub auto_git_sync: bool,
    /// Offline deployment switch (intranet / air-gapped). Default off = online build unchanged.
    #[serde(default)]
    pub offline_mode: offline::OfflineMode,

    /// Environment-level note appended to the OFFLINE ENVIRONMENT persona block:
    /// declares which internal mirrors/registries ARE available (e.g. npm private
    /// registry, Maven internal repo) so the model doesn't over-restrict itself.
    #[serde(default)]
    pub offline_note: Option<String>,

    /// Provider sections that failed strict validation during a *tolerant* load
    /// (see [`Self::parse_disk_content_tolerant`]). Held verbatim as raw TOML so
    /// a later write-back (`/model`, theme change, …) re-emits the user's
    /// malformed `[providers.<name>]` text unchanged instead of silently
    /// dropping it — they can repair it in place later. Never (de)serialized by
    /// serde (`skip`); populated on load and re-emitted by `serialize_for_disk`.
    #[serde(skip)]
    pub quarantined_providers: std::collections::BTreeMap<String, toml::Value>,
}

/// Web search backend configuration. Persisted as the `[web_search]` table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebSearchConfig {
    /// Search backend: `"exa"` (default — MCP API at mcp.exa.ai, reachable
    /// without a VPN and returns LLM-ready result text) or `"duckduckgo"`
    /// (legacy HTML scraping of html.duckduckgo.com, blocked in some regions).
    #[serde(default = "default_search_provider")]
    pub provider: String,
    /// Optional Exa API key. Also read from the `EXA_API_KEY` env var, which
    /// takes precedence. When unset, Exa runs in its keyless tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
}

fn default_search_provider() -> String {
    "exa".to_string()
}

impl Default for WebSearchConfig {
    fn default() -> Self {
        Self {
            provider: default_search_provider(),
            api_key: None,
        }
    }
}

/// Plugin / marketplace bootstrap configuration. Persisted as the
/// `[plugin]` table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginConfig {
    /// First-startup behaviour: when true (default), jeikcode runs a
    /// one-time `git clone` of the official `jeikcode-plugins-official`
    /// marketplace into `$JEIKCODE_HOME/plugins/marketplaces/`. A marker
    /// file (`~/.jeikcode/.plugin_bootstrap_v2`) is touched after the
    /// first attempt — set or unset — so the install fires exactly
    /// once per user. A subsequent `/plugin marketplace remove` is
    /// respected; the marker stays in place and the directory is NOT
    /// recreated. To force a re-bootstrap, delete the marker.
    #[serde(default)]
    pub auto_install_default_skills: bool,
    /// Per-startup sync: when true, every startup runs
    /// `git pull --ff-only` on all installed marketplaces so plugins
    /// stay in sync with the remote. Failures (no network, fast-forward
    /// conflict from local edits) are warned and ignored — never block
    /// startup.
    #[serde(default)]
    pub auto_update_marketplaces: bool,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            auto_install_default_skills: false,
            auto_update_marketplaces: false,
        }
    }
}

fn default_auto_copy_on_select() -> bool {
    false
}

fn default_auto_copy_code_blocks() -> bool {
    // OFF by default. Auto-copying every rendered code block silently overwrote
    // the user's clipboard on each reply (issue #699 feedback), so it is opt-in.
    // Explicit `/copy` remains available regardless.
    false
}

fn default_ai_session_naming() -> bool {
    true
}

fn default_terminal_status_glyph() -> bool {
    // ON by default: a colored status dot (🟢 idle / 🟡 busy / 🔴 approval)
    // prefixed to the terminal tab title so the user can tell state without
    // switching windows. Off for terminals that render emoji as tofu boxes
    // (tmux, plain VT, some embedded IDE terminals). Read from ctx.config, so
    // /reload picks up a change.
    true
}

/// UI section of the config — currently just the theme switch driving
/// the TUIX colour palette. Persisted as a top-level `[ui]` table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiConfig {
    /// Colour palette to use for markdown / code-block / chrome
    /// rendering. `dark` keeps the legacy palette (designed for dark
    /// terminals); `light` swaps in darker saturated variants that hit
    /// WCAG AA contrast on `#FFFFFF`. Defaults to `dark` so existing
    /// configs see no behaviour change.
    #[serde(default)]
    pub theme: UiTheme,
    /// Drag-select in the conversation auto-copies to the clipboard and
    /// shows a notice. Opt-in via `/config`. Default off (avoids hijacking
    /// the clipboard, including Windows conhost QuickEdit).
    #[serde(default = "default_auto_copy_on_select")]
    pub auto_copy_on_select: bool,
    /// Auto-copy a rendered code block's raw source to the clipboard when the
    /// AI finishes emitting it. OFF by default — it silently overwrote the
    /// user's clipboard on every code-block reply (issue #699 feedback). Env
    /// `JEIKCODE_AUTO_COPY` overrides this when set. Explicit `/copy` is
    /// always available regardless of this setting. Read once at startup (like
    /// `theme`), so a change takes effect on restart, not via `/reload`.
    #[serde(default = "default_auto_copy_code_blocks")]
    pub auto_copy_code_blocks: bool,
    /// AI-generate the session name from the first turn (default on). When
    /// off, the session keeps the truncation name.
    #[serde(default = "default_ai_session_naming")]
    pub ai_session_naming: bool,
    /// Prefix a colored status dot (🟢 idle / 🟡 busy / 🔴 needs-approval) to
    /// the terminal tab/window title. Default on; turn off if your terminal
    /// shows emoji as monochrome tofu boxes.
    #[serde(default = "default_terminal_status_glyph")]
    pub terminal_status_glyph: bool,
    /// Maximum number of already-wrapped transcript rows written to the host
    /// terminal when a session is resumed. `None` selects a terminal-aware
    /// default; `Some(0)` disables the cap and restores the legacy full replay.
    /// This only limits presentation: runtime restores the full native session.
    #[serde(default)]
    pub history_replay_max_rows: Option<usize>,
    /// Whether resumed history replay is bounded. Disabling this keeps the
    /// configured row cap intact so re-enabling restores the previous limit.
    #[serde(default = "default_true")]
    pub truncate_resumed_history: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: UiTheme::default(),
            auto_copy_on_select: default_auto_copy_on_select(),
            auto_copy_code_blocks: default_auto_copy_code_blocks(),
            ai_session_naming: default_ai_session_naming(),
            terminal_status_glyph: default_terminal_status_glyph(),
            history_replay_max_rows: None,
            truncate_resumed_history: true,
        }
    }
}

/// UI colour palette selector.
///
/// - `Auto` (default): query the terminal's background colour via
///   OSC 11 at startup and pick light or dark accordingly. Terminals
///   that don't respond (macOS Terminal.app, Windows conhost) fall
///   back to dark.
/// - `Dark` / `Light`: skip detection, use the explicit palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiTheme {
    #[default]
    Auto,
    Dark,
    Light,
}

/// Why an attached image can (or cannot) reach a model that will process it —
/// the resolution behind [`Config::can_handle_attached_images`]. Lets the paste
/// gate tell the user WHY it rejected: nothing configured (switch model / set a
/// preprocessor) vs. a preprocessor IS set but its name doesn't resolve (a
/// typo), which the old blanket "未配置" message wrongly reported as absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageAttachSupport {
    /// The active model accepts images, or `vision_preprocessor_provider`
    /// resolves — the image will be handled.
    Supported,
    /// Active model is text-only and no `vision_preprocessor_provider` is set.
    Unconfigured,
    /// `vision_preprocessor_provider` IS set but does not resolve to a real
    /// model-selection id (typo'd / removed name). Carries the offending value.
    PreprocessorUnresolvable(String),
}

impl Config {
    /// True iff attaching an image to the active turn will reach a model
    /// that can process it — either the active provider accepts images
    /// directly, or `vision_preprocessor_provider` points at a real entry
    /// in `providers` that will OCR them before forwarding. Used by the
    /// TUIX Ctrl+V paste gate to decide whether to accept the image or
    /// reject with the "switch to a vision-capable model" hint.
    pub fn can_handle_attached_images(&self) -> bool {
        matches!(self.image_attach_support(), ImageAttachSupport::Supported)
    }

    /// Like [`Self::image_attach_support`], but uses the model that the live
    /// runtime actually selected instead of resolving the persisted default.
    /// Drivers with a runtime-local `/model` / `--provider` override must use
    /// this form or they can accept images for a text-only model (or reject
    /// them for a vision model) based on stale configuration.
    pub fn image_attach_support_for_model(&self, active_model: &str) -> ImageAttachSupport {
        // Prefer explicit config/protocol vision flags when the active model
        // resolves; fall back to name heuristics for runtime-local overrides.
        if let Ok(resolved) = self.resolve_model(Some(active_model)) {
            if resolved.accepts_images() {
                return ImageAttachSupport::Supported;
            }
        } else if let Ok(active_resolved) = self.resolve_model(None) {
            if active_resolved.model == active_model && active_resolved.accepts_images() {
                return ImageAttachSupport::Supported;
            }
        }
        if crate::util::model_name_suggests_vision(active_model) {
            return ImageAttachSupport::Supported;
        }
        match self.vision_preprocessor_provider.as_deref() {
            Some(k) if !k.is_empty() => {
                if self.resolve_model(Some(k)).is_ok() {
                    ImageAttachSupport::Supported
                } else {
                    ImageAttachSupport::PreprocessorUnresolvable(k.to_string())
                }
            }
            _ => ImageAttachSupport::Unconfigured,
        }
    }

    /// Resolved reason behind [`Self::can_handle_attached_images`] so the paste
    /// gate can distinguish "nothing configured" from "preprocessor configured
    /// but unresolvable" (a typo) and message accordingly.
    pub fn image_attach_support(&self) -> ImageAttachSupport {
        if let Ok(resolved) = self.resolve_model(None) {
            if resolved.accepts_images() {
                return ImageAttachSupport::Supported;
            }
            return self.image_attach_support_for_model(&resolved.model);
        }
        ImageAttachSupport::Unconfigured
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            default_provider: String::new(),
            evaluator_provider: None,
            default_workdir: None,
            providers: HashMap::new(),
            provider_accounts: HashMap::new(),
            models: HashMap::new(),
            default_model: None,
            datalog: Default::default(),
            notifications: Default::default(),
            network: Default::default(),
            security: Default::default(),
            auto_update: false,
            auto_update_interval_mins: 30,
            update_manifest_url: None,
            update_download_base: None,
            update_region: None,
            update_mirror: None,
            update_custom_mirrors: Vec::new(),
            telemetry: Default::default(),
            auto_commit: false,
            subagent: Default::default(),
            loop_config: Default::default(),
            coding: CodingConfig::default(),
            tools: ToolsConfig::default(),
            mcp: McpClientConfig::default(),
            vision_preprocessor_provider: None,
            language: None,
            ui: UiConfig::default(),
            plugin: PluginConfig::default(),
            web_search: WebSearchConfig::default(),
            keep_interrupted_context: true,
            github_logo: true,
            auto_git_sync: true,
            offline_mode: offline::OfflineMode::default(),
            offline_note: None,
            quarantined_providers: std::collections::BTreeMap::new(),
        }
    }
}

impl Config {
    /// Create a `Config` with `default_provider` set and all other fields at
    /// their defaults. Useful for tests and fallback paths: [`Default`] remains
    /// the single source of truth when fields are added, while callers only
    /// specify the provider name they actually care about.
    pub fn with_default_provider(default_provider: impl Into<String>) -> Self {
        Self {
            default_provider: default_provider.into(),
            ..Default::default()
        }
    }

    /// Validate the new-schema provider accounts and model profiles. Returns a
    /// diagnostic per problem (empty ⇒ valid). Pure — does not mutate. Checks
    /// account endpoint requirements, model→account referential integrity,
    /// context/token limits, and `default_model` resolvability. Mixed-schema
    /// loading (Task 3) uses this to quarantine, rather than fail, bad entries.
    pub fn validate_provider_accounts_and_models(&self) -> Vec<String> {
        let mut diags = Vec::new();
        for (id, account) in &self.provider_accounts {
            if account.provider.trim().is_empty() {
                diags.push(format!("provider account `{id}` is missing `provider`"));
                continue;
            }
            // A preset (or the custom-compatible fallback) without a built-in
            // base URL needs one supplied on the account.
            let preset = provider_preset::preset_or_compatible(&account.provider);
            if preset.default_base_url.is_none() && account.base_url.is_none() {
                diags.push(format!(
                    "provider account `{id}` uses `{}`, which has no default endpoint; set `base_url`",
                    account.provider
                ));
            }
        }
        for (id, model) in &self.models {
            if model.model.trim().is_empty() {
                diags.push(format!("model `{id}` is missing `model`"));
            }
            if model.account.trim().is_empty() {
                diags.push(format!("model `{id}` is missing `account`"));
            } else if !self.provider_accounts.contains_key(&model.account)
                // A model may reference a legacy provider (which projects to a
                // synthetic account of the same id) — that resolves, so accept it.
                && !self.providers.contains_key(&model.account)
            {
                diags.push(format!(
                    "model `{id}` references unknown account `{}`",
                    model.account
                ));
            }
            if model.context_window == 0 {
                diags.push(format!("model `{id}` has context_window = 0"));
            }
            if model.max_tokens == Some(0) {
                diags.push(format!("model `{id}` has max_tokens = 0"));
            }
        }
        if let Some(sel) = &self.default_model {
            if !self.models.contains_key(sel) {
                diags.push(format!(
                    "default_model `{sel}` does not match any model profile"
                ));
            }
        }
        diags
    }

    /// The unified account catalog: real `provider_accounts` plus one synthetic
    /// account projected from each legacy `[providers.*]` (design §5). On an
    /// exact id collision the new-schema account wins; see
    /// [`Self::model_catalog_collisions`] for the diagnostics. Read-only — never
    /// rewrites config.
    pub fn logical_accounts(&self) -> HashMap<String, ProviderAccountConfig> {
        let mut out: HashMap<String, ProviderAccountConfig> = HashMap::new();
        for (name, p) in &self.providers {
            out.insert(name.clone(), project_legacy_account(p));
        }
        // New-schema accounts take precedence on an exact id collision.
        for (id, a) in &self.provider_accounts {
            out.insert(id.clone(), a.clone());
        }
        out
    }

    /// The unified model catalog: real `models` plus one synthetic model
    /// projected from each legacy `[providers.*]` (keyed by the legacy provider
    /// name, so `default_provider` maps to the same selection id). New-schema
    /// models win on collision.
    pub fn logical_models(&self) -> HashMap<String, ModelProfileConfig> {
        let mut out: HashMap<String, ModelProfileConfig> = HashMap::new();
        for (name, p) in &self.providers {
            // Model id stays the legacy provider name (so `default_provider`
            // resolves); only the parent account folds for CodingPlan providers.
            let account = name.clone();
            out.insert(name.clone(), project_legacy_model(&account, p));
        }
        for (id, m) in &self.models {
            out.insert(id.clone(), m.clone());
        }
        out
    }

    /// Diagnostics for exact id collisions between new-schema entries and
    /// legacy provider names (the new-schema entry wins). Visible, not silent.
    pub fn model_catalog_collisions(&self) -> Vec<String> {
        let mut diags = Vec::new();
        for id in self.provider_accounts.keys() {
            if self.providers.contains_key(id) {
                diags.push(format!(
                    "provider account `{id}` collides with a legacy provider of the same name; the new-schema account wins"
                ));
            }
        }
        for id in self.models.keys() {
            if self.providers.contains_key(id) {
                diags.push(format!(
                    "model `{id}` collides with a legacy provider of the same name; the new-schema model wins"
                ));
            }
        }
        diags
    }

    /// The effective model selection id: the new `default_model` when set,
    /// otherwise the legacy `default_provider` (which projects to a synthetic
    /// model of the same id). `None` when neither is set. Bridges legacy and new
    /// selection for the single resolution boundary (Task 4).
    pub fn effective_model_selection(&self) -> Option<String> {
        self.default_model.clone().or_else(|| {
            let legacy = self.default_provider.trim();
            (!legacy.is_empty()).then(|| legacy.to_string())
        })
    }

    /// Convert a legacy `[providers.<name>]` into a new-schema account + model
    /// in place (design §5 rule 5/6). Removes the legacy entry. Pure in-memory
    /// mutation; the caller persists it through `ConfigStore` CAS. Errors if the
    /// provider is unknown or the target ids already exist in the new schema.
    pub fn upgrade_legacy_provider(&mut self, name: &str) -> Result<()> {
        let provider = self
            .providers
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("legacy provider `{name}` not found"))?;
        if self.provider_accounts.contains_key(name) || self.models.contains_key(name) {
            anyhow::bail!(
                "cannot upgrade `{name}`: a new-schema account or model already uses that id"
            );
        }
        let account = project_legacy_account(provider);
        let model = project_legacy_model(name, provider);
        // Note: manual upgrade keeps the model under its own account `name`;
        // CodingPlan grouping happens only via the read-only projection above.
        self.provider_accounts.insert(name.to_string(), account);
        self.models.insert(name.to_string(), model);
        self.providers.remove(name);
        // Keep the active selection pointing at the same model.
        if self.default_provider == name && self.default_model.is_none() {
            self.default_model = Some(name.to_string());
        }
        Ok(())
    }

    /// THE single provider/model resolution boundary (design §3.4, §10). Given a
    /// selection id (or `None` for the active [`Self::effective_model_selection`]),
    /// resolve the model profile, its account, the preset, environment API keys,
    /// and legacy projection into one flattened [`ResolvedModelConfig`] that
    /// provider construction consumes. Every consumer (footer, runtime, CLI
    /// overrides, daemon, respawn) must route through this, never re-derive from
    /// raw fields (§14.1). Errors are secret-safe: they name ids/models, never
    /// credentials.
    pub fn resolve_model(&self, selection: Option<&str>) -> Result<ResolvedModelConfig> {
        let selection_id = selection
            .map(str::to_string)
            .or_else(|| self.effective_model_selection())
            .ok_or_else(|| {
                anyhow::anyhow!("no model selected (set `default_model` or `default_provider`)")
            })?;
        let models = self.logical_models();
        let model = models
            .get(&selection_id)
            .ok_or_else(|| anyhow::anyhow!("model `{selection_id}` not found"))?;
        let accounts = self.logical_accounts();
        let account = accounts.get(&model.account).ok_or_else(|| {
            anyhow::anyhow!(
                "model `{selection_id}` references unknown account `{}`",
                model.account
            )
        })?;
        let preset = provider_preset::preset_or_compatible(&account.provider);
        let base_url = account
            .base_url
            .clone()
            .or_else(|| preset.default_base_url.map(str::to_string));
        let api_key = resolve_account_api_key(account, preset);
        Ok(ResolvedModelConfig {
            selection_id,
            account_id: model.account.clone(),
            provider_id: account.provider.clone(),
            provider_type: preset.provider_type.wire().to_string(),
            base_url,
            api_key,
            model: model.model.clone(),
            context_window: model.context_window,
            max_tokens: model.max_tokens,
            system_prompt: model.system_prompt.clone(),
            user_agent: account.user_agent.clone(),
            skip_tls_verify: account.skip_tls_verify,
            thinking_type: model.thinking_type.clone(),
            thinking_keep: model.thinking_keep.clone(),
            reasoning_history: model.reasoning_history.clone(),
            reasoning_effort: model.reasoning_effort.clone(),
            reasoning_levels: model.reasoning_levels.clone(),
            thinking_enabled: model.thinking_enabled,
            thinking_budget: model.thinking_budget,
            capable_model: model.capable_model,
            pricing: model.pricing,
            supports_vision: model.supports_vision,
            reasoning_model: model.reasoning_model,
            compat: account.compat.merged_with(&model.compat),
        })
    }

    /// A legacy-shaped [`ProviderConfig`] view of any selection id — a legacy
    /// `[providers.*]` key OR a new-schema model id (including a folded
    /// CodingPlan model). Consumers that still key off `config.providers`
    /// (the daemon live runtime, `/think`/`/effort`) call this so a new-schema
    /// selection resolves instead of returning `None`.
    ///
    /// Legacy providers are returned verbatim (raw api_key preserved for the
    /// caller's own env expansion); new-schema selections are reconstructed via
    /// [`Self::resolve_model`].
    pub fn provider_config_for_selection(&self, selection_id: &str) -> Option<ProviderConfig> {
        // New-schema entry wins on a colliding id — same precedence as
        // `resolve_model` / `update_selection_reasoning`, so read and write agree.
        if self.models.contains_key(selection_id) {
            return self
                .resolve_model(Some(selection_id))
                .ok()
                .map(|r| r.to_provider_config());
        }
        if let Some(p) = self.providers.get(selection_id) {
            return Some(p.clone());
        }
        self.resolve_model(Some(selection_id))
            .ok()
            .map(|r| r.to_provider_config())
    }

    /// Whether a selection id resolves to any provider/model (legacy or new
    /// schema). Replaces bare `config.providers.contains_key(id)` guards that
    /// would wrongly reject a new-schema selection. Short-circuits on the raw
    /// maps first so the common case avoids materializing the folded catalog.
    pub fn selection_exists(&self, selection_id: &str) -> bool {
        self.providers.contains_key(selection_id)
            || self.models.contains_key(selection_id)
            || self.logical_models().contains_key(selection_id)
    }

    /// Apply a mutation to a selection's thinking/reasoning fields regardless of
    /// which schema stores it: prefer the new-schema `[models.*]` entry, else
    /// the legacy `[providers.*]` entry. Returns `false` when `id` names no
    /// writable target (e.g. a purely projected legacy provider is writable via
    /// `providers`; a folded-only account is not). Used by `/think`, `/effort`,
    /// the daemon reasoning-effort + thinking setters so they work on new-schema
    /// models.
    pub fn update_selection_reasoning(
        &mut self,
        id: &str,
        f: impl FnOnce(ReasoningFieldsMut<'_>),
    ) -> bool {
        if let Some(m) = self.models.get_mut(id) {
            f(ReasoningFieldsMut {
                thinking_enabled: &mut m.thinking_enabled,
                thinking_budget: &mut m.thinking_budget,
                thinking_type: &mut m.thinking_type,
                thinking_keep: &mut m.thinking_keep,
                reasoning_history: &mut m.reasoning_history,
                reasoning_effort: &mut m.reasoning_effort,
            });
            true
        } else if let Some(p) = self.providers.get_mut(id) {
            f(ReasoningFieldsMut {
                thinking_enabled: &mut p.thinking_enabled,
                thinking_budget: &mut p.thinking_budget,
                thinking_type: &mut p.thinking_type,
                thinking_keep: &mut p.thinking_keep,
                reasoning_history: &mut p.reasoning_history,
                reasoning_effort: &mut p.reasoning_effort,
            });
            true
        } else {
            false
        }
    }

    /// Derive a globally unique account id (`base`, `base-2`, `base-3`, ...) by
    /// checking `provider_accounts` and legacy `providers` case-insensitively.
    pub fn unique_account_id(&self, base: &str, exclude: Option<&str>) -> String {
        first_available_with_suffix(base, |candidate| {
            self.provider_accounts
                .keys()
                .any(|k| exclude != Some(k.as_str()) && k.eq_ignore_ascii_case(candidate))
                || self
                    .providers
                    .keys()
                    .any(|k| exclude != Some(k.as_str()) && k.eq_ignore_ascii_case(candidate))
        })
    }

    /// Derive a globally unique model selection id (`base`, `base-2`, ...)
    /// across `models`, legacy `providers`, and folded catalog keys.
    pub fn unique_selection_id(&self, base: &str, exclude: Option<&str>) -> String {
        let logical = self.logical_models();
        first_available_with_suffix(base, |candidate| {
            self.models
                .keys()
                .any(|k| exclude != Some(k.as_str()) && k.eq_ignore_ascii_case(candidate))
                || self
                    .providers
                    .keys()
                    .any(|k| exclude != Some(k.as_str()) && k.eq_ignore_ascii_case(candidate))
                || logical
                    .keys()
                    .any(|k| exclude != Some(k.as_str()) && k.eq_ignore_ascii_case(candidate))
        })
    }

    /// Resolve `(selection_id, display_name)` for a model under `account`.
    ///
    /// Different accounts may share the same model `display_name` (bound to
    /// distinct `<account>/<display_name>` keys), while duplicate names within
    /// the same account automatically receive `-2`, `-3`, ... suffixes.
    pub fn resolve_unique_model_in_account(
        &self,
        account: &str,
        desired_display_name: &str,
        exclude_key: Option<&str>,
    ) -> (String, String) {
        let logical = self.logical_models();
        let account_prefix = format!("{account}/");
        let display_name = first_available_with_suffix(desired_display_name, |candidate| {
            logical.iter().any(|(k, profile)| {
                if exclude_key == Some(k.as_str()) || !profile.account.eq_ignore_ascii_case(account)
                {
                    return false;
                }
                if let Some(explicit) = profile
                    .display_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return explicit.eq_ignore_ascii_case(candidate);
                }
                if k.eq_ignore_ascii_case(candidate) {
                    return true;
                }
                k.len() > account_prefix.len()
                    && k[..account_prefix.len()].eq_ignore_ascii_case(&account_prefix)
                    && k[account_prefix.len()..].eq_ignore_ascii_case(candidate)
            })
        });
        let base_key = format!("{account}/{display_name}");
        let selection_id = self.unique_selection_id(&base_key, exclude_key);
        (selection_id, display_name)
    }
}

fn first_available_with_suffix(base: &str, is_taken: impl Fn(&str) -> bool) -> String {
    let trimmed = base.trim();
    if !is_taken(trimmed) {
        return trimmed.to_string();
    }
    (2..)
        .map(|n| format!("{trimmed}-{n}"))
        .find(|candidate| !is_taken(candidate))
        .unwrap_or_else(|| trimmed.to_string())
}

/// Mutable borrow of the reasoning/thinking fields common to a legacy
/// `ProviderConfig` and a new-schema `ModelProfileConfig`, so callers can toggle
/// them without caring which schema stores the selection. See
/// [`Config::update_selection_reasoning`].
pub struct ReasoningFieldsMut<'a> {
    pub thinking_enabled: &'a mut Option<bool>,
    pub thinking_budget: &'a mut Option<u32>,
    pub thinking_type: &'a mut Option<String>,
    pub thinking_keep: &'a mut Option<String>,
    pub reasoning_history: &'a mut Option<String>,
    pub reasoning_effort: &'a mut Option<String>,
}

/// Resolve an account's API key with environment fallbacks, mirroring
/// [`ProviderConfig::resolved_api_key`]: an explicit `$VAR`/`${VAR}` expands, a
/// bare env-var name resolves, anything else is a literal; otherwise fall back
/// to the preset's declared env var, then the wire-type env var, then
/// `JEIKCODE_API_KEY`.
fn resolve_account_api_key(
    account: &ProviderAccountConfig,
    preset: &provider_preset::ProviderPreset,
) -> Option<String> {
    if let Some(raw) = account.api_key.as_deref() {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            if trimmed.contains('$') {
                let expanded = provider::expand_env_vars(trimmed);
                if !expanded.trim().is_empty() {
                    return Some(expanded);
                }
            } else if let Ok(v) = std::env::var(trimmed) {
                if !v.trim().is_empty() {
                    return Some(v);
                }
            } else {
                return Some(trimmed.to_string());
            }
        }
    }
    let wire_env = match preset.provider_type {
        provider_preset::ProviderType::Anthropic => "ANTHROPIC_API_KEY",
        provider_preset::ProviderType::Gemini => "GEMINI_API_KEY",
        provider_preset::ProviderType::OpenAi | provider_preset::ProviderType::Responses => {
            "OPENAI_API_KEY"
        }
    };
    for env in [preset.api_key_env, Some(wire_env), Some("JEIKCODE_API_KEY")]
        .into_iter()
        .flatten()
    {
        if let Ok(v) = std::env::var(env) {
            if !v.trim().is_empty() {
                return Some(v);
            }
        }
    }
    None
}

/// Map a legacy `provider_type` wire string to the preset id whose
/// [`provider_preset::ProviderType`] matches, so the projected account resolves
/// to the correct wire protocol. The legacy `base_url` is carried on the account
/// and overrides the preset default, so the choice of preset only fixes the
/// protocol, never the endpoint.
fn legacy_provider_to_preset_id(provider_type: &str) -> &'static str {
    let lower = provider_type.trim().to_ascii_lowercase();
    if lower == "openai" {
        return "openai";
    }
    match provider_preset::ProviderType::from_alias(&lower) {
        Some(provider_preset::ProviderType::Anthropic) => "anthropic",
        Some(provider_preset::ProviderType::Responses) => "responses",
        Some(provider_preset::ProviderType::Gemini) => "gemini",
        Some(provider_preset::ProviderType::OpenAi) | None => "chat-completions",
    }
}

/// The prefix shipped before it became configurable.
///
/// Pinned here rather than in [`crate::endpoints`] on purpose: that module is
/// the one a distribution replaces wholesale to retarget a build, and
/// recognition of already-written `JeikCode-*` keys must survive that regardless
/// of what the replacement says.
/// CodingPlan provider folding is retired — every account is DIY-editable.
pub fn is_codingplan_provider_name(_name: &str) -> bool {
    false
}

#[cfg(test)]
mod codingplan_prefix_tests {
    use super::*;

    #[test]
    fn codingplan_special_casing_is_disabled() {
        assert!(!is_codingplan_provider_name("JeikCode"));
        assert!(!is_codingplan_provider_name("JeikCode-GLM-5.2"));
        assert!(!is_codingplan_provider_name("deepseek"));
        assert!(!is_codingplan_provider_name(""));
    }
}

/// Project a legacy provider into a synthetic [`ProviderAccountConfig`].
fn project_legacy_account(p: &ProviderConfig) -> ProviderAccountConfig {
    ProviderAccountConfig {
        provider: legacy_provider_to_preset_id(&p.provider_type).to_string(),
        display_name: None,
        api_key: p.api_key.clone(),
        base_url: p.base_url.clone(),
        user_agent: p.user_agent.clone(),
        skip_tls_verify: p.skip_tls_verify,
        enterprise_url: None,
        compat: Default::default(),
        ephemeral: p.ephemeral,
    }
}

/// Project a legacy provider into a synthetic [`ModelProfileConfig`] belonging to
/// `account_id`. The model's own id (the catalog key) stays the legacy provider
/// name at the call site, so `default_provider` keeps resolving; only the parent
/// account can differ (CodingPlan providers fold into a shared account).
fn project_legacy_model(account_id: &str, p: &ProviderConfig) -> ModelProfileConfig {
    ModelProfileConfig {
        account: account_id.to_string(),
        model: p.model.clone(),
        display_name: None,
        system_prompt: p.system_prompt.clone(),
        context_window: p.context_window,
        max_tokens: p.max_tokens,
        capable_model: p.capable_model,
        thinking_type: p.thinking_type.clone(),
        thinking_keep: p.thinking_keep.clone(),
        reasoning_history: p.reasoning_history.clone(),
        reasoning_effort: p.reasoning_effort.clone(),
        reasoning_levels: p.reasoning_levels.clone(),
        thinking_enabled: p.thinking_enabled,
        thinking_budget: p.thinking_budget,
        supports_vision: p.supports_vision,
        reasoning_model: p.reasoning_model,
        compat: p.compat.clone(),
        pricing: p.pricing,
    }
}

/// Controls the per-turn markdown datalog writer.
///
/// Privacy: datalog files contain the full request body (system prompt, messages,
/// tools). On Unix they are created private (0o700/0o600); Windows has no equivalent
/// create-mode bit, so files inherit the parent directory's ACLs — safe under the
/// default per-user `dir`, but not if `dir` points at a world-readable location on a
/// shared machine. Keep `dir` inside your user profile when enabling this.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatalogConfig {
    /// When false, `DatalogWriter` becomes a no-op and no files are created.
    /// Defaults to false (datalog is opt-in to avoid wasting disk space).
    #[serde(default = "default_false")]
    pub enabled: bool,
    /// Root directory under which datalog files are written. The per-project
    /// slug (`<basename>-<hash8>`) is always appended underneath, so two
    /// projects never collide. Accepted forms:
    /// - `None` (or omitted) → `~/.jeikcode/datalog/` (default)
    /// - Absolute path        → used as-is, not affected by /cd
    /// - `~/...`              → expanded relative to home, not affected by /cd
    /// - Relative path        → resolved against working_dir, follows /cd
    #[serde(default)]
    pub dir: Option<String>,
    /// Maximum disk space (in MB) allowed for datalog files before older logs are pruned.
    #[serde(default = "default_datalog_max_mb")]
    pub max_total_mb: u64,
    /// Maximum retention days for datalog files before automatic pruning.
    #[serde(default = "default_datalog_max_days")]
    pub max_days: u32,
}

/// Controls long-running task completion notifications.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationConfig {
    /// Master switch for all completion notifications.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Only notify when the turn runs for at least this many seconds.
    #[serde(default = "default_notification_min_duration_secs")]
    pub min_duration_secs: u64,
    /// Try terminal-native notification escape sequences first.
    #[serde(default = "default_true")]
    pub terminal: bool,
    /// Fall back to OS-native notifications when terminal protocols are unavailable.
    #[serde(default = "default_true")]
    pub system: bool,
    /// Emit BEL so terminals can play a sound or request attention.
    #[serde(default = "default_true")]
    pub bell: bool,
    /// Best-effort background-only behavior where the terminal protocol supports it.
    #[serde(default = "default_true")]
    pub background_only: bool,
}

/// Controls workspace-wide outbound network behavior.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NetworkConfig {
    #[serde(default)]
    pub proxy: ProxyConfig,
}

fn default_true() -> bool {
    true
}

fn deserialize_lenient_bool<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct LenientBoolVisitor;
    impl<'de> serde::de::Visitor<'de> for LenientBoolVisitor {
        type Value = bool;
        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a boolean or switch (true/false, on/off, yes/no)")
        }
        fn visit_bool<E>(self, v: bool) -> Result<bool, E> {
            Ok(v)
        }
        fn visit_i64<E>(self, v: i64) -> Result<bool, E> {
            Ok(v != 0)
        }
        fn visit_u64<E>(self, v: u64) -> Result<bool, E> {
            Ok(v != 0)
        }
        fn visit_str<E>(self, v: &str) -> Result<bool, E>
        where
            E: serde::de::Error,
        {
            match v.trim().to_ascii_lowercase().as_str() {
                "off" | "false" | "0" | "disable" | "disabled" | "no" | "none" | "hide" => {
                    Ok(false)
                }
                "on" | "true" | "1" | "enable" | "enabled" | "yes" | "show" => Ok(true),
                other => Err(E::custom(format!("invalid switch value: {other}"))),
            }
        }
    }
    deserializer.deserialize_any(LenientBoolVisitor)
}
fn default_false() -> bool {
    false
}
fn default_datalog_max_mb() -> u64 {
    512
}
fn default_datalog_max_days() -> u32 {
    7
}
fn default_notification_min_duration_secs() -> u64 {
    8
}

/// Resolve the effective AI-naming flag from the env override (if any) and the
/// config value. Env values "0"/"false"/"off" (case-insensitive, trimmed) disable;
/// any other env value enables; `None` ⇒ use the config value.
fn ai_session_naming_from_parts(env_val: Option<&str>, config_val: bool) -> bool {
    match env_val {
        Some(v) => !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        ),
        None => config_val,
    }
}

/// True when AI session naming should run. Env `JEIKCODE_AI_SESSION_NAMING`
/// ("0"/"false"/"off" ⇒ disabled) overrides the config value.
pub fn ai_session_naming_enabled(cfg: &Config) -> bool {
    ai_session_naming_from_parts(
        std::env::var("JEIKCODE_AI_SESSION_NAMING").ok().as_deref(),
        cfg.ui.ai_session_naming,
    )
}

/// Resolve the effective todo switch: env `JEIKCODE_TODO` (0/false/off vs 1/true/on)
/// overrides the config value; absent/empty env → config value.
pub fn todo_enabled_from_env(env: Option<&str>, cfg_value: bool) -> bool {
    match env.map(|s| s.trim().to_ascii_lowercase()) {
        Some(v) if v == "0" || v == "false" || v == "off" => false,
        Some(v) if v == "1" || v == "true" || v == "on" => true,
        _ => cfg_value,
    }
}

/// Resolve the effective `request_user_input` tool switch: DEFAULT-ON semantics.
/// Returns `false` only when `env` is `Some("")`/`"0"`/`"false"`/`"off"` (case-insensitive,
/// trimmed).  `None` (unset) or any other value → `true`.
///
/// Opt-out: set `JEIKCODE_REQUEST_USER_INPUT=0` (or `false`/`off`) to disable.
///
/// Called by `jeikcode-coding`'s tool-mount gate (`request_user_input_switch_enabled`).
///
/// NOTE: `jeikcode-capabilities`' tool-registration gate contains an INTENTIONAL
/// DUPLICATE of this logic — it cannot call this helper because `jeikcode-config` is not
/// a dependency of the capabilities `tools` feature layer.  If you change the logic here
/// you MUST mirror the change in
/// `jeikcode-capabilities/src/tools/mod.rs` (the `request_user_input_on` block), and
/// vice versa.
pub fn request_user_input_enabled_from_env(env: Option<&str>) -> bool {
    match env.map(|s| s.trim().to_ascii_lowercase()) {
        Some(v) if v == "0" || v == "false" || v == "off" || v.is_empty() => false,
        _ => true, // default ON — unset, or any other value
    }
}

impl Default for DatalogConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            // Pre-fill the default root so it round-trips into config.toml on
            // first save — users see exactly where logs go without having to
            // discover that "unset == ~/.jeikcode/datalog". Resolver still
            // treats this string the same as `None` (project slug appended).
            dir: Some("~/.jeikcode/datalog".to_string()),
            max_total_mb: default_datalog_max_mb(),
            max_days: default_datalog_max_days(),
        }
    }
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            min_duration_secs: default_notification_min_duration_secs(),
            terminal: true,
            system: true,
            bell: true,
            background_only: true,
        }
    }
}

/// Serialize the `[datalog]` section with help comments so users editing
/// config.toml by hand can discover the options without reading the source.
/// `enabled` and `dir` are always emitted as real values — the default `dir`
/// (`~/.jeikcode/datalog`) is shown explicitly so users see exactly where
/// logs go without having to discover that "unset == default".
fn render_datalog_section(cfg: &DatalogConfig) -> String {
    let mut out = String::new();
    out.push_str("\n# Per-turn datalog. Each turn writes a markdown summary; each LLM\n");
    out.push_str("# round appends its final request to the paired JSONL file.\n");
    out.push_str(
        "# Logs contain raw prompts, responses, tool inputs and tool outputs; protect them\n",
    );
    out.push_str(
        "# as sensitive data. JeikCode creates project directories/files as 0700/0600 on Unix.\n",
    );
    out.push_str("# A per-project subdirectory is always appended under `dir` so multiple\n");
    out.push_str("# projects never share a bucket.\n");
    out.push_str("# - enabled = false        -> disable logging entirely (default: false)\n");
    out.push_str(
        "# - dir = \"~/.jeikcode/datalog\" -> default (follows $JEIKCODE_HOME, ignores /cd)\n",
    );
    out.push_str("# - dir = \"/abs/path\"      -> absolute, fixed (unaffected by /cd)\n");
    out.push_str("# - dir = \"rel/path\"       -> joined with current working_dir, follows /cd\n");
    out.push_str("[datalog]\n");
    out.push_str(&format!("enabled = {}\n", cfg.enabled));
    let dir_value = cfg.dir.as_deref().unwrap_or("~/.jeikcode/datalog");
    let escaped = dir_value.replace('\\', "\\\\").replace('"', "\\\"");
    out.push_str(&format!("dir = \"{}\"\n", escaped));
    out.push_str(&format!("max_total_mb = {}\n", cfg.max_total_mb));
    out.push_str(&format!("max_days = {}\n", cfg.max_days));
    out
}

/// Re-emit provider tables that failed strict validation on load, verbatim,
/// so a write-back preserves the user's malformed `[providers.<name>]` text
/// rather than silently dropping it (see [`Config::quarantined_providers`]).
/// Rendered through the toml serializer so key quoting round-trips exactly to
/// what the loader reads back.
///
/// All entries are serialized in a SINGLE pass. Emitting them one at a time
/// produced a separate `[providers]` header for every *non-table* value (e.g.
/// `providers.Foo = "bar"`), and two such headers are a duplicate-table TOML
/// error that would corrupt the file on write-back. Serializing the whole map
/// at once groups any scalar entries under one `[providers]` header while each
/// table entry still gets its own `[providers.<name>]`.
fn render_quarantined_providers(
    quarantined: &std::collections::BTreeMap<String, toml::Value>,
) -> String {
    if quarantined.is_empty() {
        return String::new();
    }
    let mut providers = toml::map::Map::new();
    for (name, value) in quarantined {
        providers.insert(name.clone(), value.clone());
    }
    let mut wrapper = toml::map::Map::new();
    wrapper.insert("providers".to_string(), toml::Value::Table(providers));
    // Values we deserialized from disk always re-serialize; if the batch somehow
    // can't, drop it rather than write a corrupt file.
    let Ok(section) = toml::to_string_pretty(&toml::Value::Table(wrapper)) else {
        return String::new();
    };
    let mut out = String::new();
    out.push_str("\n# The provider section(s) below failed validation on load and were\n");
    out.push_str("# kept as-is so nothing you wrote is lost. Fix or delete them; until\n");
    out.push_str("# then they are ignored (see the startup warning for the reason).\n\n");
    out.push_str(section.trim_end());
    out.push('\n');
    out
}

fn render_notifications_section(cfg: &NotificationConfig) -> String {
    let mut out = String::new();
    out.push_str("\n# Long-running task completion notifications.\n");
    out.push_str("# Strategy: terminal-native notifications first (kitty / WezTerm / iTerm2),\n");
    out.push_str(
        "# then OS-native fallback when available (macOS osascript, Linux notify-send).\n",
    );
    out.push_str("# Windows TUI uses BEL. The WebUI and desktop raise a separate OS toast.\n");
    out.push_str("# Clicking that toast opens the session on Windows, macOS, and Linux.\n");
    out.push_str("# `background_only` is best-effort: focus-aware terminal protocols honor it,\n");
    out.push_str("# while some OS fallbacks may still notify even if JeikCode is focused.\n");
    out.push_str("[notifications]\n");
    out.push_str(&format!("enabled = {}\n", cfg.enabled));
    out.push_str(&format!("min_duration_secs = {}\n", cfg.min_duration_secs));
    out.push_str(&format!("terminal = {}\n", cfg.terminal));
    out.push_str(&format!("system = {}\n", cfg.system));
    out.push_str(&format!("bell = {}\n", cfg.bell));
    out.push_str(&format!("background_only = {}\n", cfg.background_only));
    out
}

fn render_network_section(cfg: &NetworkConfig) -> String {
    let mut out = String::new();
    out.push_str("\n# Network proxy policy shared by all outbound HTTP clients.\n");
    out.push_str("# Modes:\n");
    out.push_str(
        "# - follow_system  -> follow the launch environment / system proxy state (default)\n",
    );
    out.push_str(
        "# - default_proxy  -> pin the proxy values below and reuse them on future launches\n",
    );
    out.push_str("# - no_proxy       -> disable proxy resolution entirely\n");
    out.push_str("[network.proxy]\n");
    out.push_str(&format!("mode = \"{}\"\n", cfg.proxy.mode.label()));
    match &cfg.proxy.http {
        Some(v) => out.push_str(&format!("http = \"{}\"\n", escape_toml(v))),
        None => out.push_str("# http = \"http://127.0.0.1:7890\"\n"),
    }
    match &cfg.proxy.https {
        Some(v) => out.push_str(&format!("https = \"{}\"\n", escape_toml(v))),
        None => out.push_str("# https = \"http://127.0.0.1:7890\"\n"),
    }
    match &cfg.proxy.all {
        Some(v) => out.push_str(&format!("all = \"{}\"\n", escape_toml(v))),
        None => out.push_str("# all = \"socks5://127.0.0.1:7890\"\n"),
    }
    match &cfg.proxy.no_proxy {
        Some(v) => out.push_str(&format!("no_proxy = \"{}\"\n", escape_toml(v))),
        None => out.push_str("# no_proxy = \"localhost,127.0.0.1\"\n"),
    }
    out
}

fn render_security_section(cfg: &SecurityConfig) -> String {
    let net = cfg.network.normalized();
    let mut out = String::new();
    out.push_str("\n# Outbound network & SSRF security policies (cloud metadata endpoints are always blocked).\n");
    out.push_str("# Modes: strict | local | custom\n");
    out.push_str("[security.network.web_fetch]\n");
    out.push_str(&format!("mode = \"{}\"\n", net.web_fetch.mode.label()));
    out.push_str(&format!(
        "allow_loopback = {}\n",
        net.web_fetch.allow_loopback
    ));
    out.push_str(&format!(
        "allow_private = {}\n",
        net.web_fetch.allow_private
    ));
    out.push_str(&format!(
        "allow_link_local = {}\n",
        net.web_fetch.allow_link_local
    ));
    out.push_str(&format!("allow_cgnat = {}\n", net.web_fetch.allow_cgnat));
    out.push_str("\n[security.network.upstream_models]\n");
    out.push_str(&format!(
        "mode = \"{}\"\n",
        net.upstream_models.mode.label()
    ));
    out.push_str(&format!(
        "allow_loopback = {}\n",
        net.upstream_models.allow_loopback
    ));
    out.push_str(&format!(
        "allow_private = {}\n",
        net.upstream_models.allow_private
    ));
    out.push_str(&format!(
        "allow_link_local = {}\n",
        net.upstream_models.allow_link_local
    ));
    out.push_str(&format!(
        "allow_cgnat = {}\n",
        net.upstream_models.allow_cgnat
    ));
    out
}

fn render_telemetry_section(cfg: &TelemetryConfig) -> String {
    if cfg.enabled.is_none() && cfg.endpoint.is_none() {
        return String::new();
    }

    let mut out = String::new();
    out.push_str("\n# Anonymous telemetry. Omit `enabled` for the default enabled behavior.\n");
    out.push_str("# Set `enabled = false` to opt out persistently.\n");
    out.push_str("[telemetry]\n");
    if let Some(enabled) = cfg.enabled {
        out.push_str(&format!("enabled = {}\n", enabled));
    }
    if let Some(endpoint) = cfg.endpoint.as_deref() {
        out.push_str(&format!("endpoint = \"{}\"\n", escape_toml(endpoint)));
    }
    out
}

fn escape_toml(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Render a documentation comment about the layered instruction file system.
/// Always emitted (even on first save) so users discover the feature.
fn render_instructions_section() -> String {
    let mut out = String::new();
    out.push_str("\n# Project instructions — customize AI behavior via Markdown files.\n");
    out.push_str("# JeikCode loads instructions from two levels (low → high priority):\n");
    out.push_str("#\n");
    out.push_str("#   1. ~/.jeikcode/AGENTS.md or JEIKCODE.md (global — your personal defaults)\n");
    out.push_str("#\n");
    out.push_str(
        "#   2. <project>/AGENTS.md               (project — team-shared, commit to git)\n",
    );
    out.push_str("#      or <project>/.jeikcode.md\n");
    out.push_str("#      or <project>/JEIKCODE.md\n");
    out.push_str("#      or <project>/CLAUDE.md / claude.md (Claude Code compat)\n");
    out.push_str("#\n");
    out.push_str("# Higher priority files appear later in the prompt (recency effect).\n");
    out.push_str(
        "# Use /status to see which files are loaded. Use /init to generate a template.\n",
    );
    out.push_str("#\n");
    out.push_str("# Example ~/.jeikcode/JEIKCODE.md:\n");
    out.push_str("#   ## Global Preferences\n");
    out.push_str("#   - Reply in Chinese\n");
    out.push_str("#   - Don't add AI co-author tags to commits\n");
    out.push_str("#\n");
    out.push_str("# Example <project>/.jeikcode.md:\n");
    out.push_str("#   ## Project Rules\n");
    out.push_str("#   - This is a Rust workspace with 5 crates\n");
    out.push_str("#   - Use anyhow::Result for error handling\n");
    out.push_str("#   - All public APIs must have doc comments\n");
    out
}

fn render_hooks_json_section() -> String {
    let mut out = String::new();
    out.push_str("\n# Lifecycle hooks — configure in separate JSON files:\n");
    out.push_str("#   ~/.jeikcode/hooks.json       (global hooks)\n");
    out.push_str("#   <project>/.hooks.json         (project hooks, override global by name)\n");
    out.push_str("#\n");
    out.push_str("# Example hooks.json:\n");
    out.push_str("#   {\n");
    out.push_str("#     \"hooks\": {\n");
    out.push_str("#       \"audit-all\": {\n");
    out.push_str("#         \"event\": \"pre_tool_use\",\n");
    out.push_str("#         \"command\": \"echo \\\"$(date) $JEIKCODE_TOOL_NAME\\\" >> ~/.jeikcode/audit.log\"\n");
    out.push_str("#       },\n");
    out.push_str("#       \"block-rm\": {\n");
    out.push_str("#         \"event\": \"pre_tool_use\",\n");
    out.push_str("#         \"matcher\": \"bash\",\n");
    out.push_str("#         \"command\": \"your-safety-check.sh\",\n");
    out.push_str("#         \"timeout_ms\": 5000\n");
    out.push_str("#       }\n");
    out.push_str("#     }\n");
    out.push_str("#   }\n");
    out.push_str("#\n");
    out.push_str("# Events: pre_tool_use, post_tool_use, session_start, session_end\n");
    out.push_str("# Env vars: JEIKCODE_HOOK_EVENT, JEIKCODE_TOOL_NAME, JEIKCODE_HOOK_CONTEXT\n");
    out.push_str("# PreToolUse stdout: {\"action\":\"allow\"} or {\"action\":\"block\",\"reason\":\"...\"}\n");
    out
}

impl Config {
    /// Context window of the active selection, resolved through the single
    /// [`Self::resolve_model`] boundary (§14.1) so the displayed window can never
    /// diverge from what the runtime builds. Falls back to 128_000 when nothing
    /// resolves. For a legacy config this equals the old
    /// `providers[default_provider].context_window` lookup (the legacy provider
    /// projects to a model of the same id), so behavior is unchanged.
    pub fn default_context_window(&self) -> usize {
        self.resolve_model(None)
            .map(|r| r.context_window)
            .unwrap_or(128_000)
    }

    pub fn load(path: &Path) -> Result<Self> {
        Self::load_with_diagnostics(path).map(|(config, _warnings)| config)
    }

    /// Strictly validate every section in a config file.
    ///
    /// Use this at persistence and seed-import boundaries where accepting a
    /// partially valid document would incorrectly bless malformed input.
    pub fn load_strict(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read config: {}", path.display()))?;
        Self::parse_disk_content(&content, path)
    }

    /// Load a user-edited config while isolating invalid provider sections.
    ///
    /// The strict [`Self::load_strict`] path remains the validation boundary
    /// for seeds and writes. Interactive startup uses the diagnostics so one
    /// malformed `[providers.<name>]` table cannot silently disappear.
    pub fn load_with_diagnostics(path: &Path) -> Result<(Self, Vec<String>)> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read config: {}", path.display()))?;
        Self::parse_disk_content_tolerant(&content, path)
    }

    pub(crate) fn parse_disk_content(content: &str, path: &Path) -> Result<Self> {
        let config: Config = toml::from_str(content)
            .map_err(|e| anyhow::anyhow!("Failed to parse config {}: {e}", path.display()))?;
        Ok(config)
    }

    pub(crate) fn parse_disk_content_tolerant(
        content: &str,
        path: &Path,
    ) -> Result<(Self, Vec<String>)> {
        let mut document: toml::Value = toml::from_str(content)
            .map_err(|e| anyhow::anyhow!("Failed to parse config {}: {e}", path.display()))?;
        let mut warnings = Vec::new();
        let mut quarantined: std::collections::BTreeMap<String, toml::Value> =
            std::collections::BTreeMap::new();

        if let Some(providers) = document
            .get_mut("providers")
            .and_then(toml::Value::as_table_mut)
        {
            let names: Vec<String> = providers.keys().cloned().collect();
            for name in names {
                let Some(value) = providers.get(&name).cloned() else {
                    continue;
                };
                // Validate against a clone so the original raw value survives to
                // be quarantined verbatim on the error path.
                if let Err(error) = value.clone().try_into::<ProviderConfig>() {
                    providers.remove(&name);
                    warnings.push(format!("[providers.{name}] was ignored: {error}"));
                    quarantined.insert(name, value);
                }
            }
        }

        let mut config: Config = document
            .try_into()
            .map_err(|e| anyhow::anyhow!("Failed to parse config {}: {e}", path.display()))?;
        config.quarantined_providers = quarantined;
        if config
            .quarantined_providers
            .contains_key(&config.default_provider)
        {
            let unavailable = config.default_provider.clone();
            if let Some(fallback) = config.providers.keys().min().cloned() {
                config.default_provider = fallback.clone();
                warnings.push(format!(
                    "default_provider \"{unavailable}\" was unavailable; using \"{fallback}\""
                ));
            } else {
                warnings.push(format!(
                    "default_provider \"{unavailable}\" was unavailable; no valid providers remain"
                ));
            }
        }
        Ok((config, warnings))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        crate::store::ConfigStore::new(path).replace(self)?;
        Ok(())
    }

    pub(crate) fn serialize_for_disk(&self, disk: Option<&Config>) -> Result<String> {
        // Filter out ephemeral providers (e.g. OAuth /login) — they live in memory only.
        let mut persistent = self.clone();
        persistent.providers.retain(|_, v| !v.ephemeral);
        // Same for ephemeral provider accounts (their api_key is runtime-only),
        // and drop any model profile that would be orphaned by that removal so
        // the saved file never references a stripped account.
        let ephemeral_accounts: std::collections::HashSet<String> = self
            .provider_accounts
            .iter()
            .filter(|(_, a)| a.ephemeral)
            .map(|(k, _)| k.clone())
            .collect();
        persistent.provider_accounts.retain(|_, a| !a.ephemeral);
        persistent
            .models
            .retain(|_, m| !ephemeral_accounts.contains(&m.account));
        // If `default_model` pointed at a now-stripped ephemeral model, don't
        // persist a dangling selection — restore the disk value if we have one,
        // else clear it so `resolve_model(None)` falls back cleanly.
        if let Some(sel) = persistent.default_model.clone() {
            if !persistent.models.contains_key(&sel) && !persistent.providers.contains_key(&sel) {
                persistent.default_model = disk.and_then(|d| d.default_model.clone());
            }
        }
        // If default_provider is ephemeral, don't change the saved default
        if !self
            .providers
            .get(&self.default_provider)
            .map(|p| !p.ephemeral)
            .unwrap_or(true)
        {
            // Restore original default from disk if possible
            if let Some(disk) = disk {
                persistent.default_provider = disk.default_provider.clone();
            }
        }
        let mut content = toml::to_string_pretty(&persistent)?;
        content.push_str(&render_datalog_section(&self.datalog));
        content.push_str(&render_notifications_section(&self.notifications));
        content.push_str(&render_network_section(&self.network));
        content.push_str(&render_security_section(&self.security));
        content.push_str(&render_telemetry_section(&self.telemetry));
        content.push_str(&render_instructions_section());
        content.push_str(&render_hooks_json_section());
        content.push_str(&render_quarantined_providers(&self.quarantined_providers));
        Ok(content)
    }

    /// The active provider resolved to a legacy-shaped [`ProviderConfig`], via
    /// the unified catalog so a new-schema / folded-CodingPlan selection resolves
    /// (its id no longer lives in `config.providers`). Falls back to the first
    /// catalog model when the selection is empty or dangling, so the TUI still
    /// boots and the user can self-correct via `/provider`.
    pub fn active_provider(&self, override_name: Option<&str>) -> Result<ProviderConfig> {
        let selection = override_name
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| self.effective_model_selection());
        let first_catalog = || {
            let mut ids: Vec<String> = self.logical_models().into_keys().collect();
            ids.sort();
            ids.into_iter().next()
        };
        let name = selection
            .filter(|s| self.selection_exists(s))
            .or_else(first_catalog)
            .ok_or_else(|| anyhow::anyhow!("No providers configured — run /provider"))?;
        self.provider_config_for_selection(&name)
            .ok_or_else(|| anyhow::anyhow!("No providers configured — run /provider"))
    }

    /// Resolve the config dir. Pure function for testability —
    /// `config_dir()` is a thin wrapper that injects real env + real home.
    fn resolve_config_dir(env_jeikcode_home: Option<String>, home: Option<PathBuf>) -> PathBuf {
        if let Some(p) = env_jeikcode_home.filter(|s| !s.is_empty()) {
            return PathBuf::from(p);
        }
        let home_dir = home.unwrap_or_else(|| PathBuf::from("."));
        home_dir.join(".jeikcode")
    }

    pub fn config_dir() -> PathBuf {
        // Test-only isolation seam. Checked BEFORE the memo below (and never
        // memoized): a guard gives THIS thread a private home. Always compiled —
        // integration tests link the crate's own lib build, which never sees the
        // dev-dependency's `test-util` feature, so a gated check would silently do
        // nothing there. Production never installs an override.
        if let Some(home) = crate::test_util::overridden_home() {
            return home;
        }
        // Resolved ONCE: the home root must not change mid-process, otherwise a
        // write and a read of the same logical path can land in two different
        // buckets (the parallel-test flake). Runtime code is forbidden from writing
        // the path env vars (see the daemon env guard).
        static RESOLVED: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        RESOLVED
            .get_or_init(|| {
                Self::resolve_config_dir(
                    std::env::var("JEIKCODE_HOME")
                        .ok()
                        .filter(|s| !s.is_empty()),
                    crate::util::real_home_dir(),
                )
            })
            .clone()
    }

    pub fn default_path() -> PathBuf {
        Self::config_dir().join("config.toml")
    }

    /// FIRST-RUN ONLY config seed for offline / managed deploys (e.g. a government
    /// intranet that ships a bundled `jeikcode-default-config.toml` next to the
    /// binary and points `--seed-config` / `JEIKCODE_SEED_CONFIG` at it).
    ///
    /// If `config_path` does NOT yet exist and `seed_source` is a readable, parseable
    /// config, copy it into place so the very first launch is already configured (no
    /// per-machine setup). The user then owns that writable copy — this NEVER
    /// overwrites an existing config, so the launcher can pass the flag unconditionally.
    ///
    /// Every failure mode is non-fatal and returned (not panicked / logged here) so the
    /// caller can warn and fall back to normal onboarding — a bad seed must never block
    /// startup. The raw file is copied verbatim (comments/formatting preserved), only
    /// after `Config::load` confirms it parses.
    pub fn seed_user_config(config_path: &Path, seed_source: Option<&Path>) -> SeedOutcome {
        if config_path.exists() {
            return SeedOutcome::AlreadyConfigured;
        }
        let Some(src) = seed_source else {
            return SeedOutcome::NoSource;
        };
        // Validate by loading (read + toml parse + migrations) before adopting, so a
        // malformed seed can't wedge the user into a broken config.
        let seed = match Config::load_strict(src) {
            Ok(c) => c,
            Err(e) => return SeedOutcome::Invalid(e.to_string()),
        };
        // Parse-valid is not enough: a seed whose `default_provider` is empty or
        // doesn't name a real `[providers.*]` entry (an easy IT typo) would copy in
        // fine, then launch the user into a config that EXISTS but has no working
        // provider — and because it exists, onboarding won't fire, so there's no
        // recovery hint. Reject it here so we fall back to onboarding instead.
        if seed.default_provider.is_empty() {
            return SeedOutcome::Invalid("seed config has no default_provider set".to_string());
        }
        if !seed.providers.contains_key(&seed.default_provider) {
            return SeedOutcome::Invalid(format!(
                "seed config default_provider \"{}\" does not match any [providers.*] entry",
                seed.default_provider
            ));
        }
        if let Some(parent) = config_path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                return SeedOutcome::IoError(e.to_string());
            }
        }
        if let Err(e) = std::fs::copy(src, config_path) {
            return SeedOutcome::IoError(e.to_string());
        }
        SeedOutcome::Seeded
    }
}

/// Result of [`Config::seed_user_config`]. Only `Seeded` changed anything on disk.
#[derive(Debug, PartialEq, Eq)]
pub enum SeedOutcome {
    /// Copied the seed into `config_path`.
    Seeded,
    /// The user already had a config — left untouched (the common steady-state case).
    AlreadyConfigured,
    /// No `--seed-config` / `JEIKCODE_SEED_CONFIG` provided (the default for normal builds).
    NoSource,
    /// Seed file was unreadable or not a valid config — skipped, keep onboarding.
    Invalid(String),
    /// Filesystem error creating/writing the target — skipped, keep onboarding.
    IoError(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    // NOTE: the provider-type key in TOML is `type` (ProviderConfig uses
    // #[serde(rename = "type")]), NOT `provider_type`.
    const SEED_TOML: &str = "default_provider = \"glm-internal\"\n\
        [providers.glm-internal]\n\
        type = \"openai\"\n\
        base_url = \"http://gw.internal/v1\"\n\
        model = \"glm-5.2\"\n\
        api_key = \"internal\"\n";

    #[test]
    fn seed_copies_when_no_user_config() {
        let dir = tempfile::tempdir().unwrap();
        let seed = dir.path().join("jeikcode-default-config.toml");
        std::fs::write(&seed, SEED_TOML).unwrap();
        let target = dir.path().join("home/.jeikcode/config.toml");

        let outcome = Config::seed_user_config(&target, Some(&seed));
        assert_eq!(outcome, SeedOutcome::Seeded);
        assert!(target.exists(), "seed must create the user config");
        // Copied verbatim + parses to the internal provider default.
        let loaded = Config::load(&target).unwrap();
        assert_eq!(loaded.default_provider, "glm-internal");
    }

    #[test]
    fn seed_never_overwrites_existing_config() {
        let dir = tempfile::tempdir().unwrap();
        let seed = dir.path().join("seed.toml");
        std::fs::write(&seed, SEED_TOML).unwrap();
        let target = dir.path().join("config.toml");
        std::fs::write(&target, "default_provider = \"mine\"\n").unwrap();

        let outcome = Config::seed_user_config(&target, Some(&seed));
        assert_eq!(outcome, SeedOutcome::AlreadyConfigured);
        // User's file is untouched.
        assert!(std::fs::read_to_string(&target).unwrap().contains("mine"));
    }

    #[test]
    fn seed_no_source_is_noop() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("config.toml");
        assert_eq!(
            Config::seed_user_config(&target, None),
            SeedOutcome::NoSource
        );
        assert!(!target.exists());
    }

    #[test]
    fn seed_rejects_malformed_source() {
        let dir = tempfile::tempdir().unwrap();
        let seed = dir.path().join("bad.toml");
        std::fs::write(&seed, "this = is = not valid toml =\n").unwrap();
        let target = dir.path().join("config.toml");

        let outcome = Config::seed_user_config(&target, Some(&seed));
        assert!(matches!(outcome, SeedOutcome::Invalid(_)));
        assert!(!target.exists(), "a bad seed must not create a config");
    }

    #[test]
    fn auto_update_defaults_to_false_when_missing() {
        assert!(
            !Config::default().auto_update,
            "Default::default must not auto-upgrade"
        );
        assert_eq!(Config::default().auto_update_interval_mins, 30);
        // Missing key in TOML must also stay off (serde default for bool).
        let cfg: Config = toml::from_str("default_provider = \"x\"").unwrap();
        assert!(!cfg.auto_update);
        assert_eq!(cfg.auto_update_interval_mins, 30);
        let cfg_on: Config = toml::from_str("auto_update = true\nauto_update_mins = 15").unwrap();
        assert!(cfg_on.auto_update);
        assert_eq!(cfg_on.auto_update_interval_mins, 15);
        let cfg_alias: Config = toml::from_str("auto-update-sec = 45").unwrap();
        assert_eq!(cfg_alias.auto_update_interval_mins, 45);
    }

    #[test]
    fn tolerant_load_skips_only_the_invalid_provider() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            r#"
default_provider = "JeikCode"
auto_update = false

[providers.JeikCode]
type = "openai"
base_url = "https://example.com/v1"
api_key = "valid"
model = "glm-5.2"

[providers.MyDeepSeek]
base_url = "https://api.siliconflow.cn/v1"
api_key = "also-secret"
model = "deepseek-ai/DeepSeek-V4-Pro"
capable_model = 1
"#,
        )
        .unwrap();

        assert!(
            Config::load_strict(&path).is_err(),
            "strict validation must continue rejecting the malformed file"
        );

        let default_load = Config::load(&path).unwrap();
        assert!(default_load.providers.contains_key("JeikCode"));
        assert!(!default_load.providers.contains_key("MyDeepSeek"));

        let (config, warnings) = Config::load_with_diagnostics(&path).unwrap();
        assert_eq!(config.default_provider, "JeikCode");
        assert!(!config.auto_update);
        assert_eq!(config.providers.len(), 1);
        assert!(config.providers.contains_key("JeikCode"));
        assert!(!config.providers.contains_key("MyDeepSeek"));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("[providers.MyDeepSeek]"));
        assert!(warnings[0].contains("missing field"));
        assert!(
            !warnings[0].contains("also-secret"),
            "diagnostics must not expose provider credentials"
        );

        // The invalid section is quarantined verbatim (not discarded) so a
        // write-back can preserve it.
        assert!(config.quarantined_providers.contains_key("MyDeepSeek"));
        assert!(!config.quarantined_providers.contains_key("JeikCode"));
    }

    #[test]
    fn serialize_round_trip_preserves_a_quarantined_provider() {
        let source = r#"
default_provider = "Valid"

[providers.Valid]
type = "openai"
model = "working-model"

[providers.Broken]
model = "missing-type"
api_key = "keep-me-secret"
"#;
        let (config, warnings) =
            Config::parse_disk_content_tolerant(source, Path::new("x")).unwrap();
        assert_eq!(config.providers.len(), 1);
        assert_eq!(warnings.len(), 1);

        // Serialize (as a write-back would) then reload: the Broken section and
        // its fields survive, and it is still isolated from the typed view.
        let rendered = config.serialize_for_disk(None).unwrap();
        assert!(rendered.contains("[providers.Broken]"));
        assert!(rendered.contains("missing-type"));
        assert!(rendered.contains("keep-me-secret"));

        let (reloaded, rewarnings) =
            Config::parse_disk_content_tolerant(&rendered, Path::new("x")).unwrap();
        assert_eq!(reloaded.default_provider, "Valid");
        assert!(reloaded.providers.contains_key("Valid"));
        assert!(!reloaded.providers.contains_key("Broken"));
        assert!(reloaded.quarantined_providers.contains_key("Broken"));
        assert_eq!(rewarnings.len(), 1);
    }

    #[test]
    fn serialize_round_trip_survives_multiple_non_table_providers() {
        // Two providers written as inline scalars (`providers.Foo = "..."`) both
        // fail validation. Emitting them one-per-`to_string_pretty` call produced
        // two `[providers]` headers — a duplicate-table TOML error that corrupted
        // the file on write-back. A single serialize pass must round-trip cleanly.
        let source = r#"
default_provider = "V"

[providers.V]
type = "openai"
model = "m"

[providers]
Foo = "one"
Baz = "two"
"#;
        let (config, warnings) =
            Config::parse_disk_content_tolerant(source, Path::new("x")).unwrap();
        assert_eq!(config.providers.len(), 1);
        assert_eq!(warnings.len(), 2);

        let rendered = config.serialize_for_disk(None).unwrap();
        // The critical assertion: the written file must re-parse (not corrupt).
        let (reloaded, _) = Config::parse_disk_content_tolerant(&rendered, Path::new("x"))
            .expect("write-back must produce valid TOML for multiple non-table providers");
        assert!(reloaded.providers.contains_key("V"));
        assert!(reloaded.quarantined_providers.contains_key("Foo"));
        assert!(reloaded.quarantined_providers.contains_key("Baz"));
    }

    #[test]
    fn tolerant_load_replaces_a_skipped_default_provider() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            r#"
default_provider = "Broken"

[providers.Valid]
type = "openai"
model = "working-model"

[providers.Broken]
model = "missing-type"
"#,
        )
        .unwrap();

        let (config, warnings) = Config::load_with_diagnostics(&path).unwrap();
        assert_eq!(config.default_provider, "Valid");
        assert_eq!(config.providers.len(), 1);
        assert!(warnings.iter().any(
            |warning| warning == "default_provider \"Broken\" was unavailable; using \"Valid\""
        ));
    }

    #[test]
    fn seed_rejects_unresolvable_default_provider() {
        // Parses fine, but default_provider names no [providers.*] entry (IT typo).
        let dir = tempfile::tempdir().unwrap();
        let seed = dir.path().join("typo.toml");
        std::fs::write(
            &seed,
            "default_provider = \"glm-internel\"\n\
             [providers.glm-internal]\n\
             type = \"openai\"\n\
             model = \"glm-5.2\"\n",
        )
        .unwrap();
        let target = dir.path().join("config.toml");

        let outcome = Config::seed_user_config(&target, Some(&seed));
        assert!(
            matches!(outcome, SeedOutcome::Invalid(_)),
            "unresolvable default_provider must be rejected, got {outcome:?}"
        );
        assert!(!target.exists(), "a broken seed must not create a config");
    }

    #[test]
    fn seed_rejects_empty_default_provider() {
        let dir = tempfile::tempdir().unwrap();
        let seed = dir.path().join("noprov.toml");
        // Parses fine (explicit empty string), but names no provider → reject.
        std::fs::write(&seed, "default_provider = \"\"\n").unwrap();
        let target = dir.path().join("config.toml");

        let outcome = Config::seed_user_config(&target, Some(&seed));
        assert!(matches!(outcome, SeedOutcome::Invalid(_)));
        assert!(!target.exists());
    }

    #[test]
    fn seed_missing_source_file_is_invalid_not_panic() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("config.toml");
        let outcome = Config::seed_user_config(&target, Some(&dir.path().join("nope.toml")));
        assert!(matches!(outcome, SeedOutcome::Invalid(_)));
        assert!(!target.exists());
    }

    #[test]
    fn auto_copy_on_select_defaults_off() {
        let ui = UiConfig::default();
        assert!(!ui.auto_copy_on_select);
        let ui: UiConfig = toml::from_str("theme = \"dark\"").unwrap();
        assert!(!ui.auto_copy_on_select, "missing key → default off");
    }

    #[test]
    fn auto_copy_code_blocks_defaults_off() {
        // Opt-in only: the code-block auto-copy must not hijack the clipboard
        // unless the user explicitly turns it on (issue #699 feedback).
        assert!(!UiConfig::default().auto_copy_code_blocks);
        // A config that omits the key (older configs) also lands OFF.
        let ui: UiConfig = toml::from_str("theme = \"dark\"").unwrap();
        assert!(!ui.auto_copy_code_blocks, "missing key → default off");
    }

    #[test]
    fn terminal_status_glyph_defaults_on() {
        // Default-on: fresh config and a config missing the key both enable it.
        assert!(UiConfig::default().terminal_status_glyph);
        let ui: UiConfig = toml::from_str("").unwrap();
        assert!(ui.terminal_status_glyph, "missing key → default on");
    }

    #[test]
    fn history_replay_row_cap_is_optional_and_zero_is_preserved() {
        assert_eq!(UiConfig::default().history_replay_max_rows, None);
        assert!(UiConfig::default().truncate_resumed_history);
        let capped: UiConfig = toml::from_str("history_replay_max_rows = 1234").unwrap();
        assert_eq!(capped.history_replay_max_rows, Some(1234));
        assert!(capped.truncate_resumed_history);
        let unlimited: UiConfig = toml::from_str("history_replay_max_rows = 0").unwrap();
        assert_eq!(unlimited.history_replay_max_rows, Some(0));
        assert!(unlimited.truncate_resumed_history);
    }

    #[test]
    fn ai_session_naming_defaults_true() {
        let ui = UiConfig::default();
        assert!(ui.ai_session_naming);
    }

    #[test]
    fn ai_session_naming_enabled_respects_config() {
        let cfg = Config::default();
        assert!(ai_session_naming_enabled(&cfg));
    }

    #[test]
    fn ai_naming_env_disables_case_insensitively() {
        for v in ["0", "false", "off", "FALSE", "  Off  ", "OFF"] {
            assert!(
                !super::ai_session_naming_from_parts(Some(v), true),
                "{v} should disable"
            );
        }
    }

    #[test]
    fn ai_naming_env_enables_for_other_values() {
        for v in ["1", "true", "on", "yes", ""] {
            assert!(
                super::ai_session_naming_from_parts(Some(v), true),
                "{v} should enable"
            );
        }
        // empty string trims to empty, not a disable token → enable
    }

    #[test]
    fn ai_naming_falls_through_to_config_when_env_unset() {
        assert!(super::ai_session_naming_from_parts(None, true));
        assert!(!super::ai_session_naming_from_parts(None, false));
    }

    #[test]
    fn ui_todo_env_off_overrides() {
        assert!(!super::todo_enabled_from_env(Some("0"), true));
        assert!(super::todo_enabled_from_env(Some("1"), false));
        assert!(super::todo_enabled_from_env(None, true)); // 无 env → 用 config 值
    }

    #[test]
    fn request_user_input_enabled_default_on() {
        // None (unset) → true (default-ON)
        assert!(super::request_user_input_enabled_from_env(None));
        // Explicit opt-out values → false
        assert!(!super::request_user_input_enabled_from_env(Some("")));
        assert!(!super::request_user_input_enabled_from_env(Some("0")));
        assert!(!super::request_user_input_enabled_from_env(Some("false")));
        assert!(!super::request_user_input_enabled_from_env(Some("FALSE")));
        assert!(!super::request_user_input_enabled_from_env(Some("off")));
        assert!(!super::request_user_input_enabled_from_env(Some("OFF")));
        assert!(!super::request_user_input_enabled_from_env(Some("  off  ")));
        // Any other value (truthy) → true
        assert!(super::request_user_input_enabled_from_env(Some("1")));
        assert!(super::request_user_input_enabled_from_env(Some("true")));
        assert!(super::request_user_input_enabled_from_env(Some("yes")));
        assert!(super::request_user_input_enabled_from_env(Some("on")));
    }

    #[test]
    fn test_resolve_config_dir_uses_env_when_set() {
        let result = Config::resolve_config_dir(
            Some("/tmp/custom-jeikcode-home".to_string()),
            Some(PathBuf::from("/Users/foo")),
        );
        assert_eq!(result, PathBuf::from("/tmp/custom-jeikcode-home"));
    }

    #[test]
    fn test_resolve_config_dir_falls_back_to_home() {
        let result = Config::resolve_config_dir(None, Some(PathBuf::from("/Users/foo")));
        assert_eq!(result, PathBuf::from("/Users/foo/.jeikcode"));
    }

    #[test]
    fn test_resolve_config_dir_falls_back_to_dot_when_no_home() {
        let result = Config::resolve_config_dir(None, None);
        assert_eq!(result, PathBuf::from("./.jeikcode"));
    }

    #[test]
    fn test_parse_minimal_config() {
        let toml_str = r#"
            default_provider = "claude"

            [providers.claude]
            type = "claude"
            api_key = "sk-ant-test"
            model = "claude-opus-4-6"
        "#;
        let config: Config = toml::from_str(toml_str).unwrap();
        assert_eq!(config.default_provider, "claude");
        assert_eq!(config.providers.len(), 1);
        let p = &config.providers["claude"];
        assert_eq!(p.provider_type, "claude");
        assert_eq!(p.api_key.as_deref(), Some("sk-ant-test"));
        assert_eq!(p.model, "claude-opus-4-6");
    }

    #[test]
    fn test_parse_multi_provider_config() {
        let toml_str = r#"
            default_provider = "openai"

            [providers.claude]
            type = "claude"
            api_key = "sk-ant-test"
            model = "claude-opus-4-6"

            [providers.openai]
            type = "openai"
            api_key = "sk-test"
            model = "gpt-4o"
            base_url = "https://api.openai.com/v1"

            [providers.local]
            type = "chat-completions"
            model = "llama3"
            base_url = "http://localhost:8000/v1"
        "#;
        let config: Config = toml::from_str(toml_str).unwrap();
        assert_eq!(config.default_provider, "openai");
        assert_eq!(config.providers.len(), 3);
        assert_eq!(
            config.providers["local"].base_url.as_deref(),
            Some("http://localhost:8000/v1")
        );
        assert!(config.providers["local"].api_key.is_none());
    }

    #[test]
    fn test_get_active_provider_config() {
        let toml_str = r#"
            default_provider = "claude"

            [providers.claude]
            type = "claude"
            api_key = "sk-ant-test"
            model = "claude-opus-4-6"
        "#;
        let config: Config = toml::from_str(toml_str).unwrap();
        let provider = config.active_provider(None).unwrap();
        assert_eq!(provider.model, "claude-opus-4-6");
    }

    #[test]
    fn render_datalog_section_default_emits_active_dir() {
        let rendered = render_datalog_section(&DatalogConfig::default());
        assert!(rendered.contains("[datalog]"));
        assert!(rendered.contains("enabled = false"));
        assert!(
            rendered.contains("\ndir = \"~/.jeikcode/datalog\"\n"),
            "default must emit the resolved dir as a real, uncommented value: {}",
            rendered
        );
        assert!(rendered.contains("max_total_mb = 512"));
        assert!(rendered.contains("max_days = 7"));
    }

    #[test]
    fn omitted_datalog_config_defaults_to_disabled() {
        let config: Config = toml::from_str("").unwrap();
        assert!(!config.datalog.enabled);
        assert_eq!(config.datalog.max_total_mb, 512);
        assert_eq!(config.datalog.max_days, 7);
    }

    #[test]
    fn render_datalog_section_unset_dir_still_shows_default() {
        // Belt-and-suspenders: even if some caller hands us a Config where
        // `dir` somehow ended up None (older config file, manual deserialize),
        // render still emits the default value rather than omitting the line.
        let cfg = DatalogConfig {
            enabled: true,
            dir: None,
            max_total_mb: 512,
            max_days: 7,
        };
        let rendered = render_datalog_section(&cfg);
        assert!(rendered.contains("\ndir = \"~/.jeikcode/datalog\"\n"));
    }

    #[test]
    fn render_datalog_section_with_dir_emits_real_value() {
        let cfg = DatalogConfig {
            enabled: false,
            dir: Some("~/.jeikcode/logs".to_string()),
            max_total_mb: 512,
            max_days: 7,
        };
        let rendered = render_datalog_section(&cfg);
        assert!(rendered.contains("enabled = false"));
        assert!(rendered.contains("dir = \"~/.jeikcode/logs\""));
    }

    #[test]
    fn saved_config_roundtrips_datalog() {
        let tmp = std::env::temp_dir().join(format!("jeikcode_cfg_rt_{}.toml", std::process::id()));
        let mut cfg = Config {
            default_provider: "p".to_string(),
            evaluator_provider: None,
            default_workdir: None,
            providers: HashMap::new(),
            provider_accounts: HashMap::new(),
            models: HashMap::new(),
            default_model: None,
            datalog: DatalogConfig {
                enabled: false,
                dir: Some("/var/log/ac".to_string()),
                max_total_mb: 512,
                max_days: 7,
            },
            notifications: NotificationConfig::default(),
            network: NetworkConfig::default(),
            security: SecurityConfig::default(),
            auto_update: true,
            auto_update_interval_mins: 30,
            update_manifest_url: None,
            update_download_base: None,
            update_region: None,
            update_mirror: None,
            update_custom_mirrors: Vec::new(),
            telemetry: Default::default(),
            auto_commit: false,
            subagent: Default::default(),
            loop_config: Default::default(),
            coding: CodingConfig::default(),
            tools: ToolsConfig {
                todo: TodoToolConfig {
                    enabled: false,
                    eager: TodoEagerness::Always,
                },
                tool_output: ToolOutputConfig::default(),
                bash: BashToolConfig::default(),
                timeouts: ToolTimeoutsConfig::default(),
            },
            mcp: McpClientConfig::default(),
            vision_preprocessor_provider: None,
            language: None,
            ui: Default::default(),
            plugin: Default::default(),
            web_search: Default::default(),
            keep_interrupted_context: false,
            github_logo: true,
            auto_git_sync: true,
            offline_mode: Default::default(),
            offline_note: None,
            quarantined_providers: std::collections::BTreeMap::new(),
        };
        cfg.providers.insert(
            "p".to_string(),
            ProviderConfig {
                provider_type: "openai".to_string(),
                api_key: Some("k".to_string()),
                model: "m".to_string(),
                base_url: None,
                system_prompt: None,
                user_agent: None,
                context_window: 16000,
                max_tokens: None,
                thinking_type: None,
                thinking_keep: None,
                reasoning_history: None,
                reasoning_effort: None,
                reasoning_levels: None,
                thinking_enabled: None,
                thinking_budget: None,
                skip_tls_verify: false,
                ephemeral: false,
                capable_model: None,
                pricing: None,
                supports_vision: None,
                reasoning_model: None,
                compat: Default::default(),
            },
        );
        cfg.save(&tmp).unwrap();
        let text = std::fs::read_to_string(&tmp).unwrap();
        assert!(text.contains("[datalog]"));
        assert!(text.contains("enabled = false"));
        assert!(text.contains("dir = \"/var/log/ac\""));
        let reloaded = Config::load(&tmp).unwrap();
        assert!(!reloaded.datalog.enabled);
        assert_eq!(reloaded.datalog.dir.as_deref(), Some("/var/log/ac"));
        assert!(!reloaded.tools.todo.enabled);
        assert_eq!(reloaded.tools.todo.eager, TodoEagerness::Always);
        assert!(reloaded.notifications.enabled);
        assert_eq!(
            reloaded.network.proxy.mode,
            crate::proxy::ProxyMode::FollowSystem
        );
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn render_notifications_section_emits_defaults() {
        let rendered = render_notifications_section(&NotificationConfig::default());
        assert!(rendered.contains("[notifications]"));
        assert!(rendered.contains("enabled = true"));
        assert!(rendered.contains("min_duration_secs = 8"));
        assert!(rendered.contains("background_only = true"));
    }

    #[test]
    fn render_network_section_emits_proxy_mode() {
        let rendered = render_network_section(&NetworkConfig::default());
        assert!(rendered.contains("[network.proxy]"));
        assert!(rendered.contains("mode = \"follow_system\""));
    }

    #[test]
    fn render_security_section_emits_and_round_trips_defaults() {
        let rendered = render_security_section(&SecurityConfig::default());
        assert!(rendered.contains("[security.network.web_fetch]"));
        assert!(rendered.contains("mode = \"strict\""));
        assert!(rendered.contains("[security.network.upstream_models]"));
        assert!(rendered.contains("mode = \"local\""));

        let mut cfg = Config::default();
        cfg.security.network.web_fetch = crate::security::NetworkPolicyConfig {
            mode: crate::security::NetworkSecurityMode::Custom,
            allow_loopback: true,
            allow_private: false,
            allow_link_local: false,
            allow_cgnat: true,
        };
        let tmp = std::env::temp_dir().join(format!(
            "jeikcode_security_roundtrip_{}.toml",
            std::process::id()
        ));
        cfg.save(&tmp).unwrap();
        let reloaded = Config::load(&tmp).unwrap();
        assert_eq!(reloaded.security, cfg.security);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn test_override_provider() {
        let toml_str = r#"
            default_provider = "claude"

            [providers.claude]
            type = "claude"
            api_key = "sk-ant-test"
            model = "claude-opus-4-6"

            [providers.openai]
            type = "openai"
            api_key = "sk-test"
            model = "gpt-4o"
        "#;
        let config: Config = toml::from_str(toml_str).unwrap();
        let provider = config.active_provider(Some("openai")).unwrap();
        assert_eq!(provider.model, "gpt-4o");
    }

    #[test]
    fn active_provider_falls_back_when_default_is_empty() {
        // Guards against the /logout bug where default_provider got
        // written back as "" — startup must still succeed by falling
        // back to a lexicographically-first provider instead of
        // failing with "Provider '' not found".
        let toml_str = r#"
            default_provider = ""

            [providers.zeta]
            type = "openai"
            api_key = "sk-z"
            model = "gpt-4o"

            [providers.alpha]
            type = "claude"
            api_key = "sk-a"
            model = "claude-opus-4-6"
        "#;
        let config: Config = toml::from_str(toml_str).unwrap();
        let provider = config.active_provider(None).unwrap();
        assert_eq!(provider.model, "claude-opus-4-6");
    }

    #[test]
    fn active_provider_ignores_empty_override() {
        let toml_str = r#"
            default_provider = "claude"

            [providers.claude]
            type = "claude"
            api_key = "sk-ant-test"
            model = "claude-opus-4-6"
        "#;
        let config: Config = toml::from_str(toml_str).unwrap();
        let provider = config.active_provider(Some("")).unwrap();
        assert_eq!(provider.model, "claude-opus-4-6");
    }

    #[test]
    fn active_provider_errors_with_no_providers_and_empty_default() {
        let toml_str = r#"
            default_provider = ""
            [providers]
        "#;
        let config: Config = toml::from_str(toml_str).unwrap();
        let err = config.active_provider(None).unwrap_err();
        assert!(
            err.to_string().contains("No providers configured"),
            "unexpected error: {err}"
        );
    }
    #[test]
    fn active_provider_falls_back_when_default_points_to_deleted_provider() {
        // Regression test for https://github.com/JeikCode/JeikCode/jeikcode_jeikcode/jeikcode/issues/353
        // User deletes a provider section from config.toml but leaves
        // default_provider pointing at it — startup must still succeed by
        // falling back to a lexicographically-first provider instead of
        // failing with "Provider 'xxx' not found".
        let toml_str = r#"
            default_provider = "JeikCode-Qwen"

            [providers.openai]
            type = "openai"
            api_key = "sk-test"
            model = "gpt-4o"

            [providers.claude]
            type = "claude"
            api_key = "sk-a"
            model = "claude-opus-4-6"
        "#;
        let config: Config = toml::from_str(toml_str).unwrap();
        let provider = config.active_provider(None).unwrap();
        // Should fall back to "claude" (lexicographically first)
        assert_eq!(provider.model, "claude-opus-4-6");
    }

    #[test]
    fn active_provider_falls_back_when_override_points_to_deleted_provider() {
        // Same as above but via the --provider CLI override.
        let toml_str = r#"
            default_provider = "openai"

            [providers.openai]
            type = "openai"
            api_key = "sk-test"
            model = "gpt-4o"

            [providers.claude]
            type = "claude"
            api_key = "sk-a"
            model = "claude-opus-4-6"
        "#;
        let config: Config = toml::from_str(toml_str).unwrap();
        let provider = config.active_provider(Some("nonexistent")).unwrap();
        // Should fall back to "claude" (lexicographically first)
        assert_eq!(provider.model, "claude-opus-4-6");
    }

    #[test]
    fn active_provider_errors_when_default_deleted_and_no_other_providers() {
        // default_provider points to a deleted section AND there are no
        // other providers — must error (nothing to fall back to).
        let toml_str = r#"
            default_provider = "deleted"
            [providers]
        "#;
        let config: Config = toml::from_str(toml_str).unwrap();
        let err = config.active_provider(None).unwrap_err();
        assert!(
            err.to_string().contains("No providers configured"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn vision_preprocessor_provider_defaults_to_none() {
        // Existing config.toml files (pre-feature) must parse cleanly with
        // `vision_preprocessor_provider` defaulting to None — feature is opt-in
        // and absence must not break load.
        let toml_str = r#"
            default_provider = "claude"
            [providers.claude]
            type = "claude"
            model = "claude-sonnet-4-5"
            api_key = "sk-test"
        "#;
        let cfg: Config = toml::from_str(toml_str).expect("parse minimal config");
        assert_eq!(cfg.vision_preprocessor_provider, None);
    }

    #[test]
    fn saved_config_roundtrips_language() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        let mut cfg = Config {
            language: Some(crate::locale::Locale::ZhCn),
            ..Config::with_default_provider("p")
        };
        cfg.providers.insert(
            "p".to_string(),
            ProviderConfig {
                provider_type: "openai".to_string(),
                api_key: Some("k".to_string()),
                model: "m".to_string(),
                base_url: None,
                system_prompt: None,
                user_agent: None,
                context_window: 16000,
                max_tokens: None,
                thinking_type: None,
                thinking_keep: None,
                reasoning_history: None,
                reasoning_effort: None,
                reasoning_levels: None,
                thinking_enabled: None,
                thinking_budget: None,
                skip_tls_verify: false,
                ephemeral: false,
                capable_model: None,
                pricing: None,
                supports_vision: None,
                reasoning_model: None,
                compat: Default::default(),
            },
        );
        cfg.save(&cfg_path).unwrap();

        let loaded = Config::load(&cfg_path).unwrap();
        assert_eq!(loaded.language, Some(crate::locale::Locale::ZhCn));
    }

    #[test]
    fn config_default_has_no_language() {
        let toml_str = r#"
            default_provider = "test"
            [providers]
        "#;
        let cfg: Config = toml::from_str(toml_str).unwrap();
        assert_eq!(cfg.language, None);
    }

    #[test]
    fn coding_timeouts_accept_legacy_first_token_alias() {
        let cfg: Config = toml::from_str(
            r#"
            [coding]
            first_token_timeout_secs = 60
            "#,
        )
        .unwrap();
        assert_eq!(cfg.coding.ttft_secs, 60);
        assert_eq!(cfg.coding.streaming_sliding_secs, 360);
        assert_eq!(cfg.coding.connect_timeout_secs, 10);
        assert_eq!(cfg.coding.compact_threshold, DEFAULT_COMPACT_THRESHOLD);
        assert_eq!(cfg.coding.compact_max_tokens, None);
    }

    #[test]
    fn coding_config_compact_threshold_round_trips_cleanly_in_toml() {
        let mut cfg = Config::default();
        cfg.coding.compact_threshold = sanitize_compact_threshold(0.35).unwrap();
        cfg.coding.compact_max_tokens = sanitize_compact_max_tokens(350_000);

        let serialized = toml::to_string_pretty(&cfg).unwrap();
        assert!(
            serialized.contains("compact_threshold = 0.35"),
            "expected clean 0.35 decimal in TOML:\n{serialized}"
        );
        assert!(
            serialized.contains("compact_max_tokens = 350000"),
            "expected compact_max_tokens = 350000 in TOML:\n{serialized}"
        );

        let parsed: Config = toml::from_str(&serialized).unwrap();
        assert!((parsed.coding.compact_threshold - 0.35).abs() < 1e-9);
        assert_eq!(parsed.coding.compact_max_tokens, Some(350_000));
        assert_eq!(sanitize_compact_threshold(0.05), None);
        assert_eq!(sanitize_compact_max_tokens(4_000), None);
    }

    #[test]
    fn parses_default_config_asset_with_hyphen_language() {
        let content = include_str!("../../../jeikcode-cli/assets/default-config.toml");
        let path = std::path::Path::new("/root/.jeikcode/config.toml");
        let (cfg, warnings) = Config::parse_disk_content_tolerant(content, path).unwrap();
        assert_eq!(cfg.language, Some(crate::locale::Locale::En));
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    }

    #[test]
    fn with_default_provider_only_sets_provider_name() {
        let mut cfg = Config::with_default_provider("mock");
        assert_eq!(cfg.default_provider, "mock");

        cfg.default_provider.clear();
        assert_eq!(
            toml::to_string(&cfg).unwrap(),
            toml::to_string(&Config::default()).unwrap()
        );
    }

    #[test]
    fn config_missing_language_field_loads_as_none() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        std::fs::write(&cfg_path, "default_provider = \"foo\"\n[providers]\n").unwrap();
        let loaded = Config::load(&cfg_path).unwrap();
        assert_eq!(loaded.language, None);
    }

    #[test]
    fn vision_preprocessor_provider_round_trips_through_toml() {
        let toml_str = r#"
            default_provider = "claude"
            vision_preprocessor_provider = "JeikCode-Qwen-Qwen3-VL-32B-Instruct"
            [providers.claude]
            type = "claude"
            model = "claude-sonnet-4-5"
            api_key = "sk-test"
        "#;
        let cfg: Config = toml::from_str(toml_str).expect("parse");
        assert_eq!(
            cfg.vision_preprocessor_provider.as_deref(),
            Some("JeikCode-Qwen-Qwen3-VL-32B-Instruct"),
        );
    }

    /// Helper: minimal Config with one provider. `supports_vision` is the
    /// explicit config flag (`None` = protocol default for openai/claude).
    fn cfg_with(
        active_model: &str,
        supports_vision: Option<bool>,
        preprocessor_key: Option<&str>,
    ) -> Config {
        let mut providers = std::collections::HashMap::new();
        providers.insert(
            "active".to_string(),
            crate::config::provider::ProviderConfig {
                provider_type: "openai".into(),
                api_key: Some("sk-test".into()),
                model: active_model.into(),
                base_url: Some("http://127.0.0.1/".into()),
                system_prompt: None,
                user_agent: None,
                context_window: 8000,
                max_tokens: None,
                thinking_type: None,
                thinking_keep: None,
                reasoning_history: None,
                reasoning_effort: None,
                reasoning_levels: None,
                thinking_enabled: None,
                thinking_budget: None,
                skip_tls_verify: false,
                ephemeral: false,
                capable_model: None,
                pricing: None,
                supports_vision,
                reasoning_model: None,
                compat: Default::default(),
            },
        );
        Config {
            providers,
            vision_preprocessor_provider: preprocessor_key.map(|s| s.to_string()),
            ..Config::with_default_provider("active")
        }
    }

    #[test]
    fn can_handle_attached_images_true_when_active_provider_accepts_images() {
        // Explicit vision flag required for openai-compatible (protocol default off).
        let cfg = cfg_with("any-custom-model", Some(true), None);
        assert!(cfg.can_handle_attached_images());
        // Unset + openai protocol → false (opt-in).
        assert!(!cfg_with("deepseek-v4-flash", None, None).can_handle_attached_images());
    }

    #[test]
    fn can_handle_attached_images_false_for_explicit_text_only_and_no_preprocessor() {
        // User (or CodingPlan) set supports_vision = false → refuse paste
        // unless a VL preprocessor is configured.
        let cfg = cfg_with("deepseek-v4-flash", Some(false), None);
        assert!(!cfg.can_handle_attached_images());
    }

    #[test]
    fn can_handle_attached_images_false_when_preprocessor_key_does_not_resolve() {
        // Configured but the key is missing from `providers`. Must NOT
        // accept the paste — the user would just hit `[图片识别失败]` on
        // every send. Better to surface the error at paste time.
        let cfg = cfg_with("deepseek-v4-flash", Some(false), Some("NoSuchProvider"));
        assert!(!cfg.can_handle_attached_images());
    }

    #[test]
    fn can_handle_attached_images_false_when_preprocessor_key_is_empty_string() {
        let cfg = cfg_with("deepseek-v4-flash", Some(false), Some(""));
        assert!(!cfg.can_handle_attached_images());
    }

    #[test]
    fn image_attach_support_distinguishes_unconfigured_from_misconfigured() {
        use super::ImageAttachSupport as S;
        // Explicit text-only main, nothing set → Unconfigured.
        assert_eq!(
            cfg_with("deepseek-v4-flash", Some(false), None).image_attach_support(),
            S::Unconfigured
        );
        // Empty string is treated as unset, not a misconfigured name.
        assert_eq!(
            cfg_with("deepseek-v4-flash", Some(false), Some("")).image_attach_support(),
            S::Unconfigured
        );
        // Configured but the name doesn't resolve → names the offending value
        // so the gate can say "typo" instead of the misleading "未配置".
        assert_eq!(
            cfg_with("deepseek-v4-flash", Some(false), Some("NoSuchProvider"))
                .image_attach_support(),
            S::PreprocessorUnresolvable("NoSuchProvider".to_string())
        );
        // Explicit vision → Supported regardless of preprocessor.
        assert_eq!(
            cfg_with("any-custom", Some(true), None).image_attach_support(),
            S::Supported
        );
        // Unset openai → Unconfigured (protocol default is opt-in false).
        assert_eq!(
            cfg_with("any-custom", None, None).image_attach_support(),
            S::Unconfigured
        );
    }

    #[test]
    fn can_handle_attached_images_true_when_preprocessor_resolves() {
        // Main is text-only but a preprocessor is configured + present.
        let mut cfg = cfg_with("deepseek-v4-flash", Some(false), Some("vl-helper"));
        cfg.providers.insert(
            "vl-helper".into(),
            crate::config::provider::ProviderConfig {
                provider_type: "openai".into(),
                api_key: Some("sk-vl".into()),
                model: "Qwen/Qwen3-VL-32B-Instruct".into(),
                base_url: Some("http://127.0.0.1/".into()),
                system_prompt: None,
                user_agent: None,
                context_window: 8000,
                max_tokens: None,
                thinking_type: None,
                thinking_keep: None,
                reasoning_history: None,
                reasoning_effort: None,
                reasoning_levels: None,
                thinking_enabled: None,
                thinking_budget: None,
                skip_tls_verify: false,
                ephemeral: false,
                capable_model: None,
                pricing: None,
                supports_vision: Some(true),
                reasoning_model: None,
                compat: Default::default(),
            },
        );
        assert!(cfg.can_handle_attached_images());
    }

    #[test]
    fn explicit_runtime_model_overrides_persisted_default_for_image_support() {
        use super::ImageAttachSupport as S;

        let vision_default = cfg_with("claude-sonnet-4-5", None, None);
        assert_eq!(
            vision_default.image_attach_support_for_model("deepseek-v4-flash"),
            S::Unconfigured,
            "a text-only runtime must not inherit vision support from the default"
        );

        let text_default = cfg_with("deepseek-v4-flash", None, None);
        assert_eq!(
            text_default.image_attach_support_for_model("qwen3-vl-plus"),
            S::Supported,
            "a vision runtime must not be rejected because the default is text-only"
        );
    }
}

#[cfg(test)]
mod reflection_config_tests {
    use super::*;

    #[test]
    fn legacy_reflection_cadence_field_is_silently_ignored() {
        // Older configs in the wild still carry `reflection_cadence = 7`
        // (the field's value at the time the mechanism was removed).
        // toml + serde's default permissiveness means the unknown field
        // is dropped without erroring; this test pins that behaviour so
        // an accidental `#[serde(deny_unknown_fields)]` later doesn't
        // start rejecting users' on-disk configs.
        let toml_text = r#"
default_provider = "claude"
reflection_cadence = 7
[providers]
"#;
        let _cfg: Config = toml::from_str(toml_text).expect("legacy field ignored");
    }

    #[test]
    fn notifications_default_when_missing_from_toml() {
        let toml_text = r#"
default_provider = "claude"
[providers]
"#;
        let cfg: Config = toml::from_str(toml_text).expect("parses config");
        assert!(cfg.notifications.enabled);
        assert_eq!(cfg.notifications.min_duration_secs, 8);
        assert!(cfg.notifications.terminal);
        assert!(cfg.notifications.system);
        assert!(cfg.notifications.bell);
        assert!(cfg.notifications.background_only);
    }
}

#[cfg(test)]
mod telemetry_section_tests {
    use super::*;

    #[test]
    fn missing_telemetry_section_uses_defaults() {
        let s = r#"
default_provider = "claude"
[providers]
"#;
        let c: Config = toml::from_str(s).unwrap();
        assert!(c.telemetry.enabled.is_none());
    }

    #[test]
    fn telemetry_section_roundtrip() {
        let s = r#"
default_provider = "claude"
[providers]
[telemetry]
enabled = false
endpoint = "https://test.example/v1"
"#;
        let c: Config = toml::from_str(s).unwrap();
        assert_eq!(c.telemetry.enabled, Some(false));
        assert_eq!(
            c.telemetry.endpoint.as_deref(),
            Some("https://test.example/v1")
        );
    }

    #[test]
    fn saved_config_preserves_explicit_telemetry_section() {
        let tmp = std::env::temp_dir().join(format!(
            "jeikcode_cfg_telemetry_rt_{}.toml",
            std::process::id()
        ));
        let cfg = Config {
            default_provider: "p".to_string(),
            telemetry: TelemetryConfig {
                enabled: Some(false),
                endpoint: Some("https://telemetry.example/v1".to_string()),
            },
            ..Config::default()
        };

        cfg.save(&tmp).unwrap();
        let text = std::fs::read_to_string(&tmp).unwrap();
        assert!(text.contains("[telemetry]"));
        assert!(text.contains("enabled = false"));
        assert!(text.contains("endpoint = \"https://telemetry.example/v1\""));

        let reloaded = Config::load(&tmp).unwrap();
        assert_eq!(reloaded.telemetry.enabled, Some(false));
        assert_eq!(
            reloaded.telemetry.endpoint.as_deref(),
            Some("https://telemetry.example/v1")
        );
        let _ = std::fs::remove_file(&tmp);
    }
}

#[cfg(test)]
mod provider_accounts_model_profiles_tests {
    use super::*;

    const NEW_SCHEMA: &str = r#"
default_provider = ""
default_model = "aliyun-default/qwen3-coder-plus"

[provider_accounts.aliyun-default]
provider = "aliyun"
api_key = "sk-secret"

[models."aliyun-default/qwen3-coder-plus"]
account = "aliyun-default"
model = "qwen3-coder-plus"
context_window = 131072

[models."aliyun-default/qwen3-max"]
account = "aliyun-default"
model = "qwen3-max"
context_window = 131072
capable_model = 5
"#;

    #[test]
    fn new_schema_parses_accounts_models_and_default_model() {
        let cfg: Config = toml::from_str(NEW_SCHEMA).unwrap();
        assert_eq!(cfg.provider_accounts.len(), 1);
        assert_eq!(cfg.provider_accounts["aliyun-default"].provider, "aliyun");
        assert_eq!(cfg.models.len(), 2);
        assert_eq!(
            cfg.models["aliyun-default/qwen3-coder-plus"].model,
            "qwen3-coder-plus"
        );
        assert_eq!(
            cfg.models["aliyun-default/qwen3-max"].capable_model,
            Some(5)
        );
        assert_eq!(
            cfg.default_model.as_deref(),
            Some("aliyun-default/qwen3-coder-plus")
        );
    }

    #[test]
    fn new_schema_round_trips_through_serialize() {
        let cfg: Config = toml::from_str(NEW_SCHEMA).unwrap();
        let rendered = cfg.serialize_for_disk(None).unwrap();
        let reparsed: Config = toml::from_str(&rendered).unwrap();
        assert_eq!(reparsed.default_model, cfg.default_model);
        assert_eq!(reparsed.provider_accounts.len(), 1);
        assert_eq!(reparsed.models.len(), 2);
        assert_eq!(
            reparsed.models["aliyun-default/qwen3-max"].context_window,
            131072
        );
    }

    #[test]
    fn ephemeral_account_and_its_models_are_not_serialized() {
        let mut cfg: Config = toml::from_str(NEW_SCHEMA).unwrap();
        cfg.provider_accounts.insert(
            "oauth-live".into(),
            provider::ProviderAccountConfig {
                provider: "openai".into(),
                display_name: None,
                api_key: Some("sk-runtime-only".into()),
                base_url: None,
                user_agent: None,
                skip_tls_verify: false,
                enterprise_url: None,
                compat: Default::default(),
                ephemeral: true,
            },
        );
        cfg.models.insert(
            "oauth-live/gpt".into(),
            provider::ModelProfileConfig {
                account: "oauth-live".into(),
                model: "gpt-x".into(),
                display_name: None,
                system_prompt: None,
                context_window: 128_000,
                max_tokens: None,
                capable_model: None,
                thinking_type: None,
                thinking_keep: None,
                reasoning_history: None,
                reasoning_effort: None,
                reasoning_levels: None,
                thinking_enabled: None,
                thinking_budget: None,
                pricing: None,
                supports_vision: None,
                reasoning_model: None,
                compat: Default::default(),
            },
        );
        let rendered = cfg.serialize_for_disk(None).unwrap();
        assert!(
            !rendered.contains("sk-runtime-only"),
            "ephemeral account credential leaked into saved config"
        );
        assert!(
            !rendered.contains("oauth-live"),
            "ephemeral account persisted"
        );
        // The persistent account + models survive.
        assert!(rendered.contains("aliyun-default"));
    }

    #[test]
    fn validation_catches_bad_references_and_limits() {
        let mut cfg = Config::default();
        cfg.provider_accounts.insert(
            "corp".into(),
            provider::ProviderAccountConfig {
                provider: "openai-compatible".into(), // no default endpoint…
                display_name: None,
                api_key: None,
                base_url: None, // …and none supplied → error
                user_agent: None,
                skip_tls_verify: false,
                enterprise_url: None,
                compat: Default::default(),
                ephemeral: false,
            },
        );
        cfg.models.insert(
            "corp/bad".into(),
            provider::ModelProfileConfig {
                account: "does-not-exist".into(), // dangling reference → error
                model: "".into(),                 // empty model → error
                display_name: None,
                system_prompt: None,
                context_window: 0, // zero window → error
                max_tokens: None,
                capable_model: None,
                thinking_type: None,
                thinking_keep: None,
                reasoning_history: None,
                reasoning_effort: None,
                reasoning_levels: None,
                thinking_enabled: None,
                thinking_budget: None,
                pricing: None,
                supports_vision: None,
                reasoning_model: None,
                compat: Default::default(),
            },
        );
        cfg.default_model = Some("nope".into()); // unresolvable default → error

        let diags = cfg.validate_provider_accounts_and_models();
        assert!(
            diags.iter().any(|d| d.contains("no default endpoint")),
            "{diags:?}"
        );
        assert!(
            diags.iter().any(|d| d.contains("unknown account")),
            "{diags:?}"
        );
        assert!(
            diags.iter().any(|d| d.contains("missing `model`")),
            "{diags:?}"
        );
        assert!(
            diags.iter().any(|d| d.contains("context_window = 0")),
            "{diags:?}"
        );
        assert!(
            diags.iter().any(|d| d.contains("default_model")),
            "{diags:?}"
        );
    }

    #[test]
    fn valid_new_schema_passes_validation() {
        let cfg: Config = toml::from_str(NEW_SCHEMA).unwrap();
        assert!(
            cfg.validate_provider_accounts_and_models().is_empty(),
            "{:?}",
            cfg.validate_provider_accounts_and_models()
        );
    }
}

#[cfg(test)]
mod legacy_projection_tests {
    use super::*;

    const LEGACY: &str = r#"
default_provider = "MyDeepSeek"

[providers.MyDeepSeek]
type = "openai"
base_url = "https://api.deepseek.com/v1"
api_key = "sk-legacy"
model = "deepseek-chat"
context_window = 128000
capable_model = 3
"#;

    #[test]
    fn legacy_provider_projects_to_synthetic_account_and_model() {
        let cfg: Config = toml::from_str(LEGACY).unwrap();
        let accounts = cfg.logical_accounts();
        let a = accounts.get("MyDeepSeek").expect("synthetic account");
        assert_eq!(a.provider, "openai");
        assert_eq!(a.base_url.as_deref(), Some("https://api.deepseek.com/v1"));
        assert_eq!(a.api_key.as_deref(), Some("sk-legacy"));

        let models = cfg.logical_models();
        let m = models.get("MyDeepSeek").expect("synthetic model");
        assert_eq!(m.account, "MyDeepSeek");
        assert_eq!(m.model, "deepseek-chat");
        assert_eq!(m.context_window, 128000);
        assert_eq!(m.capable_model, Some(3));

        assert_eq!(
            cfg.effective_model_selection().as_deref(),
            Some("MyDeepSeek")
        );
    }

    #[test]
    fn mixed_schema_catalog_includes_legacy_and_new() {
        let toml = format!(
            "{LEGACY}\n[provider_accounts.corp]\nprovider = \"openai-compatible\"\nbase_url = \"https://llm.corp/v1\"\n\n[models.\"corp/code\"]\naccount = \"corp\"\nmodel = \"corp-code\"\ncontext_window = 200000\n"
        );
        let cfg: Config = toml::from_str(&toml).unwrap();
        let accounts = cfg.logical_accounts();
        assert!(accounts.contains_key("MyDeepSeek"), "legacy projected");
        assert!(accounts.contains_key("corp"), "new-schema account");
        let models = cfg.logical_models();
        assert!(models.contains_key("MyDeepSeek"));
        assert!(models.contains_key("corp/code"));
        assert!(cfg.validate_provider_accounts_and_models().is_empty());
    }

    #[test]
    fn new_schema_wins_on_id_collision_with_diagnostic() {
        let toml = r#"
default_provider = "dup"

[providers.dup]
type = "openai"
base_url = "https://legacy/v1"
model = "legacy-model"
context_window = 64000

[provider_accounts.dup]
provider = "deepseek"

[models.dup]
account = "dup"
model = "new-model"
context_window = 131072
"#;
        let cfg: Config = toml::from_str(toml).unwrap();
        // New-schema entries win.
        assert_eq!(cfg.logical_accounts()["dup"].provider, "deepseek");
        assert_eq!(cfg.logical_models()["dup"].model, "new-model");
        // …and the collision is reported, not silent.
        let diags = cfg.model_catalog_collisions();
        assert_eq!(diags.len(), 2, "{diags:?}");
        assert!(diags.iter().all(|d| d.contains("dup")));
    }

    #[test]
    fn effective_selection_prefers_default_model_over_default_provider() {
        let toml = "default_provider = \"X\"\ndefault_model = \"acc/y\"\n\n[provider_accounts.acc]\nprovider = \"openai\"\n\n[models.\"acc/y\"]\naccount = \"acc\"\nmodel = \"y\"\ncontext_window = 8000\n";
        let cfg: Config = toml::from_str(toml).unwrap();
        assert_eq!(cfg.effective_model_selection().as_deref(), Some("acc/y"));
    }

    #[test]
    fn upgrade_legacy_provider_moves_entry_and_repoints_default() {
        let mut cfg: Config = toml::from_str(LEGACY).unwrap();
        cfg.upgrade_legacy_provider("MyDeepSeek").unwrap();
        assert!(!cfg.providers.contains_key("MyDeepSeek"), "legacy removed");
        assert!(cfg.provider_accounts.contains_key("MyDeepSeek"));
        assert!(cfg.models.contains_key("MyDeepSeek"));
        assert_eq!(cfg.default_model.as_deref(), Some("MyDeepSeek"));
        // Unknown / colliding upgrades error rather than corrupt.
        assert!(cfg.upgrade_legacy_provider("nope").is_err());
        let mut legacy2: Config = toml::from_str(LEGACY).unwrap();
        legacy2.provider_accounts.insert(
            "MyDeepSeek".into(),
            provider::ProviderAccountConfig {
                provider: "deepseek".into(),
                display_name: None,
                api_key: None,
                base_url: None,
                user_agent: None,
                skip_tls_verify: false,
                enterprise_url: None,
                compat: Default::default(),
                ephemeral: false,
            },
        );
        assert!(legacy2.upgrade_legacy_provider("MyDeepSeek").is_err());
    }

    #[test]
    fn model_referencing_a_legacy_provider_account_validates_and_resolves() {
        // A new-schema model may point its `account` at a legacy provider name
        // (which projects to a synthetic account). Validation must accept it and
        // resolution must succeed.
        let toml = "default_model = \"leg/extra\"\n\n[providers.leg]\ntype = \"openai\"\nbase_url = \"https://api.deepseek.com/v1\"\napi_key = \"sk-leg\"\nmodel = \"deepseek-chat\"\ncontext_window = 128000\n\n[models.\"leg/extra\"]\naccount = \"leg\"\nmodel = \"deepseek-coder\"\ncontext_window = 131072\n";
        let cfg: Config = toml::from_str(toml).unwrap();
        assert!(
            cfg.validate_provider_accounts_and_models().is_empty(),
            "{:?}",
            cfg.validate_provider_accounts_and_models()
        );
        let r = cfg.resolve_model(None).unwrap();
        assert_eq!(r.model, "deepseek-coder");
        assert_eq!(r.api_key.as_deref(), Some("sk-leg"));
        assert_eq!(r.base_url.as_deref(), Some("https://api.deepseek.com/v1"));
    }

    #[test]
    fn legacy_only_config_is_not_rewritten_on_serialize() {
        let cfg: Config = toml::from_str(LEGACY).unwrap();
        let rendered = cfg.serialize_for_disk(None).unwrap();
        assert!(
            rendered.contains("[providers.MyDeepSeek]"),
            "legacy section kept verbatim"
        );
        assert!(
            !rendered.contains("[provider_accounts"),
            "load/serialize must not auto-upgrade legacy into the new schema"
        );
    }

    #[test]
    fn provider_config_for_selection_covers_legacy_and_new_schema() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "providers": { "leg": { "type": "openai", "base_url": "https://legacy/v1", "model": "m", "context_window": 8000 } },
            "provider_accounts": { "acc": { "provider": "deepseek", "base_url": "https://mirror/v1" } },
            "models": { "acc/ds": { "account": "acc", "model": "deepseek-chat", "context_window": 131072 } }
        }))
        .unwrap();
        // Legacy provider returned verbatim.
        let leg = cfg.provider_config_for_selection("leg").unwrap();
        assert_eq!(leg.model, "m");
        assert_eq!(leg.base_url.as_deref(), Some("https://legacy/v1"));
        // New-schema model id reconstructs a ProviderConfig via resolve_model.
        let new = cfg.provider_config_for_selection("acc/ds").unwrap();
        assert_eq!(new.model, "deepseek-chat");
        assert_eq!(new.base_url.as_deref(), Some("https://mirror/v1"));
        assert_eq!(new.context_window, 131072);
        assert!(!new.ephemeral);
        // Unknown id → None.
        assert!(cfg.provider_config_for_selection("nope").is_none());
        assert!(cfg.selection_exists("leg") && cfg.selection_exists("acc/ds"));
        assert!(!cfg.selection_exists("nope"));
    }

    #[test]
    fn active_provider_resolves_new_schema_when_providers_empty() {
        // A CodingPlan-style config: everything in the new schema, no legacy
        // `[providers.*]`. active_provider must still resolve (regression: it
        // used to read only config.providers → Err → footer "未配置").
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "default_model": "JeikCode-deepseek-v4-flash",
            "provider_accounts": { "JeikCode": { "provider": "openai", "base_url": "" } },
            "models": { "JeikCode-deepseek-v4-flash": { "account": "JeikCode", "model": "deepseek-v4-flash", "context_window": 128000 } }
        }))
        .unwrap();
        assert!(cfg.providers.is_empty());
        let p = cfg.active_provider(None).unwrap();
        assert_eq!(p.model, "deepseek-v4-flash");
        assert_eq!(p.base_url.as_deref(), Some(""));
        // Falls back to a catalog model when the selection is dangling.
        let p2 = cfg.active_provider(Some("nope")).unwrap();
        assert_eq!(p2.model, "deepseek-v4-flash");
    }

    #[test]
    fn update_selection_reasoning_writes_to_correct_schema() {
        let mut cfg: Config = serde_json::from_value(serde_json::json!({
            "providers": { "leg": { "type": "openai", "base_url": "https://legacy/v1", "model": "m", "context_window": 8000 } },
            "provider_accounts": { "acc": { "provider": "deepseek" } },
            "models": { "acc/ds": { "account": "acc", "model": "deepseek-chat", "context_window": 131072 } }
        }))
        .unwrap();
        // New-schema model — covers the full reasoning/thinking field set.
        assert!(cfg.update_selection_reasoning("acc/ds", |r| {
            *r.thinking_enabled = Some(true);
            *r.reasoning_effort = Some("high".into());
            *r.thinking_type = Some("enabled".into());
            *r.thinking_keep = Some("all".into());
        }));
        assert_eq!(cfg.models["acc/ds"].thinking_enabled, Some(true));
        assert_eq!(
            cfg.models["acc/ds"].reasoning_effort.as_deref(),
            Some("high")
        );
        assert_eq!(
            cfg.models["acc/ds"].thinking_type.as_deref(),
            Some("enabled")
        );
        assert_eq!(cfg.models["acc/ds"].thinking_keep.as_deref(), Some("all"));
        // Legacy provider.
        assert!(cfg.update_selection_reasoning("leg", |r| *r.thinking_budget = Some(2048)));
        assert_eq!(cfg.providers["leg"].thinking_budget, Some(2048));
        // Unknown id → false, no write.
        assert!(!cfg.update_selection_reasoning("nope", |r| *r.thinking_enabled = Some(false)));
    }

    #[test]
    fn flat_providers_project_to_individual_accounts() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "providers": {
                "custom-glm": { "type": "openai", "base_url": "https://api.example.com/v1", "model": "GLM-5.2", "context_window": 64000 },
                "my-openai": { "type": "openai", "base_url": "https://api.openai.com/v1", "model": "gpt-4", "context_window": 128000 }
            }
        }))
        .unwrap();
        let accounts = cfg.logical_accounts();
        assert!(accounts.contains_key("custom-glm"));
        assert!(accounts.contains_key("my-openai"));

        let models = cfg.logical_models();
        assert_eq!(models["custom-glm"].account, "custom-glm");
        assert_eq!(models["my-openai"].account, "my-openai");
    }

    #[test]
    fn resolve_model_resolves_a_legacy_selection() {
        let cfg: Config = toml::from_str(LEGACY).unwrap();
        let r = cfg.resolve_model(None).unwrap();
        assert_eq!(r.selection_id, "MyDeepSeek");
        assert_eq!(r.account_id, "MyDeepSeek");
        assert_eq!(r.provider_type, "openai");
        assert_eq!(r.base_url.as_deref(), Some("https://api.deepseek.com/v1"));
        assert_eq!(r.api_key.as_deref(), Some("sk-legacy"));
        assert_eq!(r.model, "deepseek-chat");
        assert_eq!(r.context_window, 128000);
        assert_eq!(r.capable_model, Some(3));
    }

    #[test]
    fn resolve_model_uses_preset_default_base_url_when_account_omits_it() {
        let toml = "default_model = \"acc/ds\"\n\n[provider_accounts.acc]\nprovider = \"deepseek\"\napi_key = \"sk-x\"\n\n[models.\"acc/ds\"]\naccount = \"acc\"\nmodel = \"deepseek-chat\"\ncontext_window = 131072\n";
        let cfg: Config = toml::from_str(toml).unwrap();
        let r = cfg.resolve_model(None).unwrap();
        assert_eq!(r.provider_id, "deepseek");
        assert_eq!(r.provider_type, "openai");
        // Falls back to the deepseek preset's default endpoint.
        assert_eq!(r.base_url.as_deref(), Some("https://api.deepseek.com/v1"));
    }

    #[test]
    fn account_base_url_overrides_preset_default() {
        let toml = "default_model = \"acc/ds\"\n\n[provider_accounts.acc]\nprovider = \"deepseek\"\nbase_url = \"https://mirror.internal/v1\"\n\n[models.\"acc/ds\"]\naccount = \"acc\"\nmodel = \"deepseek-chat\"\ncontext_window = 131072\n";
        let cfg: Config = toml::from_str(toml).unwrap();
        assert_eq!(
            cfg.resolve_model(None).unwrap().base_url.as_deref(),
            Some("https://mirror.internal/v1")
        );
    }

    #[test]
    fn resolve_model_errors_are_secret_safe() {
        // A resolution failure must never echo an account credential.
        let toml = "default_model = \"missing\"\n\n[provider_accounts.acc]\nprovider = \"openai\"\napi_key = \"sk-SUPER-SECRET-XYZ\"\n\n[models.\"acc/m\"]\naccount = \"acc\"\nmodel = \"gpt\"\ncontext_window = 8000\n";
        let cfg: Config = toml::from_str(toml).unwrap();
        let err = cfg.resolve_model(None).unwrap_err().to_string();
        assert!(err.contains("missing"), "{err}");
        assert!(
            !err.contains("SUPER-SECRET"),
            "credential leaked in error: {err}"
        );
    }

    #[test]
    fn resolve_model_errors_without_a_selection() {
        let cfg = Config::default(); // no default_model, empty default_provider
        assert!(cfg.resolve_model(None).is_err());
    }

    #[test]
    fn default_context_window_routes_through_resolution() {
        // Legacy: equals providers[default_provider].context_window (128000).
        let legacy: Config = toml::from_str(LEGACY).unwrap();
        assert_eq!(legacy.default_context_window(), 128000);
        // New schema: equals the selected model profile's window.
        let toml = "default_model = \"acc/ds\"\n\n[provider_accounts.acc]\nprovider = \"deepseek\"\napi_key = \"sk-x\"\n\n[models.\"acc/ds\"]\naccount = \"acc\"\nmodel = \"deepseek-chat\"\ncontext_window = 200000\n";
        let cfg: Config = toml::from_str(toml).unwrap();
        assert_eq!(cfg.default_context_window(), 200000);
    }

    #[test]
    fn todo_tool_policy_defaults_and_parses() {
        let defaulted: Config = toml::from_str("").unwrap();
        assert!(defaulted.tools.todo.enabled);
        assert_eq!(defaulted.tools.todo.eager, TodoEagerness::Auto);

        let configured: Config =
            toml::from_str("[tools.todo]\nenabled = false\neager = \"always\"\n").unwrap();
        assert!(!configured.tools.todo.enabled);
        assert_eq!(configured.tools.todo.eager, TodoEagerness::Always);
    }

    #[test]
    fn tool_output_config_defaults_and_parses() {
        // Absent section → window-adaptive defaults (`None`) + default no-fold whitelist.
        let defaulted: Config = toml::from_str("").unwrap();
        assert_eq!(defaulted.tools.tool_output.max_bytes, None);
        assert_eq!(defaulted.tools.tool_output.terminal_max_bytes, None);
        assert_eq!(
            defaulted.tools.tool_output.no_fold_tools,
            default_no_fold_tools()
        );

        // Explicit values round-trip (both thresholds are configurable).
        let configured: Config =
            toml::from_str("[tools.tool_output]\nmax_bytes = 131072\nterminal_max_bytes = 32768\n")
                .unwrap();
        assert_eq!(configured.tools.tool_output.max_bytes, Some(131072));
        assert_eq!(configured.tools.tool_output.terminal_max_bytes, Some(32768));

        // 0 explicitly disables compression (distinct from absent).
        let zero: Config = toml::from_str("[tools.tool_output]\nmax_bytes = 0\n").unwrap();
        assert_eq!(zero.tools.tool_output.max_bytes, Some(0));
    }

    #[test]
    fn bash_tool_config_defaults_and_parses() {
        let defaulted: Config = toml::from_str("").unwrap();
        assert_eq!(defaulted.tools.bash.default_timeout_secs, 120);
        assert_eq!(defaulted.tools.bash.max_timeout_secs, 1800);
        assert_eq!(defaulted.tools.bash.silent_kill_secs, 60);
        assert_eq!(defaulted.tools.bash.second_levell_secs, 120);

        let configured: Config = toml::from_str(
            "[tools.bash]\ndefault_timeout_secs = 300\nmax_timeout_secs = 3600\nsilent_kill_secs = 600\nsecond_levell_secs = 90\n",
        )
        .unwrap();
        assert_eq!(configured.tools.bash.default_timeout_secs, 300);
        assert_eq!(configured.tools.bash.max_timeout_secs, 3600);
        assert_eq!(configured.tools.bash.silent_kill_secs, 600);
        assert_eq!(configured.tools.bash.second_levell_secs, 90);
        assert!(configured.tools.bash.long_bash_command_keyword.is_empty());

        let with_kw: Config =
            toml::from_str("[tools.bash]\nlong_bash_command_keyword = [\"ninja\", \"status\"]\n")
                .unwrap();
        assert_eq!(
            with_kw.tools.bash.long_bash_command_keyword,
            vec!["ninja".to_string(), "status".to_string()]
        );
    }

    #[test]
    fn append_long_bash_keyword_dedups_and_creates() {
        let dir = std::env::temp_dir().join(format!(
            "jeikcode-kw-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        assert!(append_long_bash_command_keyword_at(&path, "ninja").unwrap());
        assert!(!append_long_bash_command_keyword_at(&path, "Ninja").unwrap());
        assert!(append_long_bash_command_keyword_at(&path, "status").unwrap());
        let cfg: Config = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            cfg.tools.bash.long_bash_command_keyword,
            vec!["ninja".to_string(), "status".to_string()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_long_bash_keyword_from_file() {
        let dir = std::env::temp_dir().join(format!(
            "jeikcode-kw-rm-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        assert!(append_long_bash_command_keyword_at(&path, "ninja").unwrap());
        assert!(remove_long_bash_command_keyword_at(&path, "Ninja").unwrap());
        assert!(!remove_long_bash_command_keyword_at(&path, "ninja").unwrap());
        let cfg: Config = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(cfg.tools.bash.long_bash_command_keyword.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tool_timeouts_config_defaults_and_parses() {
        let defaulted: Config = toml::from_str("").unwrap();
        assert_eq!(defaulted.tools.timeouts.search_secs, 20);
        assert_eq!(defaulted.tools.timeouts.web_connect_secs, 12);
        assert_eq!(defaulted.tools.timeouts.web_request_secs, 72);
        assert_eq!(defaulted.tools.timeouts.mcp_secs, 180);
        assert_eq!(defaulted.tools.timeouts.skill_cmd_secs, 40);
        assert_eq!(defaulted.tools.timeouts.hook_secs, 30);
        assert_eq!(defaulted.tools.timeouts.fs_gate_secs, 36);

        let configured: Config = toml::from_str(
            "[tools.timeouts]\nsearch_secs = 60\nweb_connect_secs = 15\nweb_request_secs = 45\nskill_cmd_secs = 40\nhook_secs = 20\nfs_gate_secs = 12\n",
        )
        .unwrap();
        assert_eq!(configured.tools.timeouts.search_secs, 60);
        assert_eq!(configured.tools.timeouts.web_request_secs, 45);
        assert_eq!(configured.tools.timeouts.skill_cmd_secs, 40);
    }

    #[test]
    fn mcp_session_idle_ttl_defaults_to_ten_minutes_and_parses() {
        let defaulted: Config = toml::from_str("").unwrap();
        assert_eq!(defaulted.mcp.session.idle_ttl_secs, 600);

        let configured: Config = toml::from_str("[mcp.session]\nidle_ttl_secs = 120\n").unwrap();
        assert_eq!(configured.mcp.session.idle_ttl_secs, 120);

        let disabled: Config = toml::from_str("[mcp.session]\nidle_ttl_secs = 0\n").unwrap();
        assert_eq!(disabled.mcp.session.idle_ttl_secs, 0);
    }

    #[test]
    fn unique_account_and_scoped_model_naming_supports_duplicates() {
        let mut cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": {
                "newapi": { "provider": "chat-completions" },
                "newapi-2": { "provider": "anthropic" }
            }
        }))
        .unwrap();
        assert_eq!(cfg.unique_account_id("other", None), "other");
        // 同层级账号重名（含大小写变体）自动加 -2 / -3 后缀。
        assert_eq!(cfg.unique_account_id("newapi", None), "newapi-3");
        assert_eq!(cfg.unique_account_id("NewAPI", None), "NewAPI-3");
        // 编辑自身改大小写不会触发自冲突。
        assert_eq!(cfg.unique_account_id("NewAPI", Some("newapi")), "NewAPI");

        let (k1, d1) = cfg.resolve_unique_model_in_account("newapi", "gpt-4o", None);
        assert_eq!((k1.as_str(), d1.as_str()), ("newapi/gpt-4o", "gpt-4o"));
        cfg.models.insert(
            k1.clone(),
            serde_json::from_value(serde_json::json!({
                "account": "newapi",
                "model": "gpt-4o",
                "display_name": d1,
                "context_window": 128_000
            }))
            .unwrap(),
        );

        // 不同账号允许同名显示（不加 -2），通过 <account>/<name> 键绑定各自账号区分。
        let (k2, d2) = cfg.resolve_unique_model_in_account("newapi-2", "gpt-4o", None);
        assert_eq!((k2.as_str(), d2.as_str()), ("newapi-2/gpt-4o", "gpt-4o"));

        // 同账号内重名（不区分大小写）自动加 -2 / -3 后缀。
        let (k3, d3) = cfg.resolve_unique_model_in_account("newapi", "GPT-4o", None);
        assert_eq!((k3.as_str(), d3.as_str()), ("newapi/GPT-4o-2", "GPT-4o-2"));
        cfg.models.insert(
            k3,
            serde_json::from_value(serde_json::json!({
                "account": "newapi",
                "model": "gpt-4o",
                "display_name": d3,
                "context_window": 128_000
            }))
            .unwrap(),
        );
        let (k4, d4) = cfg.resolve_unique_model_in_account("newapi", "gpt-4o", None);
        assert_eq!((k4.as_str(), d4.as_str()), ("newapi/gpt-4o-3", "gpt-4o-3"));

        // 编辑自身改大小写时排除自身，保留原显示名不追加后缀。
        let (k_edit, d_edit) = cfg.resolve_unique_model_in_account("newapi", "GPT-4O", Some(&k1));
        assert_eq!(
            (k_edit.as_str(), d_edit.as_str()),
            ("newapi/GPT-4O", "GPT-4O")
        );
    }

    #[test]
    fn context_compaction_settings_clamp_and_toml_round_trip() {
        let clamped = ContextCompactionSettings {
            compaction_strategy: CompactionStrategyMode::Legacy,
            compact_threshold: 0.50,
            precompact_lead_tokens: 1_000_000,
            precompact_max_threshold: 0.40,
            precompact_max_wait_secs: 999,
            fresh_keep_ratio: 0.48,
            image_clean_scope: ImageCleanScopeMode::All,
            max_single_request_images: 250,
            max_history_images: 900,
            max_history_image_mb: 900,
            image_compression_mode: ImageCompressionMode::None,
        }
        .normalized();
        assert_eq!(clamped.image_clean_scope, ImageCleanScopeMode::All);
        assert_eq!(
            clamped.max_single_request_images,
            MAX_MAX_SINGLE_REQUEST_IMAGES
        );
        assert_eq!(clamped.max_history_images, MAX_MAX_HISTORY_IMAGES);
        assert_eq!(clamped.max_history_image_mb, MAX_MAX_HISTORY_IMAGE_MB);
        assert_eq!(clamped.image_compression_mode, ImageCompressionMode::None);
        assert_eq!(clamped.compaction_strategy, CompactionStrategyMode::Legacy);
        assert!((clamped.compact_threshold - 0.50).abs() < 1e-6);
        assert_eq!(clamped.precompact_lead_tokens, MAX_PRECOMPACT_LEAD_TOKENS);
        assert_eq!(
            ContextCompactionSettings {
                precompact_lead_tokens: 0,
                ..Default::default()
            }
            .normalized()
            .precompact_lead_tokens,
            0
        );
        assert_eq!(
            ContextCompactionSettings {
                precompact_lead_tokens: 1,
                ..Default::default()
            }
            .normalized()
            .precompact_lead_tokens,
            MIN_PRECOMPACT_LEAD_TOKENS
        );
        // max_threshold 不得低于 compact_threshold
        assert!((clamped.precompact_max_threshold - 0.50).abs() < 1e-6);
        assert_eq!(
            clamped.precompact_max_wait_secs,
            MAX_PRECOMPACT_MAX_WAIT_SECS
        );
        // fresh_keep_ratio 上限受 min(0.50, max(0.10, compact_threshold - 0.10)) 约束 = 0.40
        assert!((clamped.fresh_keep_ratio - 0.40).abs() < 1e-6);

        let mut cfg = Config::default();
        cfg.coding.apply_context_compaction_settings(clamped);
        let serialized = toml::to_string(&cfg).expect("serialize");
        let parsed: Config = toml::from_str(&serialized).expect("deserialize");
        assert_eq!(parsed.coding.context_compaction_settings(), clamped);

        // 历史遗留 compact_max_tokens 兼容解析但不覆盖新 6 项契约。
        let legacy: Config =
            toml::from_str("[coding]\ncompact_max_tokens = 12345\n").expect("parse legacy");
        assert_eq!(legacy.coding.compact_max_tokens, Some(12345));
        assert_eq!(
            legacy.coding.context_compaction_settings(),
            ContextCompactionSettings::default()
        );
    }
}
