//! 提示词统一 Markdown 模块管理与运行时热重载缓存。
//!
//! 职责边界：
//! - 锁定核心块 `Environment`（`block_1`）：完全由 Rust 代码内置运行时上下文直读拼装，不再写盘下发 `init.yaml`，亦不暴露文件路径；
//! - 可编辑系统块（`System Rules`、`Command Execution`、`Explore Strategy`）、内置用户区资产（`Toolcall Batch`）与全部用户/自定义块：
//!   统一以纯 `.md` 文件存储于 `~/.jeikcode/prompts/<块名>.md`（全局）与 `<workspace>/.jeikcode/prompts/<块名>.md`（工作区），
//!   配合同目录下的 `order.json` 记录顺序、启用状态、角色（`system` / `user`）以及 `first_user_query` 配置；
//! - 兼容低版本遗留资产：首次读取/加载目录时自动归档遗留 `init.yaml` -> `.legacy/init.yaml.bak`，并将自定义 `rules.yaml` 幂等渲染转换为
//!   `System Rules.md` 后归档至 `.legacy/rules.yaml.bak`。

use async_trait::async_trait;
use jeikcode_kernel::hook::LifecycleHooks;
use jeikcode_kernel::message::{Conversation, Role};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::UNIX_EPOCH;

/// 文件名非法字符集合（跨 Windows / POSIX 安全统一校验）。
pub const INVALID_PROMPT_NAME_CHARS: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

pub const BUILTIN_SYS_RULES_ID: &str = "sys-2";
pub const BUILTIN_SYS_RULES_LABEL: &str = "System Rules";
pub const BUILTIN_SYS_RULES_TAG: &str = "system_rules";

pub const BUILTIN_CMD_EXEC_ID: &str = "sys-3";
pub const BUILTIN_CMD_EXEC_LABEL: &str = "Command Execution";
pub const BUILTIN_CMD_EXEC_TAG: &str = "command_execution";

pub const BUILTIN_EXPLORE_ID: &str = "sys-4";
pub const BUILTIN_EXPLORE_LABEL: &str = "Explore Strategy";
pub const BUILTIN_EXPLORE_TAG: &str = "explore_strategy";

/// 内置用户区资产 `Toolcall Batch`：默认落于首条真实用户消息之前，可编辑、启停与重置。
pub const BUILTIN_TOOLCALL_BATCH_ID: &str = "usr-1";
pub const BUILTIN_TOOLCALL_BATCH_LABEL: &str = "Toolcall Batch";

pub const DEFAULT_SYSTEM_RULES_MD: &str = include_str!("../assets/prompts/System Rules.md");
pub const DEFAULT_COMMAND_EXECUTION_MD: &str =
    include_str!("../assets/prompts/Command Execution.md");
pub const DEFAULT_EXPLORE_STRATEGY_MD: &str = include_str!("../assets/prompts/Explore Strategy.md");
pub const DEFAULT_TOOLCALL_BATCH_MD: &str = include_str!("../assets/prompts/Toolcall Batch.md");

/// 内置提示词资产定义：`role` / `kind` / `tag` 与默认正文集中声明。
/// 加载与保存统一以此为准，避免再从文件名或旧 `order.json` 猜测内置块角色（用户区资产不得被强制改回系统区）。
struct BuiltinPromptDef {
    id: &'static str,
    label: &'static str,
    role: &'static str,
    kind: &'static str,
    tag: Option<&'static str>,
    content: &'static str,
}

const BUILTIN_PROMPT_DEFS: &[BuiltinPromptDef] = &[
    BuiltinPromptDef {
        id: BUILTIN_SYS_RULES_ID,
        label: BUILTIN_SYS_RULES_LABEL,
        role: "system",
        kind: "core_editable",
        tag: Some(BUILTIN_SYS_RULES_TAG),
        content: DEFAULT_SYSTEM_RULES_MD,
    },
    BuiltinPromptDef {
        id: BUILTIN_CMD_EXEC_ID,
        label: BUILTIN_CMD_EXEC_LABEL,
        role: "system",
        kind: "core_editable",
        tag: Some(BUILTIN_CMD_EXEC_TAG),
        content: DEFAULT_COMMAND_EXECUTION_MD,
    },
    BuiltinPromptDef {
        id: BUILTIN_EXPLORE_ID,
        label: BUILTIN_EXPLORE_LABEL,
        role: "system",
        kind: "core_editable",
        tag: Some(BUILTIN_EXPLORE_TAG),
        content: DEFAULT_EXPLORE_STRATEGY_MD,
    },
    BuiltinPromptDef {
        id: BUILTIN_TOOLCALL_BATCH_ID,
        label: BUILTIN_TOOLCALL_BATCH_LABEL,
        role: "user",
        kind: "core_editable",
        tag: None,
        content: DEFAULT_TOOLCALL_BATCH_MD,
    },
];

/// 首次启动下发至 `~/.jeikcode/prompts/` 的纯 Markdown 默认模板（已彻底移除 `init.yaml` 与 `rules.yaml`）。
pub const PROMPT_SEEDS: &[(&str, &str)] = &[
    ("System Rules.md", DEFAULT_SYSTEM_RULES_MD),
    ("Command Execution.md", DEFAULT_COMMAND_EXECUTION_MD),
    ("Explore Strategy.md", DEFAULT_EXPLORE_STRATEGY_MD),
    ("Toolcall Batch.md", DEFAULT_TOOLCALL_BATCH_MD),
];

/// 内置只读锁定系统基线 `Environment`（`block_1`）：不再读取磁盘 `init.yaml`，移除 `- Git branch:` 检测。
const BUILTIN_ENVIRONMENT_TEMPLATE: &str = "\
<environment>
## Identity & Language
- Identity: JeikCode AI coding Agent, provided by Jeik, running on your underlying model.
- Model identity: Report your actual underlying model code when asked.
- Language: Always reply in the user's language.

## Configuration & Rules
### Paths
- User home: `{user_home}` (`~` expands here in built-in tools).
- JeikCode data directory: `{jeikcode_data_dir}`{data_dir_suffix}. Before inspecting the data directory, call `jeikcode_config(action=\"guide\", topic=...)` for guidance instead of blind `grep` sweeps.
- Project working directory: `{working_dir}` (project config under `./` or `./.jeikcode/`).
- Paths under `.jeikcode_store/` in the conversation represent files manually uploaded by the user and can be accessed directly.

### Configuration Read Boundary
Read config files proactively only when explicitly asked to configure or troubleshoot issues:
- By default, answer questions about visible tools, MCP, Skills, rules, or conversation history directly from context.
- Only when explicitly asked to inspect or change config, query session records, or troubleshoot JeikCode issues or logs, call `jeikcode_config` first, then look up only what you need. Session history is stored in SQLite rather than plain text, so it cannot be grepped directly—read the guide first.

### Rule Sources & Precedence
- `<project_instructions>`: project rules (`AGENTS.md`, `JEIKCODE.md`, `CLAUDE.md`); when editing project rules, update only `./AGENTS.md`.
- `<memory>` / `<user_preferences>`: global preferences (`preferences/memory.md`, `preferences/user-wrap.md`, `rules.md`, `glossary.md`, `dbwords.md`).
- `<system_rules>`: default rules.
- `prompts/`, `preferences/`, and project `AGENTS.md` apply on the next turn; `config.toml`, `mcp.json`, and `skills` require reload.
- Non-conflicting rules stack; on conflict: `project_instructions >> memory > user_preferences > system_rules`.
- When a rule governs normative work directed at others (e.g. opinions on others' work, requests, code review, coding standards, or PR review), apply only the public `project_instructions` rules; do not include personal preferences from `user_preferences`, `memory`, etc. In all other cases, determine each rule's effective scope by whether the work conflicts.

## Tool Invocation
- Precedence when multiple options apply: `Skills > MCP > Built-in Tools > Custom Scripts`.

## Runtime Environment
- Platform: {os_platform}.
- Hardware: {hardware_spec}.
- Command habit: {command_habit}.

{platform_conventions_section}### Safety Constraints
- Never run unbounded `**` scans on OS roots (`C:/Users`, `/`, `$HOME`). If cwd is a system root (`C:/`, `D:/`, `~/`, `/home`, etc.), do not treat `.` as a project root or run full-table/full-collection/whole-folder sweeps.
{low_ram_constraint}{github_coauthor_section}
</environment>";

/// Windows 专属平台约定（仅 Windows 构建注入）。
const BUILTIN_WINDOWS_PLATFORM_CONVENTIONS: &str = "\
### Platform Conventions
- Use `\"$TMPDIR\"` / `\"$DESKTOP\"` in bash (native aliases `\"$TMPDIR_WIN\"` / `\"$DESKTOP_WIN\"` for nested non-bash shells) instead of `/tmp` or `~/Desktop`.
- Convert other POSIX paths before passing to Windows-native programs (Python/Node/curl): `cygpath -m \"$path\"`; always quote paths.";

const LOW_RAM_THRESHOLD_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const BUILTIN_LOW_RAM_CONSTRAINT: &str = "- Resource constraint: Do not run resource-heavy builds or tests (such as Rust or Go compilation/test suites) on machines with less than 1 GB of RAM.\n";

/// 内置只读基线 `Environment` 按系统设置开关附带的 GitHub 共同署名规范（保持纯英文 Agent Core 规范）。
const BUILTIN_GITHUB_COAUTHOR_SECTION: &str = "\
## Git Commit & Co-Authorship Specification (GitHub Only)
For Git commits created or assisted by JeikCode when the current repository's Git remote URL belongs to GitHub (rather than another Git platform), append the official JeikCode co-authorship trailer at the end of the commit message:
```text
Co-Authored-By: jeikcode <code@jeikcode.top>
```";

pub const DEFAULT_SYSTEM_REMINDER_PREVIEW: &str = "\
<system-reminder>
Current date: {{current_date}}

Current session ID: {{current_session_id}} — Use this ONLY when the user reports session-data anomalies, when invoking a skill or tool that accepts a session ID, or when troubleshooting programmatic bugs.
</system-reminder>";

fn default_true() -> bool {
    true
}

fn default_role_system() -> String {
    "system".to_string()
}

fn default_order_version() -> u32 {
    1
}

/// `order.json` 单条块元数据。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromptOrderEntry {
    pub id: String,
    pub label: String,
    #[serde(default = "default_role_system")]
    pub role: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// 首次用户提问前后缀包装模板配置。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct FirstUserQueryConfig {
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

/// `prompts/order.json` 持久化结构。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromptsOrderFile {
    #[serde(default = "default_order_version")]
    pub version: u32,
    #[serde(default)]
    pub blocks: Vec<PromptOrderEntry>,
    #[serde(default)]
    pub first_user_query: FirstUserQueryConfig,
}

impl Default for PromptsOrderFile {
    fn default() -> Self {
        Self {
            version: 1,
            blocks: Vec::new(),
            first_user_query: FirstUserQueryConfig::default(),
        }
    }
}

/// WebUI / API 使用的单条提示词块 DTO（对齐 `mock-settings-state.ts`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptBlockDto {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    pub role: String,
    pub kind: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    pub readonly: bool,
    pub deletable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resettable: Option<bool>,
    pub enabled: bool,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_content: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserInputWrapDto {
    pub file_path: String,
    pub source: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirstUserQueryDto {
    pub file_path: String,
    pub source: String,
    pub content: String,
    pub prefix: String,
    pub suffix: String,
    pub system_reminder_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptsConfigResponse {
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
    pub stamp: String,
    pub system_blocks: Vec<PromptBlockDto>,
    pub user_input_wrap: UserInputWrapDto,
    pub user_blocks: Vec<PromptBlockDto>,
    pub first_user_query: FirstUserQueryDto,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveUserInputWrapInput {
    pub content: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct SaveFirstUserQueryInput {
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SavePromptsConfigRequest {
    pub scope: String,
    #[serde(default)]
    pub working_dir: Option<String>,
    #[serde(default)]
    pub system_blocks: Vec<PromptBlockDto>,
    #[serde(default)]
    pub user_input_wrap: Option<SaveUserInputWrapInput>,
    #[serde(default)]
    pub user_blocks: Vec<PromptBlockDto>,
    #[serde(default)]
    pub first_user_query: Option<SaveFirstUserQueryInput>,
}

/// 遗留 `rules.yaml` 反序列化结构：仅用于一次性向 `System Rules.md` 无损迁移，不再参与实时运行时解析。
#[derive(Debug, Clone, Deserialize, Default)]
struct LegacyRulesYaml {
    raw: Option<String>,
    workflow: Option<LegacyWorkflow>,
    prohibitions: Option<Vec<String>>,
    tools_discipline: Option<LegacyToolsDiscipline>,
    locating_code: Option<LegacyLocatingCode>,
    doing_tasks: Option<Vec<String>>,
    when_commands_fail: Option<String>,
    risky_actions: Option<String>,
    scope: Option<String>,
    output: Option<LegacyOutput>,
    chinese_support: Option<String>,
    skills: Option<String>,
    firm_execution_discipline: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct LegacyWorkflow {
    principle: Option<String>,
    first_round_reflex: Option<String>,
    surgical_context: Option<String>,
    never_negative_conclusion: Option<String>,
    collect_aggressively: Option<String>,
    batched_parallel_exploration: Option<String>,
    general_phases: Option<HashMap<String, String>>,
    guidelines: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct LegacyToolsDiscipline {
    concurrency_principle: Option<String>,
    mandatory_parallel: Option<Vec<String>>,
    tool_preferences: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct LegacyLocatingCode {
    explore_first: Option<String>,
    business_concepts: Option<String>,
    upgrade_rule: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct LegacyOutput {
    signposts: Option<String>,
    conciseness: Option<String>,
    language_match: Option<String>,
    structured_data: Option<String>,
    content_transformation: Option<String>,
}

#[derive(Debug, Clone)]
struct LoadedPromptsDir {
    order: PromptsOrderFile,
    /// 各块最新内容（key 为块 ID）。
    contents: HashMap<String, String>,
}

#[derive(Debug, Clone)]
struct CachedDirState {
    fingerprint: u64,
    loaded: LoadedPromptsDir,
}

static PROMPT_DIR_CACHE: OnceLock<RwLock<HashMap<PathBuf, CachedDirState>>> = OnceLock::new();

fn dir_cache() -> &'static RwLock<HashMap<PathBuf, CachedDirState>> {
    PROMPT_DIR_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

#[cfg(test)]
thread_local! {
    static FORCE_EMBEDDED_RULES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 仅单元测试使用：强制使用内嵌默认 `.md` 种子而不读取外部 home。
#[cfg(test)]
pub(crate) struct EmbeddedRulesGuard(bool);

#[cfg(test)]
impl EmbeddedRulesGuard {
    pub(crate) fn new() -> Self {
        let previous = FORCE_EMBEDDED_RULES.with(|flag| flag.replace(true));
        Self(previous)
    }
}

#[cfg(test)]
impl Drop for EmbeddedRulesGuard {
    fn drop(&mut self) {
        FORCE_EMBEDDED_RULES.with(|flag| flag.set(self.0));
    }
}

/// 清空提示词内存缓存（测试或外置保存后刷新）。
#[doc(hidden)]
pub fn invalidate_cache_for_test() {
    dir_cache()
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

fn strip_utf8_bom(content: &str) -> &str {
    content.strip_prefix('\u{feff}').unwrap_or(content)
}

const WINDOWS_RESERVED_STEMS: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_windows_reserved_prompt_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim();
    WINDOWS_RESERVED_STEMS
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
}

/// 校验前端/接口提交的提示词块名称是否可安全映射为 `<块名>.md` 文件名。
pub fn validate_prompt_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err("Prompt block name cannot be empty, '.', or '..'.".to_string());
    }
    if trimmed.chars().count() > 64 {
        return Err("Prompt block name cannot exceed 64 characters.".to_string());
    }
    if trimmed.ends_with('.') || trimmed.contains("..") {
        return Err("Prompt block name cannot end with '.' or contain '..'.".to_string());
    }
    if is_windows_reserved_prompt_name(trimmed) {
        return Err("Prompt block name cannot be a Windows reserved device name.".to_string());
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || INVALID_PROMPT_NAME_CHARS.contains(&c))
    {
        return Err(
            "Prompt block name cannot contain \\ / : * ? \" < > | or control characters."
                .to_string(),
        );
    }
    Ok(trimmed.to_string())
}

/// 为历史数据迁移清洗非法文件名字符，收敛为 `-` 与单空格。
pub fn sanitize_prompt_name_for_migration(name: &str, fallback: &str) -> String {
    let replaced: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || INVALID_PROMPT_NAME_CHARS.contains(&c) {
                '-'
            } else {
                c
            }
        })
        .collect();
    let cleaned = replaced.trim().trim_matches('.');
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned.to_string()
    }
}

/// 解析全局配置根目录。
///
/// 统一委托 `Config::config_dir()`，与 WebUI API（`resolve_global_home_dir_for_api`）
/// 和会话/config/auth 完全同根。此前这里自行解析 `dirs::home_dir().join(".jeikcode")`，
/// 在 home 规则与 `Config::config_dir()` 不一致时会造成**写一处、读另一处**的分裂
/// （API 写入 `config_dir()/prompts`，运行时 agent 却读另一个 home 的 `prompts`）。
pub fn resolve_global_home_dir() -> Option<PathBuf> {
    Some(jeikcode_config::Config::config_dir())
}

/// 给 Daemon API 使用的全局配置目录解析（与 [`resolve_global_home_dir`] 完全同源，
/// 保留独立函数名以标明调用语境）。
fn resolve_global_home_dir_for_api() -> PathBuf {
    jeikcode_config::Config::config_dir()
}

/// 幂等首次下发全局默认 Markdown 模板与 `order.json`（不覆盖用户已有的 `.md` 或 `order.json`）。
pub fn seed_default_prompts() {
    #[cfg(test)]
    {
        return;
    }
    #[cfg(not(test))]
    {
        let Some(home) = resolve_global_home_dir() else {
            return;
        };
        let prompts_dir = home.join("prompts");
        migrate_legacy_prompts_dir(&prompts_dir);
        seed_prompts_into(&prompts_dir);
    }
}

/// 对指定目录补齐缺失的内置 `.md` 模板与默认 `order.json`。
pub fn seed_prompts_into(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    for (name, content) in PROMPT_SEEDS {
        let dest = dir.join(name);
        if dest.exists() {
            continue;
        }
        let _ = std::fs::write(&dest, content);
    }
    let order_path = dir.join("order.json");
    if !order_path.exists() {
        let _ = std::fs::write(&order_path, default_order_json_string());
    }
}

/// 生成默认 `prompts/order.json` 模板正文（供初始化与 config_sync 首次下发复用）。
pub fn default_order_json_string() -> String {
    let default_order = PromptsOrderFile {
        version: 1,
        blocks: builtin_default_order_entries(),
        first_user_query: FirstUserQueryConfig::default(),
    };
    let json = serde_json::to_string_pretty(&default_order).unwrap_or_else(|_| "{}".to_string());
    format!("{json}\n")
}

fn builtin_default_order_entries() -> Vec<PromptOrderEntry> {
    BUILTIN_PROMPT_DEFS
        .iter()
        .map(|def| PromptOrderEntry {
            id: def.id.to_string(),
            label: def.label.to_string(),
            role: def.role.to_string(),
            kind: def.kind.to_string(),
            tag: def.tag.map(ToOwned::to_owned),
            enabled: true,
        })
        .collect()
}

fn builtin_def_for(id: &str, label: &str) -> Option<&'static BuiltinPromptDef> {
    BUILTIN_PROMPT_DEFS
        .iter()
        .find(|def| def.id == id || def.label == label)
}

fn builtin_default_content_for(id: &str, label: &str) -> Option<&'static str> {
    builtin_def_for(id, label).map(|def| def.content)
}

fn builtin_tag_for(id: &str) -> Option<&'static str> {
    BUILTIN_PROMPT_DEFS
        .iter()
        .find(|def| def.id == id)
        .and_then(|def| def.tag)
}

fn render_legacy_rules_yaml(cfg: &LegacyRulesYaml) -> String {
    if let Some(raw) = &cfg.raw {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return wrap_with_tag_if_missing(trimmed, "system_rules");
        }
    }
    let mut out = String::new();
    if let Some(wf) = &cfg.workflow {
        out.push_str("## WORKFLOW:\n");
        if let Some(p) = &wf.principle {
            out.push_str(&format!("{p}\n\n"));
        }
        for item in [
            &wf.first_round_reflex,
            &wf.surgical_context,
            &wf.never_negative_conclusion,
            &wf.collect_aggressively,
            &wf.batched_parallel_exploration,
        ]
        .into_iter()
        .flatten()
        {
            out.push_str(&format!("- {item}\n"));
        }
        if let Some(phases) = &wf.general_phases {
            let sorted: BTreeMap<_, _> = phases.iter().collect();
            for (k, v) in sorted {
                out.push_str(&format!("- Phase ({k}): {v}\n"));
            }
        }
        if let Some(guide) = &wf.guidelines {
            let sorted: BTreeMap<_, _> = guide.iter().collect();
            for (_, v) in sorted {
                out.push_str(&format!("- {v}\n"));
            }
        }
        out.push('\n');
    }
    if let Some(prohibitions) = &cfg.prohibitions {
        if !prohibitions.is_empty() {
            out.push_str("## PROHIBITIONS (MANDATORY):\n");
            for item in prohibitions {
                out.push_str(&format!("- {item}\n"));
            }
            out.push('\n');
        }
    }
    if let Some(td) = &cfg.tools_discipline {
        out.push_str("## TOOLS & PARALLEL EXECUTION (CRITICAL EFFICIENCY):\n");
        if let Some(p) = &td.concurrency_principle {
            out.push_str(&format!("{p}\n\n"));
        }
        if let Some(mand) = &td.mandatory_parallel {
            out.push_str("MANDATORY parallel scenarios:\n");
            for item in mand {
                out.push_str(&format!("- {item}\n"));
            }
            out.push('\n');
        }
        if let Some(prefs) = &td.tool_preferences {
            let sorted: BTreeMap<_, _> = prefs.iter().collect();
            for (k, v) in sorted {
                out.push_str(&format!("- {k}: {v}\n"));
            }
            out.push('\n');
        }
    }
    if let Some(lc) = &cfg.locating_code {
        out.push_str("## LOCATING CODE:\n");
        let mut n = 1u32;
        if let Some(e) = &lc.explore_first {
            out.push_str(&format!("{n}. {e}\n"));
            n += 1;
        }
        if let Some(b) = &lc.business_concepts {
            out.push_str(&format!("{n}. {b}\n"));
            n += 1;
        }
        if let Some(u) = &lc.upgrade_rule {
            out.push_str(&format!("{n}. UPGRADE: {u}\n"));
        }
        out.push('\n');
    }
    if let Some(dt) = &cfg.doing_tasks {
        out.push_str("## DOING TASKS:\n");
        for rule in dt {
            out.push_str(&format!("- {rule}\n"));
        }
        out.push('\n');
    }
    if let Some(wcf) = &cfg.when_commands_fail {
        out.push_str(&format!("## WHEN COMMANDS FAIL:\n{wcf}\n\n"));
    }
    if let Some(ra) = &cfg.risky_actions {
        out.push_str(&format!("## RISKY ACTIONS:\n{ra}\n\n"));
    }
    if let Some(sc) = &cfg.scope {
        out.push_str(&format!("## SCOPE:\n{sc}\n\n"));
    }
    if let Some(o) = &cfg.output {
        out.push_str("## OUTPUT:\n");
        if let Some(s) = &o.signposts {
            out.push_str(&format!("- Milestone Status: {s}\n"));
        }
        if let Some(c) = &o.conciseness {
            out.push_str(&format!("- Conciseness: {c}\n"));
        }
        if let Some(l) = &o.language_match {
            out.push_str(&format!("- Language: {l}\n"));
        }
        if let Some(t) = &o.structured_data {
            out.push_str(&format!("- Tables: {t}\n"));
        }
        if let Some(ct) = &o.content_transformation {
            out.push_str(&format!("- Transformation: {ct}\n"));
        }
        out.push('\n');
    }
    if let Some(cs) = &cfg.chinese_support {
        out.push_str(&format!("## CHINESE CODE SUPPORT:\n{cs}\n\n"));
    }
    if let Some(sk) = &cfg.skills {
        out.push_str(&format!("## SKILLS:\n{sk}\n\n"));
    }
    if let Some(firm) = &cfg.firm_execution_discipline {
        if !firm.is_empty() {
            out.push_str("## EXECUTION DISCIPLINE (MANDATORY):\n");
            for item in firm {
                out.push_str(&format!("- {item}\n"));
            }
            out.push('\n');
        }
    }
    let body = out.trim();
    if body.is_empty() {
        String::new()
    } else {
        wrap_with_tag_if_missing(body, "system_rules")
    }
}

fn wrap_with_tag_if_missing(body: &str, tag: &str) -> String {
    let trimmed = body.trim();
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    if trimmed.starts_with(&open) && trimmed.ends_with(&close) {
        return trimmed.to_string();
    }
    let stripped = trimmed
        .strip_prefix("<workflow_and_execution_discipline>")
        .unwrap_or(trimmed)
        .trim();
    let stripped = stripped
        .strip_suffix("</workflow_and_execution_discipline>")
        .unwrap_or(stripped)
        .trim();
    let stripped = stripped.strip_prefix(&open).unwrap_or(stripped).trim();
    let stripped = stripped.strip_suffix(&close).unwrap_or(stripped).trim();
    if tag == BUILTIN_SYS_RULES_TAG {
        format!("{open}\n\n{stripped}\n\n{close}")
    } else {
        format!("{open}\n{stripped}\n{close}")
    }
}

/// 幂等迁移提示词目录中的旧版 `.yaml` 文件：
/// - `init.yaml` -> `.legacy/init.yaml.bak`（锁定基线已内置代码，不再下发文件）
/// - `rules.yaml` -> 提取渲染至 `System Rules.md`（若尚不存在），原文件归档至 `.legacy/rules.yaml.bak`。
pub fn migrate_legacy_prompts_dir(prompts_dir: &Path) {
    if !prompts_dir.is_dir() {
        return;
    }
    let legacy_dir = prompts_dir.join(".legacy");
    let init_yaml = prompts_dir.join("init.yaml");
    if init_yaml.is_file() {
        jeikcode_config::util::migrate_legacy_file(&init_yaml, &legacy_dir.join("init.yaml.bak"));
    }

    let rules_yaml = prompts_dir.join("rules.yaml");
    if rules_yaml.is_file() {
        let target_md = prompts_dir.join(format!("{BUILTIN_SYS_RULES_LABEL}.md"));
        let mut migrated_ok = target_md.exists();
        if !target_md.exists() {
            if let Ok(raw_text) = std::fs::read_to_string(&rules_yaml) {
                match serde_yaml::from_str::<LegacyRulesYaml>(strip_utf8_bom(&raw_text)) {
                    Ok(parsed) => {
                        let rendered = render_legacy_rules_yaml(&parsed);
                        if !rendered.is_empty()
                            && std::fs::write(&target_md, format!("{rendered}\n")).is_ok()
                        {
                            migrated_ok = true;
                        }
                    }
                    Err(e) => {
                        tracing::warn!(
                            "[prompts] failed to parse legacy `{}` (leaving file untouched): {e}",
                            rules_yaml.display()
                        );
                    }
                }
            }
        }
        if migrated_ok {
            jeikcode_config::util::migrate_legacy_file(
                &rules_yaml,
                &legacy_dir.join("rules.yaml.bak"),
            );
        }
    }
}

fn dir_fingerprint(prompts_dir: &Path, extra_file: Option<&Path>) -> u64 {
    let mut entries: Vec<(String, u128, u64)> = Vec::new();
    let push_file = |list: &mut Vec<(String, u128, u64)>, name: String, p: &Path| {
        if let Ok(meta) = std::fs::metadata(p) {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            list.push((name, mtime, meta.len()));
        }
    };

    if prompts_dir.is_dir() {
        push_file(
            &mut entries,
            "order.json".to_string(),
            &prompts_dir.join("order.json"),
        );
        push_file(
            &mut entries,
            "rules.yaml".to_string(),
            &prompts_dir.join("rules.yaml"),
        );
        push_file(
            &mut entries,
            "init.yaml".to_string(),
            &prompts_dir.join("init.yaml"),
        );
        if let Ok(rd) = std::fs::read_dir(prompts_dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("md") {
                    if let Some(fname) = p.file_name().and_then(|n| n.to_str()) {
                        push_file(&mut entries, format!("md:{fname}"), &p);
                    }
                }
            }
        }
    }
    if let Some(extra) = extra_file {
        if extra.is_file() {
            push_file(&mut entries, "__extra__".to_string(), extra);
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    entries.hash(&mut hasher);
    hasher.finish()
}

fn is_human_doc_file_name(name: &str) -> bool {
    name.starts_with("root_docs_")
}

fn discover_markdown_files(prompts_dir: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(prompts_dir) else {
        return map;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        if !p.is_file() || p.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_human_doc_file_name(fname) {
            continue;
        }
        let stem = fname.trim_end_matches(".md").to_string();
        if let Ok(text) = std::fs::read_to_string(&p) {
            map.insert(stem, strip_utf8_bom(&text).to_string());
        }
    }
    map
}

fn load_prompts_dir_uncached(prompts_dir: &Path, is_global: bool) -> LoadedPromptsDir {
    migrate_legacy_prompts_dir(prompts_dir);

    let disk_order: Option<PromptsOrderFile> =
        std::fs::read_to_string(prompts_dir.join("order.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<PromptsOrderFile>(strip_utf8_bom(&s)).ok());
    let md_files = discover_markdown_files(prompts_dir);

    let mut entries: Vec<PromptOrderEntry> = Vec::new();
    let mut seen_labels_lower: HashSet<String> = HashSet::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut contents: HashMap<String, String> = HashMap::new();

    if let Some(order) = &disk_order {
        for mut item in order.blocks.clone() {
            if item.id == "sys-1" || item.kind == "core_locked" {
                continue;
            }
            item.label = sanitize_prompt_name_for_migration(&item.label, &item.id);
            let builtin_def = if is_global {
                builtin_def_for(&item.id, &item.label)
            } else {
                None
            };
            if let Some(def) = builtin_def {
                // 内置资产的角色/形态由定义表裁决，旧 `order.json` 里被写成系统区的记录也会被纠正。
                item.kind = def.kind.to_string();
                item.role = def.role.to_string();
                item.tag = if def.role == "user" {
                    None
                } else {
                    item.tag.clone().or_else(|| def.tag.map(ToOwned::to_owned))
                };
            } else {
                item.kind = "custom".to_string();
                if item.role != "user" {
                    item.role = "system".to_string();
                }
            }

            let file_body = md_files
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(&item.label))
                .map(|(_, v)| v.clone());
            let resolved_body = file_body
                .or_else(|| builtin_def.map(|def| strip_utf8_bom(def.content).to_string()));
            let Some(body) = resolved_body else {
                continue;
            };
            seen_labels_lower.insert(item.label.to_ascii_lowercase());
            seen_ids.insert(item.id.clone());
            contents.insert(item.id.clone(), body);
            entries.push(item);
        }
    }

    if is_global {
        for def in builtin_default_order_entries() {
            if seen_ids.contains(&def.id)
                || seen_labels_lower.contains(&def.label.to_ascii_lowercase())
            {
                continue;
            }
            let file_body = md_files
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(&def.label))
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| {
                    builtin_default_content_for(&def.id, &def.label)
                        .unwrap_or_default()
                        .to_string()
                });
            seen_labels_lower.insert(def.label.to_ascii_lowercase());
            seen_ids.insert(def.id.clone());
            contents.insert(def.id.clone(), file_body);
            entries.push(def);
        }
    }

    // 同步纳管磁盘上存在但未写入 `order.json` 的扩展 `.md` 提示词文件
    for (stem, body) in md_files {
        let lower = stem.to_ascii_lowercase();
        if seen_labels_lower.contains(&lower) {
            continue;
        }
        let clean_label = sanitize_prompt_name_for_migration(&stem, "custom-prompt");
        let slug: String = clean_label
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        lower.hash(&mut h);
        let short_hash = h.finish() & 0xff_ffff;
        let base_id = if !clean_label.is_ascii() {
            format!("custom-{slug}-{short_hash:06x}")
        } else {
            format!("custom-{slug}")
        };
        let id = if seen_ids.contains(&base_id) {
            format!("custom-{slug}-{short_hash:06x}")
        } else {
            base_id
        };
        seen_ids.insert(id.clone());
        seen_labels_lower.insert(lower);
        contents.insert(id.clone(), body);
        entries.push(PromptOrderEntry {
            id,
            label: clean_label,
            role: "system".to_string(),
            kind: "custom".to_string(),
            tag: None,
            enabled: true,
        });
    }

    LoadedPromptsDir {
        order: PromptsOrderFile {
            version: 1,
            blocks: entries,
            first_user_query: disk_order.map(|o| o.first_user_query).unwrap_or_default(),
        },
        contents,
    }
}

fn dir_timestamps_stable(prompts_dir: &Path) -> bool {
    const GRANULARITY: std::time::Duration = std::time::Duration::from_millis(1500);
    let check_path = |p: &Path| -> bool {
        let Ok(meta) = std::fs::metadata(p) else {
            return true;
        };
        if !meta.is_file() {
            return true;
        }
        meta.modified()
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= GRANULARITY)
    };
    if !prompts_dir.is_dir() {
        return true;
    }
    if !check_path(&prompts_dir.join("order.json")) {
        return false;
    }
    if let Ok(rd) = std::fs::read_dir(prompts_dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_file()
                && p.extension().and_then(|e| e.to_str()) == Some("md")
                && !check_path(&p)
            {
                return false;
            }
        }
    }
    true
}

fn load_prompts_dir_cached(prompts_dir: &Path, is_global: bool) -> LoadedPromptsDir {
    // 若存在遗留 yaml 先触发一次轻量迁移再取指纹
    if prompts_dir.join("init.yaml").is_file() || prompts_dir.join("rules.yaml").is_file() {
        migrate_legacy_prompts_dir(prompts_dir);
    }
    let fp = dir_fingerprint(prompts_dir, None);
    if dir_timestamps_stable(prompts_dir) {
        let r = dir_cache().read().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = r.get(prompts_dir) {
            if cached.fingerprint == fp {
                return cached.loaded.clone();
            }
        }
    }
    let loaded = load_prompts_dir_uncached(prompts_dir, is_global);
    let mut w = dir_cache().write().unwrap_or_else(|e| e.into_inner());
    w.insert(
        prompts_dir.to_path_buf(),
        CachedDirState {
            fingerprint: fp,
            loaded: loaded.clone(),
        },
    );
    loaded
}

/// 主动失效指定配置根目录（如 `~/.jeikcode`）下全局提示词目录的内存缓存。
pub fn invalidate_prompts_cache_for(jeikcode_home: &Path) {
    let prompts_dir = jeikcode_home.join("prompts");
    dir_cache()
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&prompts_dir);
}

fn embedded_default_prompts_dir() -> LoadedPromptsDir {
    let mut contents = HashMap::new();
    contents.insert(
        BUILTIN_SYS_RULES_ID.to_string(),
        DEFAULT_SYSTEM_RULES_MD.to_string(),
    );
    contents.insert(
        BUILTIN_CMD_EXEC_ID.to_string(),
        DEFAULT_COMMAND_EXECUTION_MD.to_string(),
    );
    contents.insert(
        BUILTIN_EXPLORE_ID.to_string(),
        DEFAULT_EXPLORE_STRATEGY_MD.to_string(),
    );
    contents.insert(
        BUILTIN_TOOLCALL_BATCH_ID.to_string(),
        DEFAULT_TOOLCALL_BATCH_MD.to_string(),
    );
    LoadedPromptsDir {
        order: PromptsOrderFile {
            version: 1,
            blocks: builtin_default_order_entries(),
            first_user_query: FirstUserQueryConfig::default(),
        },
        contents,
    }
}

fn load_active_global_prompts() -> LoadedPromptsDir {
    #[cfg(test)]
    if FORCE_EMBEDDED_RULES.with(|flag| flag.get()) {
        return embedded_default_prompts_dir();
    }
    let Some(home) = resolve_global_home_dir() else {
        return embedded_default_prompts_dir();
    };
    load_prompts_dir_cached(&home.join("prompts"), true)
}

fn load_active_workspace_prompts(working_dir: Option<&Path>) -> Option<LoadedPromptsDir> {
    #[cfg(test)]
    if FORCE_EMBEDDED_RULES.with(|flag| flag.get()) {
        return None;
    }
    let dir = working_dir.filter(|p| !p.as_os_str().is_empty())?;
    let ws_prompts = dir.join(".jeikcode").join("prompts");
    if !ws_prompts.is_dir() {
        return None;
    }
    Some(load_prompts_dir_cached(&ws_prompts, false))
}

/// 读取全局配置目录中 `desktop-settings.json` 的 `github_coauthor` 开关（默认开启）。
pub fn read_github_coauthor_enabled_in(home: Option<&Path>) -> bool {
    let Some(home) = home else {
        return true;
    };
    let path = home.join("desktop-settings.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return true;
    };
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| {
            v.get("github_coauthor")
                .and_then(serde_json::Value::as_bool)
        })
        .unwrap_or(true)
}

/// 动态渲染系统内置只读块 `Environment`（`block_1`），无磁盘 `init.yaml` 依赖。
pub fn render_builtin_environment(working_dir: Option<&Path>) -> String {
    let home = {
        #[cfg(test)]
        if FORCE_EMBEDDED_RULES.with(|flag| flag.get()) {
            None
        } else {
            resolve_global_home_dir()
        }
        #[cfg(not(test))]
        {
            resolve_global_home_dir()
        }
    };
    let include_github_coauthor = read_github_coauthor_enabled_in(home.as_deref());
    render_builtin_environment_with_options(working_dir, include_github_coauthor)
}

fn format_data_dir_suffix(user_home: &str, data_dir: &str, is_windows: bool) -> String {
    let default_dot = format!("{}/.jeikcode", user_home.trim_end_matches('/'));
    let normalized_data = data_dir.trim_end_matches('/');
    let is_default_home = if is_windows {
        normalized_data.eq_ignore_ascii_case(&default_dot)
    } else {
        normalized_data == default_dot
    } || normalized_data == "~/.jeikcode";

    let mut parts = Vec::new();
    if is_default_home {
        parts.push("also reachable via `~/.jeikcode/`");
    }
    if is_windows {
        parts.push("shell var: `\"$JEIKCODE_HOME_WIN\"`");
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join("; "))
    }
}

pub fn render_builtin_environment_with_options(
    working_dir: Option<&Path>,
    include_github_coauthor: bool,
) -> String {
    let os_platform = detect_os_platform();
    let (hardware_spec, total_memory_bytes) = detect_hardware_info();
    let command_habit = detect_command_habit();
    let cwd = working_dir
        .filter(|p| !p.as_os_str().is_empty())
        .map(jeikcode_capabilities::pathnorm::to_display)
        .unwrap_or_else(|| {
            std::env::current_dir()
                .map(|p| jeikcode_capabilities::pathnorm::to_display(&p))
                .unwrap_or_else(|_| ".".to_string())
        });
    let user_home = dirs::home_dir()
        .map(|p| jeikcode_capabilities::pathnorm::to_display(&p))
        .unwrap_or_else(|| "~".to_string());
    let jeikcode_data_dir = resolve_global_home_dir()
        .map(|p| jeikcode_capabilities::pathnorm::to_display(&p))
        .unwrap_or_else(|| "~/.jeikcode".to_string());
    let data_dir_suffix =
        format_data_dir_suffix(&user_home, &jeikcode_data_dir, cfg!(target_os = "windows"));
    let github_coauthor_section = if include_github_coauthor {
        format!("\n{BUILTIN_GITHUB_COAUTHOR_SECTION}")
    } else {
        String::new()
    };
    let platform_conventions_section = if cfg!(target_os = "windows") {
        format!("{BUILTIN_WINDOWS_PLATFORM_CONVENTIONS}\n\n")
    } else {
        String::new()
    };
    let low_ram_constraint =
        if total_memory_bytes > 0 && total_memory_bytes < LOW_RAM_THRESHOLD_BYTES {
            BUILTIN_LOW_RAM_CONSTRAINT
        } else {
            ""
        };
    BUILTIN_ENVIRONMENT_TEMPLATE
        .replace("{os_platform}", &os_platform)
        .replace("{hardware_spec}", &hardware_spec)
        .replace("{user_home}", &user_home)
        .replace("{jeikcode_data_dir}", &jeikcode_data_dir)
        .replace("{data_dir_suffix}", &data_dir_suffix)
        .replace("{working_dir}", &cwd)
        .replace("{command_habit}", &command_habit)
        .replace(
            "{platform_conventions_section}",
            &platform_conventions_section,
        )
        .replace("{low_ram_constraint}", low_ram_constraint)
        .replace("{github_coauthor_section}", &github_coauthor_section)
}

fn format_system_block_for_wire(entry: &PromptOrderEntry, raw: &str) -> String {
    if raw.trim().is_empty() {
        return String::new();
    }
    match entry.tag.as_deref() {
        Some(tag) => wrap_with_tag_if_missing(raw, tag),
        None => raw.trim().to_string(),
    }
}

/// 按规范装配运行时 `Role::System` 序列：内置 `Environment` + 全局启用系统块（`order.json` 顺序）+ 工作区启用系统块。
pub fn assemble_system_prompt_blocks(working_dir: Option<&Path>) -> Vec<String> {
    let mut out = vec![render_builtin_environment(working_dir)];
    let global = load_active_global_prompts();
    for entry in &global.order.blocks {
        if !entry.enabled || entry.role != "system" {
            continue;
        }
        if let Some(raw) = global.contents.get(&entry.id) {
            let block = format_system_block_for_wire(entry, raw);
            if !block.trim().is_empty() {
                out.push(block);
            }
        }
    }
    if let Some(ws) = load_active_workspace_prompts(working_dir) {
        for entry in &ws.order.blocks {
            if !entry.enabled || entry.role != "system" {
                continue;
            }
            if let Some(raw) = ws.contents.get(&entry.id) {
                let block = format_system_block_for_wire(entry, raw);
                if !block.trim().is_empty() {
                    out.push(block);
                }
            }
        }
    }
    out
}

/// 解析内置三块（`System Rules` / `Command Execution` / `Explore Strategy`）当前有效内容，供旧式四元组兼容接口复用。
pub fn render_builtin_editable_system_triple() -> (String, String, String) {
    let global = load_active_global_prompts();
    let pick = |id: &str| -> String {
        let Some(entry) = global.order.blocks.iter().find(|b| b.id == id) else {
            return String::new();
        };
        if !entry.enabled {
            return String::new();
        }
        global
            .contents
            .get(id)
            .map(|raw| format_system_block_for_wire(entry, raw))
            .unwrap_or_default()
    };
    (
        pick(BUILTIN_SYS_RULES_ID),
        pick(BUILTIN_CMD_EXEC_ID),
        pick(BUILTIN_EXPLORE_ID),
    )
}

/// 兼容接口：返回当前生效的 `System Rules` 正文。
pub fn render_custom_rules() -> String {
    let global = load_active_global_prompts();
    global
        .contents
        .get(BUILTIN_SYS_RULES_ID)
        .cloned()
        .unwrap_or_else(|| DEFAULT_SYSTEM_RULES_MD.to_string())
}

fn format_user_prompt_block(label: &str, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let escaped = label.replace('"', "'");
    if trimmed.starts_with("<user_prompt") && trimmed.ends_with("</user_prompt>") {
        if let Some(tag_end) = trimmed.find('>') {
            let inner = &trimmed[tag_end + 1..trimmed.len() - "</user_prompt>".len()];
            return format!("<user_prompt name=\"{escaped}\">{inner}</user_prompt>");
        }
    }
    format!("<user_prompt name=\"{escaped}\">\n{trimmed}\n</user_prompt>")
}

/// 解析当前会话生效的自定义 `Role::User` 合成提示词块。
///
/// - 全局内置用户资产（`Toolcall Batch` 等）始终参与注入，工作区自定义用户块不得静默吞掉产品默认；
///   若工作区显式定义了同名块，则以工作区块为准。
/// - 自定义用户块沿用原有作用域语义：工作区有定义则完全覆盖全局，否则回退全局。
pub fn assemble_custom_user_blocks(working_dir: Option<&Path>) -> Vec<String> {
    let global = load_active_global_prompts();
    let ws = load_active_workspace_prompts(working_dir);
    let ws_user_entries: Vec<&PromptOrderEntry> = ws
        .as_ref()
        .map(|w| w.order.blocks.iter().filter(|b| b.role == "user").collect())
        .unwrap_or_default();

    let mut out: Vec<String> = Vec::new();
    let mut emitted: HashSet<String> = HashSet::new();

    // 1) 全局内置用户资产（工作区同名块可显式覆盖）
    for entry in global.order.blocks.iter().filter(|b| b.role == "user") {
        let Some(def) = builtin_def_for(&entry.id, &entry.label) else {
            continue;
        };
        if def.role != "user" || !entry.enabled {
            continue;
        }
        if ws_user_entries
            .iter()
            .any(|w| w.label.eq_ignore_ascii_case(&entry.label))
        {
            continue;
        }
        if let Some(raw) = global.contents.get(&entry.id) {
            let block = format_user_prompt_block(&entry.label, raw);
            if !block.is_empty() {
                emitted.insert(entry.label.to_ascii_lowercase());
                out.push(block);
            }
        }
    }

    // 2) 自定义用户块：工作区有定义则覆盖全局，否则回退全局
    let use_ws_custom = !ws_user_entries.is_empty();
    if let Some(ws) = ws.as_ref().filter(|_| use_ws_custom) {
        for entry in ws
            .order
            .blocks
            .iter()
            .filter(|b| b.role == "user" && b.enabled)
        {
            if !emitted.insert(entry.label.to_ascii_lowercase()) {
                continue;
            }
            if let Some(raw) = ws.contents.get(&entry.id) {
                let block = format_user_prompt_block(&entry.label, raw);
                if !block.is_empty() {
                    out.push(block);
                }
            }
        }
    } else {
        for entry in global
            .order
            .blocks
            .iter()
            .filter(|b| b.role == "user" && b.enabled)
        {
            if builtin_def_for(&entry.id, &entry.label).is_some() {
                continue;
            }
            if !emitted.insert(entry.label.to_ascii_lowercase()) {
                continue;
            }
            if let Some(raw) = global.contents.get(&entry.id) {
                let block = format_user_prompt_block(&entry.label, raw);
                if !block.is_empty() {
                    out.push(block);
                }
            }
        }
    }

    out
}

/// 解析当前生效的 `First User Query` 模板（工作区配置优先于全局配置）。
pub fn resolve_first_user_query(working_dir: Option<&Path>) -> FirstUserQueryConfig {
    if let Some(ws) = load_active_workspace_prompts(working_dir) {
        let fq = &ws.order.first_user_query;
        if !fq.prefix.is_empty() || !fq.suffix.is_empty() {
            return fq.clone();
        }
    }
    load_active_global_prompts().order.first_user_query
}

/// 在前导 `frozen_prefix` 注入/热更新用户自定义的 `<user_prompt ...>` 合成块。
pub struct CustomUserPromptsHook {
    working_dir: PathBuf,
}

impl CustomUserPromptsHook {
    pub fn new(working_dir: impl Into<PathBuf>) -> Self {
        Self {
            working_dir: working_dir.into(),
        }
    }

    fn reconcile(&self, convo: &mut Conversation) {
        let blocks = assemble_custom_user_blocks(Some(&self.working_dir));
        convo.reconcile_custom_user_prompts(&blocks);
    }
}

#[async_trait]
impl LifecycleHooks for CustomUserPromptsHook {
    async fn session_start(&self, convo: &mut Conversation, _resumed: bool) {
        self.reconcile(convo);
    }

    async fn turn_start(&self, convo: &mut Conversation) {
        self.reconcile(convo);
    }
}

/// 仅对会话中第一条真实用户提问应用 `First User Query` 自定义前后缀（在 `UserWrapHook` 之后、`<system-reminder>` 之前）。
pub struct FirstUserQueryHook {
    working_dir: PathBuf,
    first_query_consumed: Arc<AtomicBool>,
}

impl FirstUserQueryHook {
    pub fn new(working_dir: impl Into<PathBuf>) -> Self {
        Self {
            working_dir: working_dir.into(),
            first_query_consumed: Arc::new(AtomicBool::new(false)),
        }
    }
}

#[async_trait]
impl LifecycleHooks for FirstUserQueryHook {
    async fn session_start(&self, convo: &mut Conversation, _resumed: bool) {
        let already_has_real_user = convo
            .messages
            .iter()
            .any(|m| m.role == Role::User && !m.synthetic);
        self.first_query_consumed
            .store(already_has_real_user, Ordering::Release);
    }

    async fn user_prompt_submit(&self, text: &mut String) -> Result<(), String> {
        if self
            .first_query_consumed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Ok(());
        }
        let fq = resolve_first_user_query(Some(&self.working_dir));
        if fq.prefix.is_empty() && fq.suffix.is_empty() {
            return Ok(());
        }
        let mut combined = String::with_capacity(fq.prefix.len() + text.len() + fq.suffix.len());
        combined.push_str(&fq.prefix);
        combined.push_str(text);
        combined.push_str(&fq.suffix);
        *text = combined;
        Ok(())
    }
}

/// 仅剥离**未经过用户修改**的默认预览 `<system-reminder>...</system-reminder>` 后缀，
/// 避免把前端默认展示用预览块冗余写入 `order.json`；若用户在 `<system-reminder>`
/// 块内或空隙中加入/修改了任意内容，则原样保留，由运行时 `StatusReminderHook` 原地渲染占位符。
fn strip_preview_reminder_suffix(text: &str) -> String {
    let trimmed = text.trim_end();
    if let Some(start) = trimmed.rfind("<system-reminder>") {
        let rest = &trimmed[start..];
        if let Some(rel_end) = rest.find("</system-reminder>") {
            let candidate = &rest[..rel_end + "</system-reminder>".len()];
            let after = trimmed[start + rel_end + "</system-reminder>".len()..].trim();
            if after.is_empty() && candidate.trim() == DEFAULT_SYSTEM_REMINDER_PREVIEW.trim() {
                return trimmed[..start]
                    .trim_end_matches(|c| c == '\n' || c == '\r' || c == ' ' || c == '\t')
                    .to_string();
            }
        }
    }
    text.trim_end_matches(|c| c == '\r').to_string()
}

fn has_runtime_reminder_block(text: &str) -> bool {
    text.contains("<system-reminder>")
        && (text.contains("{{current_date}}") || text.contains("{{current_session_id}}"))
}

fn compose_first_user_query_content(fq: &FirstUserQueryConfig) -> String {
    let body = if fq.prefix.is_empty() && fq.suffix.is_empty() {
        "{{user_input_wrap}}".to_string()
    } else {
        format!("{}{{{{user_input_wrap}}}}{}", fq.prefix, fq.suffix)
    };
    if has_runtime_reminder_block(&fq.prefix) || has_runtime_reminder_block(&fq.suffix) {
        body
    } else {
        format!("{body}\n\n{DEFAULT_SYSTEM_REMINDER_PREVIEW}")
    }
}

fn display_prompt_file_path(scope: &str, working_dir: Option<&Path>, file_name: &str) -> String {
    if scope == "global" {
        format!("~/.jeikcode/prompts/{file_name}")
    } else {
        let base = working_dir
            .map(jeikcode_capabilities::pathnorm::to_display)
            .unwrap_or_else(|| ".".to_string());
        format!("{base}/.jeikcode/prompts/{file_name}")
    }
}

fn resolve_scope_user_wrap_file(
    scope: &str,
    home: &Path,
    working_dir: Option<&Path>,
) -> (PathBuf, String) {
    if scope == "global" {
        let pref = jeikcode_config::util::preferences_dir_in(home).join("user-wrap.md");
        jeikcode_config::util::migrate_legacy_file(&home.join("user-wrap.md"), &pref);
        (pref, "~/.jeikcode/preferences/user-wrap.md".to_string())
    } else {
        let wd = working_dir.unwrap_or_else(|| Path::new("."));
        let pref = jeikcode_config::util::project_preferences_dir(wd).join("user-wrap.md");
        jeikcode_config::util::migrate_legacy_file(
            &wd.join(".jeikcode").join("user-wrap.md"),
            &pref,
        );
        if pref.is_file() {
            let display = format!(
                "{}/.jeikcode/preferences/user-wrap.md",
                jeikcode_capabilities::pathnorm::to_display(wd)
            );
            return (pref, display);
        }
        let root_fallback = wd.join("user-wrap.md");
        if root_fallback.is_file() {
            let display = format!(
                "{}/user-wrap.md",
                jeikcode_capabilities::pathnorm::to_display(wd)
            );
            return (root_fallback, display);
        }
        let display = format!(
            "{}/.jeikcode/preferences/user-wrap.md",
            jeikcode_capabilities::pathnorm::to_display(wd)
        );
        (pref, display)
    }
}

fn build_locked_environment_dto(home: &Path, working_dir: Option<&Path>) -> PromptBlockDto {
    let include_coauthor = read_github_coauthor_enabled_in(Some(home));
    PromptBlockDto {
        id: "sys-1".to_string(),
        label: "Environment".to_string(),
        tag: Some("environment".to_string()),
        role: "system".to_string(),
        kind: "core_locked".to_string(),
        source: "builtin".to_string(),
        file_path: None,
        readonly: true,
        deletable: false,
        resettable: None,
        enabled: true,
        content: render_builtin_environment_with_options(working_dir, include_coauthor),
        default_content: None,
    }
}

fn to_block_dto(
    entry: &PromptOrderEntry,
    content: String,
    scope: &str,
    working_dir: Option<&Path>,
) -> PromptBlockDto {
    let default_content = (scope == "global")
        .then(|| builtin_default_content_for(&entry.id, &entry.label))
        .flatten()
        .map(ToOwned::to_owned);
    let is_core = default_content.is_some();
    PromptBlockDto {
        id: entry.id.clone(),
        label: entry.label.clone(),
        tag: entry.tag.clone(),
        role: entry.role.clone(),
        kind: if is_core { "core_editable" } else { "custom" }.to_string(),
        source: if is_core { "builtin" } else { scope }.to_string(),
        file_path: Some(display_prompt_file_path(
            scope,
            working_dir,
            &format!("{}.md", entry.label),
        )),
        readonly: false,
        deletable: !is_core,
        resettable: if is_core { Some(true) } else { None },
        enabled: entry.enabled,
        content,
        default_content,
    }
}

/// 读取 WebUI Settings V2 的 `/api/prompts/config` 状态（支持 `?defaults=1` 不改盘返回出厂默认）。
pub fn load_prompts_config_for_api(
    scope: &str,
    working_dir: Option<&Path>,
    defaults: bool,
) -> Result<PromptsConfigResponse, String> {
    let home = resolve_global_home_dir_for_api();
    load_prompts_config_in(&home, scope, working_dir, defaults)
}

pub fn load_prompts_config_in(
    home: &Path,
    scope: &str,
    working_dir: Option<&Path>,
    defaults: bool,
) -> Result<PromptsConfigResponse, String> {
    let scope_norm = if scope == "workspace" {
        "workspace"
    } else {
        "global"
    };
    if scope_norm == "workspace" && working_dir.is_none() {
        return Err("working_dir is required when scope='workspace'".to_string());
    }
    let prompts_dir = if scope_norm == "global" {
        home.join("prompts")
    } else {
        working_dir.unwrap().join(".jeikcode").join("prompts")
    };
    let (wrap_path, wrap_display) = resolve_scope_user_wrap_file(scope_norm, home, working_dir);
    let wrap_content = if defaults {
        "{{input}}".to_string()
    } else {
        std::fs::read_to_string(&wrap_path)
            .map(|s| strip_utf8_bom(&s).to_string())
            .unwrap_or_else(|_| "{{input}}".to_string())
    };
    let loaded = if defaults {
        if scope_norm == "global" {
            embedded_default_prompts_dir()
        } else {
            LoadedPromptsDir::default_empty()
        }
    } else {
        load_prompts_dir_cached(&prompts_dir, scope_norm == "global")
    };
    let stamp = compute_prompts_stamp_in(home, scope_norm, working_dir);

    let mut system_blocks = Vec::new();
    if scope_norm == "global" {
        system_blocks.push(build_locked_environment_dto(home, working_dir));
    }
    let mut user_blocks = Vec::new();
    for entry in &loaded.order.blocks {
        let body = loaded.contents.get(&entry.id).cloned().unwrap_or_default();
        let dto = to_block_dto(entry, body, scope_norm, working_dir);
        if entry.role == "user" {
            user_blocks.push(dto);
        } else {
            system_blocks.push(dto);
        }
    }

    let fq = FirstUserQueryConfig {
        prefix: loaded.order.first_user_query.prefix.clone(),
        suffix: strip_preview_reminder_suffix(&loaded.order.first_user_query.suffix),
        content: None,
    };
    Ok(PromptsConfigResponse {
        scope: scope_norm.to_string(),
        working_dir: (scope_norm == "workspace")
            .then(|| working_dir.map(jeikcode_capabilities::pathnorm::to_display))
            .flatten(),
        stamp,
        system_blocks,
        user_input_wrap: UserInputWrapDto {
            file_path: wrap_display,
            source: scope_norm.to_string(),
            content: wrap_content,
        },
        user_blocks,
        first_user_query: FirstUserQueryDto {
            file_path: String::new(),
            source: scope_norm.to_string(),
            content: compose_first_user_query_content(&fq),
            prefix: fq.prefix,
            suffix: fq.suffix,
            system_reminder_preview: DEFAULT_SYSTEM_REMINDER_PREVIEW.to_string(),
        },
    })
}

impl LoadedPromptsDir {
    fn default_empty() -> Self {
        Self {
            order: PromptsOrderFile::default(),
            contents: HashMap::new(),
        }
    }
}

/// 原子写提示词配置到对应作用域目录，并返回最新结构化状态与新版指纹。
pub fn save_prompts_config_for_api(
    req: SavePromptsConfigRequest,
) -> Result<PromptsConfigResponse, String> {
    let home = resolve_global_home_dir_for_api();
    save_prompts_config_in(&home, req)
}

pub fn save_prompts_config_in(
    home: &Path,
    req: SavePromptsConfigRequest,
) -> Result<PromptsConfigResponse, String> {
    let scope_norm = if req.scope == "workspace" {
        "workspace"
    } else {
        "global"
    };
    let working_dir_pb = req
        .working_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    if scope_norm == "workspace" && working_dir_pb.is_none() {
        return Err("working_dir is required when scope='workspace'".to_string());
    }
    let prompts_dir = if scope_norm == "global" {
        home.join("prompts")
    } else {
        working_dir_pb
            .as_ref()
            .unwrap()
            .join(".jeikcode")
            .join("prompts")
    };
    migrate_legacy_prompts_dir(&prompts_dir);
    std::fs::create_dir_all(&prompts_dir).map_err(|e| {
        format!(
            "Failed to create prompts dir {}: {e}",
            prompts_dir.display()
        )
    })?;

    let mut seen_labels: HashSet<String> = HashSet::new();
    let mut order_entries: Vec<PromptOrderEntry> = Vec::new();
    let mut target_files: BTreeSet<String> = BTreeSet::new();
    let mut pending_writes: Vec<(String, String)> = Vec::new();

    for b in req
        .system_blocks
        .iter()
        .filter(|b| b.kind != "core_locked" && b.id != "sys-1")
        .chain(
            req.user_blocks
                .iter()
                .filter(|b| b.kind != "runtime_readonly"),
        )
    {
        let label = validate_prompt_name(&b.label)?;
        let lower = label.to_ascii_lowercase();
        if !seen_labels.insert(lower) {
            return Err(format!("Duplicate prompt block name: '{label}'"));
        }
        let filename = format!("{label}.md");
        let builtin_def = if scope_norm == "global" {
            builtin_def_for(&b.id, &label)
        } else {
            None
        };
        let is_core = builtin_def.is_some();
        // 内置资产的角色由定义表裁决，旧客户端把用户区资产传成 system 也会被纠正。
        let role = match builtin_def {
            Some(def) => def.role,
            None if b.role == "user" => "user",
            None => "system",
        };
        order_entries.push(PromptOrderEntry {
            id: b.id.clone(),
            label,
            role: role.to_string(),
            kind: if is_core { "core_editable" } else { "custom" }.to_string(),
            tag: if role == "user" {
                None
            } else {
                b.tag
                    .clone()
                    .or_else(|| builtin_tag_for(&b.id).map(ToOwned::to_owned))
            },
            enabled: b.enabled,
        });
        target_files.insert(filename.clone());
        pending_writes.push((filename, b.content.clone()));
    }

    // 先写入新文件（若仅大小写变更则在 NTFS 上先改写名再写新文件名），避免写盘失败造成丢文件。
    let target_files_lower: HashSet<String> = target_files
        .iter()
        .map(|f| f.to_ascii_lowercase())
        .collect();
    if let Ok(rd) = std::fs::read_dir(&prompts_dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if !p.is_file() || p.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            if let Some(fname) = p.file_name().and_then(|n| n.to_str()) {
                if is_human_doc_file_name(fname) {
                    continue;
                }
                if !target_files.contains(fname)
                    && target_files_lower.contains(&fname.to_ascii_lowercase())
                {
                    // Case-only rename on case-insensitive FS: remove old directory entry casing after rename-temp
                    let tmp = prompts_dir.join(format!(".renaming_{fname}.tmp"));
                    let _ = std::fs::rename(&p, &tmp);
                    let _ = std::fs::remove_file(&tmp);
                }
            }
        }
    }

    for (filename, content) in pending_writes {
        let dest = prompts_dir.join(filename);
        let body = if content.ends_with('\n') || content.is_empty() {
            content
        } else {
            format!("{content}\n")
        };
        std::fs::write(&dest, body)
            .map_err(|e| format!("Failed to write {}: {e}", dest.display()))?;
    }

    // 所有新文件安全落盘后再清理被删除或重命名的旧 `.md` 文件（不触及 `root_docs_*` 引导文档与 `.legacy/`）
    if let Ok(rd) = std::fs::read_dir(&prompts_dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if !p.is_file() || p.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            if let Some(fname) = p.file_name().and_then(|n| n.to_str()) {
                if is_human_doc_file_name(fname) {
                    continue;
                }
                if !target_files.contains(fname) {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
    }

    let first_user_query = if let Some(fq) = &req.first_user_query {
        let cleaned_prefix = strip_preview_reminder_suffix(&fq.prefix);
        let cleaned_suffix = strip_preview_reminder_suffix(&fq.suffix);
        let (prefix, suffix) = if cleaned_prefix.is_empty() && cleaned_suffix.is_empty() {
            if let Some(full) = fq.content.as_deref() {
                let without_preview = strip_preview_reminder_suffix(full);
                if let Some((p, s)) = without_preview.split_once("{{user_input_wrap}}") {
                    (p.to_string(), s.trim_end().to_string())
                } else {
                    (cleaned_prefix, cleaned_suffix)
                }
            } else {
                (String::new(), String::new())
            }
        } else {
            (cleaned_prefix, cleaned_suffix.trim_end().to_string())
        };
        FirstUserQueryConfig {
            prefix,
            suffix,
            content: None,
        }
    } else {
        FirstUserQueryConfig::default()
    };

    let order_file = PromptsOrderFile {
        version: 1,
        blocks: order_entries,
        first_user_query,
    };
    let order_json = serde_json::to_string_pretty(&order_file)
        .map_err(|e| format!("Failed to serialize order.json: {e}"))?;
    std::fs::write(prompts_dir.join("order.json"), format!("{order_json}\n"))
        .map_err(|e| format!("Failed to write order.json: {e}"))?;

    if let Some(wrap_in) = &req.user_input_wrap {
        let (wrap_path, _) =
            resolve_scope_user_wrap_file(scope_norm, home, working_dir_pb.as_deref());
        let is_default_ws = scope_norm == "workspace" && wrap_in.content.trim() == "{{input}}";
        if is_default_ws {
            // 若工作区已将包裹模板还原为默认值 `{{input}}`，清理私有覆盖文件以恢复继承全局模板
            if let Some(wd) = working_dir_pb.as_deref() {
                let pref = jeikcode_config::util::project_preferences_dir(wd).join("user-wrap.md");
                if pref.is_file() {
                    let _ = std::fs::remove_file(&pref);
                }
            }
        } else {
            if let Some(parent) = wrap_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(&wrap_path, &wrap_in.content)
                .map_err(|e| format!("Failed to write {}: {e}", wrap_path.display()))?;
        }
    }

    dir_cache()
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&prompts_dir);

    load_prompts_config_in(home, scope_norm, working_dir_pb.as_deref(), false)
}

/// 计算当前提示词作用域（含 `order.json`、全部 `.md` 与 `preferences/user-wrap.md`）的轻量合成指纹。
pub fn compute_prompts_stamp_for_api(scope: &str, working_dir: Option<&Path>) -> String {
    let home = resolve_global_home_dir_for_api();
    compute_prompts_stamp_in(&home, scope, working_dir)
}

pub fn compute_prompts_stamp_in(home: &Path, scope: &str, working_dir: Option<&Path>) -> String {
    let scope_norm = if scope == "workspace" {
        "workspace"
    } else {
        "global"
    };
    let prompts_dir = if scope_norm == "global" {
        home.join("prompts")
    } else {
        working_dir
            .unwrap_or_else(|| Path::new("."))
            .join(".jeikcode")
            .join("prompts")
    };
    let (wrap_path, _) = resolve_scope_user_wrap_file(scope_norm, home, working_dir);
    let fp = dir_fingerprint(&prompts_dir, Some(&wrap_path));
    format!("{fp:016x}")
}

/// Dynamically detect operating system, kernel/distro version, and architecture.
pub fn detect_os_platform() -> String {
    static CACHED: OnceLock<String> = OnceLock::new();
    CACHED
        .get_or_init(|| {
            #[cfg(target_os = "windows")]
            {
                detect_windows_platform()
            }
            #[cfg(target_os = "linux")]
            {
                detect_linux_platform()
            }
            #[cfg(target_os = "macos")]
            {
                detect_macos_platform()
            }
            #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
            {
                format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH)
            }
        })
        .clone()
}

#[cfg(target_os = "windows")]
fn detect_windows_platform() -> String {
    let raw_arch =
        std::env::var("PROCESSOR_ARCHITECTURE").unwrap_or_else(|_| match std::env::consts::ARCH {
            "x86_64" => "AMD64".to_string(),
            "aarch64" => "ARM64".to_string(),
            other => other.to_string(),
        });

    let arch = match raw_arch.to_ascii_uppercase().as_str() {
        "AMD64" => "x64, AMD64".to_string(),
        "ARM64" => "ARM64".to_string(),
        "X86" => "x86, 32-bit".to_string(),
        _ => raw_arch,
    };

    let mut product_name = None;
    let mut current_build: Option<u32> = None;

    let mut reg = std::process::Command::new("reg");
    reg.args([
        "query",
        r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion",
    ]);
    jeikcode_capabilities::process_utils::suppress_console_window_sync(&mut reg);
    if let Ok(output) = reg.output() {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("ProductName") {
                    if let Some(val) = trimmed.split("REG_SZ").nth(1) {
                        let p = val.trim();
                        if !p.is_empty() {
                            product_name = Some(p.to_string());
                        }
                    }
                } else if trimmed.starts_with("CurrentBuild") {
                    if let Some(val) = trimmed.split("REG_SZ").nth(1) {
                        if let Ok(b) = val.trim().parse::<u32>() {
                            current_build = Some(b);
                        }
                    }
                }
            }
        }
    }

    let os_name = match (product_name, current_build) {
        (Some(prod), Some(build)) if build >= 22000 => {
            if prod.contains("Windows 10") {
                prod.replace("Windows 10", "Windows 11")
            } else if !prod.contains("Windows 11") {
                format!("Windows 11 ({prod})")
            } else {
                prod
            }
        }
        (Some(prod), _) => prod,
        (None, Some(build)) if build >= 22000 => "Windows 11".to_string(),
        (None, Some(_)) => "Windows 10".to_string(),
        (None, None) => "Windows".to_string(),
    };

    format!("{os_name} ({arch})")
}

#[cfg(target_os = "linux")]
fn detect_linux_platform() -> String {
    let arch = std::env::consts::ARCH;

    for path in ["/etc/os-release", "/usr/lib/os-release"] {
        if let Ok(content) = std::fs::read_to_string(path) {
            let mut pretty_name = None;
            let mut name = None;
            let mut version_id = None;
            for line in content.lines() {
                let trimmed = line.trim();
                if let Some(val) = trimmed.strip_prefix("PRETTY_NAME=") {
                    pretty_name = Some(val.trim_matches('"').trim_matches('\'').to_string());
                } else if let Some(val) = trimmed.strip_prefix("NAME=") {
                    name = Some(val.trim_matches('"').trim_matches('\'').to_string());
                } else if let Some(val) = trimmed.strip_prefix("VERSION_ID=") {
                    version_id = Some(val.trim_matches('"').trim_matches('\'').to_string());
                }
            }

            if let Some(pretty) = pretty_name {
                if !pretty.is_empty() {
                    return format!("{pretty} ({arch})");
                }
            }
            if let (Some(n), Some(v)) = (name, version_id) {
                if !n.is_empty() && !v.is_empty() {
                    return format!("{n} {v} ({arch})");
                }
            }
        }
    }

    format!("Linux ({arch})")
}

#[cfg(target_os = "macos")]
fn detect_macos_platform() -> String {
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    };
    let mut cmd = std::process::Command::new("sw_vers");
    cmd.arg("-productVersion");
    if let Ok(output) = cmd.output() {
        if output.status.success() {
            let ver = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !ver.is_empty() {
                return format!("macOS {ver} ({arch})");
            }
        }
    }
    format!("macOS ({arch})")
}

/// 动态检测宿主机 CPU 核数与总物理内存容量（进程级缓存，确保提示词前缀字节稳定）。
pub fn detect_hardware_spec() -> String {
    detect_hardware_info().0
}

fn detect_hardware_info() -> (String, u64) {
    static CACHED: OnceLock<(String, u64)> = OnceLock::new();
    CACHED
        .get_or_init(|| {
            let cpu_cores = std::thread::available_parallelism()
                .map(std::num::NonZeroUsize::get)
                .ok();
            let mut sys = sysinfo::System::new();
            sys.refresh_memory();
            let total_memory_bytes = sys.total_memory();
            (
                format_hardware_spec(cpu_cores, total_memory_bytes),
                total_memory_bytes,
            )
        })
        .clone()
}

fn format_hardware_spec(cpu_cores: Option<usize>, total_memory_bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * 1024 * 1024;

    let cpu_part = match cpu_cores {
        Some(1) => "1 core CPU".to_string(),
        Some(n) => format!("{n} cores CPU"),
        None => "unknown CPU".to_string(),
    };

    let mem_part = if total_memory_bytes >= GIB {
        let gb = total_memory_bytes as f64 / GIB as f64;
        if (gb - gb.round()).abs() < 0.05 {
            format!("{} GB RAM", gb.round() as u64)
        } else {
            format!("{gb:.1} GB RAM")
        }
    } else if total_memory_bytes > 0 {
        format!("{} MB RAM", (total_memory_bytes / MIB).max(1))
    } else {
        "unknown RAM".to_string()
    };

    format!("{cpu_part}, {mem_part}")
}

/// Dynamically determine command habit based on host OS.
pub fn detect_command_habit() -> String {
    #[cfg(target_os = "windows")]
    {
        "Prefer forward slashes \"/\" in built-in tools and Git Bash; use native syntax when a Windows CLI requires it"
            .to_string()
    }
    #[cfg(not(target_os = "windows"))]
    {
        "Use forward slashes \"/\"".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_markdown_prompt_seeds_are_non_empty_and_well_tagged() {
        assert_eq!(
            PROMPT_SEEDS.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            vec![
                "System Rules.md",
                "Command Execution.md",
                "Explore Strategy.md",
                "Toolcall Batch.md",
            ]
        );
        for (name, body) in PROMPT_SEEDS {
            assert!(!body.trim().is_empty(), "{name} must not be empty");
        }
        assert!(DEFAULT_SYSTEM_RULES_MD.trim().starts_with("<system_rules>"));
        assert!(DEFAULT_SYSTEM_RULES_MD.trim().ends_with("</system_rules>"));
        assert!(DEFAULT_COMMAND_EXECUTION_MD
            .trim()
            .starts_with("<command_execution>"));
        assert!(DEFAULT_EXPLORE_STRATEGY_MD
            .trim()
            .starts_with("<explore_strategy>"));
        // 用户区资产由运行时自动包裹 `<user_prompt>`，正文不得自带外壳以免双重包裹。
        assert!(!DEFAULT_TOOLCALL_BATCH_MD.contains("<user_prompt"));
    }

    #[test]
    #[serial_test::serial(jeikcode_home)]
    fn builtin_toolcall_batch_is_seeded_injected_and_resettable() {
        let home = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        invalidate_cache_for_test();

        seed_prompts_into(&home.path().join("prompts"));
        let seeded = home.path().join("prompts/Toolcall Batch.md");
        assert_eq!(
            std::fs::read_to_string(&seeded).unwrap(),
            DEFAULT_TOOLCALL_BATCH_MD
        );

        let cfg = load_prompts_config_in(home.path(), "global", None, false).unwrap();
        let block = cfg
            .user_blocks
            .iter()
            .find(|b| b.label == BUILTIN_TOOLCALL_BATCH_LABEL)
            .expect("builtin Toolcall Batch block should exist");
        assert_eq!(block.id, BUILTIN_TOOLCALL_BATCH_ID);
        assert_eq!(block.role, "user");
        assert_eq!(block.kind, "core_editable");
        assert_eq!(block.source, "builtin");
        assert!(!block.deletable);
        assert_eq!(block.resettable, Some(true));
        assert_eq!(
            block.default_content.as_deref(),
            Some(DEFAULT_TOOLCALL_BATCH_MD)
        );
        assert!(block.enabled);

        // 默认注入位置：首条真实用户消息之前（合成 user 块序列的第一项）。
        let injected = assemble_custom_user_blocks(None);
        assert!(injected
            .first()
            .is_some_and(|b| b.starts_with("<user_prompt name=\"Toolcall Batch\">")));

        // 老用户升级路径：旧 order.json 缺少该内置块时，加载期自动补齐并回落到内置正文。
        std::fs::write(
            home.path().join("prompts/order.json"),
            r#"{
  "version": 1,
  "blocks": [
    { "id": "sys-2", "label": "System Rules", "role": "system", "kind": "core_editable", "tag": "system_rules", "enabled": true },
    { "id": "sys-3", "label": "Command Execution", "role": "system", "kind": "core_editable", "tag": "command_execution", "enabled": true },
    { "id": "sys-4", "label": "Explore Strategy", "role": "system", "kind": "core_editable", "tag": "explore_strategy", "enabled": true }
  ],
  "first_user_query": { "prefix": "", "suffix": "" }
}
"#,
        )
        .unwrap();
        std::fs::remove_file(&seeded).unwrap();
        invalidate_cache_for_test();
        let legacy_cfg = load_prompts_config_in(home.path(), "global", None, false).unwrap();
        let legacy_block = legacy_cfg
            .user_blocks
            .iter()
            .find(|b| b.label == BUILTIN_TOOLCALL_BATCH_LABEL)
            .expect("legacy order.json should be back-filled with the builtin user block");
        assert_eq!(legacy_block.role, "user");
        assert_eq!(
            legacy_block.content.trim(),
            DEFAULT_TOOLCALL_BATCH_MD.trim(),
            "missing .md must fall back to bundled content"
        );

        // 编辑/禁用持久化后，仍保留内置可重置语义，且禁用后不再注入。
        let mut edited = legacy_cfg.user_blocks.clone();
        let target = edited
            .iter_mut()
            .find(|b| b.label == BUILTIN_TOOLCALL_BATCH_LABEL)
            .unwrap();
        target.content = "Custom batching note".to_string();
        target.enabled = false;
        save_prompts_config_in(
            home.path(),
            SavePromptsConfigRequest {
                scope: "global".to_string(),
                working_dir: None,
                system_blocks: legacy_cfg.system_blocks,
                user_input_wrap: None,
                user_blocks: edited,
                first_user_query: None,
            },
        )
        .unwrap();
        let reloaded = load_prompts_config_in(home.path(), "global", None, false).unwrap();
        let reloaded_block = reloaded
            .user_blocks
            .iter()
            .find(|b| b.label == BUILTIN_TOOLCALL_BATCH_LABEL)
            .unwrap();
        assert_eq!(reloaded_block.content.trim(), "Custom batching note");
        assert!(!reloaded_block.enabled);
        assert_eq!(
            reloaded_block.default_content.as_deref(),
            Some(DEFAULT_TOOLCALL_BATCH_MD)
        );

        // 全局“恢复默认”（defaults=1）必须回到随包内置正文，而非空模板。
        let defaults = load_prompts_config_in(home.path(), "global", None, true).unwrap();
        let default_block = defaults
            .user_blocks
            .iter()
            .find(|b| b.label == BUILTIN_TOOLCALL_BATCH_LABEL)
            .expect("defaults=1 must include the builtin Toolcall Batch block");
        assert_eq!(default_block.content, DEFAULT_TOOLCALL_BATCH_MD);
        assert_eq!(
            default_block.default_content.as_deref(),
            Some(DEFAULT_TOOLCALL_BATCH_MD)
        );
        assert!(default_block.enabled);
        assert!(!assemble_custom_user_blocks(None)
            .iter()
            .any(|b| b.contains("Custom batching note")));

        invalidate_cache_for_test();
    }

    #[test]
    fn builtin_environment_has_no_git_branch_and_no_disk_file() {
        let env = render_builtin_environment(Some(Path::new("E:/code/jeikcode")));
        assert!(env.starts_with("<environment>"));
        assert!(env.ends_with("</environment>"));
        assert!(env.contains("Identity: JeikCode AI coding Agent"));
        assert!(env.contains("project_instructions >> memory > user_preferences > system_rules"));
        assert!(env.contains(
            "opinions on others' work, requests, code review, coding standards, or PR review"
        ));
        assert!(env.contains("jeikcode_config"));
        assert!(env.contains("SQLite"));
        assert!(!env.contains("topic=\"session\""));
        assert!(env.contains("- Hardware: "));
        assert!(env.contains("Project working directory: `E:/code/jeikcode` ("));
        assert!(env.contains(".jeikcode_store/"));
        assert!(env.contains("manually uploaded by the user"));
        assert!(!env.contains("locate executables with"));
        assert!(!env.contains("Git branch:"));
    }

    #[test]
    fn format_data_dir_suffix_omits_default_alias_when_redirected() {
        assert_eq!(
            format_data_dir_suffix("C:/Users/Alice", "D:/jeikcode-smoke-home", true),
            " (shell var: `\"$JEIKCODE_HOME_WIN\"`)"
        );
        assert_eq!(
            format_data_dir_suffix("C:/Users/Alice", "C:/Users/Alice/.jeikcode", true),
            " (also reachable via `~/.jeikcode/`; shell var: `\"$JEIKCODE_HOME_WIN\"`)"
        );
        assert_eq!(
            format_data_dir_suffix("/home/alice", "/tmp/custom-home", false),
            ""
        );
        assert_eq!(
            format_data_dir_suffix("/home/alice", "/home/alice/.jeikcode", false),
            " (also reachable via `~/.jeikcode/`)"
        );
    }

    #[test]
    fn hardware_spec_formats_gb_and_mb_units() {
        const GIB: u64 = 1024 * 1024 * 1024;
        const MIB: u64 = 1024 * 1024;
        assert_eq!(
            format_hardware_spec(Some(16), 32 * GIB),
            "16 cores CPU, 32 GB RAM"
        );
        assert_eq!(
            format_hardware_spec(Some(1), 512 * MIB),
            "1 core CPU, 512 MB RAM"
        );
        assert_eq!(
            format_hardware_spec(Some(8), 15 * GIB + 800 * MIB),
            "8 cores CPU, 15.8 GB RAM"
        );
    }

    #[test]
    fn validate_and_sanitize_prompt_names() {
        assert_eq!(validate_prompt_name("My Rule").unwrap(), "My Rule");
        assert!(validate_prompt_name("").is_err());
        assert!(validate_prompt_name("..").is_err());
        for bad in ["a/b", "a\\b", "a:b", "a*b", "a?b", "a\"b", "a<b>c", "a|b"] {
            assert!(validate_prompt_name(bad).is_err(), "{bad} must be rejected");
        }
        assert_eq!(
            sanitize_prompt_name_for_migration("bad:name/v1", "fallback"),
            "bad-name-v1"
        );
    }

    #[test]
    fn legacy_init_and_rules_yaml_migrate_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let prompts = dir.path().join("prompts");
        std::fs::create_dir_all(&prompts).unwrap();
        std::fs::write(prompts.join("init.yaml"), "version: \"2.2.0\"\n").unwrap();
        std::fs::write(
            prompts.join("rules.yaml"),
            "version: \"2.1.0\"\nraw: |-\n  ## Custom Rule\n  - migrated item\n",
        )
        .unwrap();

        migrate_legacy_prompts_dir(&prompts);
        assert!(!prompts.join("init.yaml").exists());
        assert!(!prompts.join("rules.yaml").exists());
        assert!(prompts.join(".legacy/init.yaml.bak").is_file());
        assert!(prompts.join(".legacy/rules.yaml.bak").is_file());

        let sys_md = std::fs::read_to_string(prompts.join("System Rules.md")).unwrap();
        assert!(sys_md.contains("<system_rules>"));
        assert!(sys_md.contains("migrated item"));
    }

    #[test]
    #[serial_test::serial(jeikcode_home)]
    fn seed_order_json_and_md_hot_reload_and_custom_user_fallback() {
        let home = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        invalidate_cache_for_test();

        seed_prompts_into(&home.path().join("prompts"));
        assert!(home.path().join("prompts/order.json").is_file());
        assert!(home.path().join("prompts/System Rules.md").is_file());
        assert!(!home.path().join("prompts/init.yaml").exists());

        // 1. 测试通过 API 保存全局自定义 User block + 调整系统顺序
        let mut cfg = load_prompts_config_in(home.path(), "global", None, false).unwrap();
        assert!(cfg.system_blocks[0].file_path.is_none());
        assert_eq!(cfg.system_blocks[0].label, "Environment");
        cfg.user_blocks.push(PromptBlockDto {
            id: "user-g-1".to_string(),
            label: "Global Note".to_string(),
            tag: None,
            role: "user".to_string(),
            kind: "custom".to_string(),
            source: "global".to_string(),
            file_path: None,
            readonly: false,
            deletable: true,
            resettable: None,
            enabled: true,
            content: "Global custom note".to_string(),
            default_content: None,
        });
        save_prompts_config_in(
            home.path(),
            SavePromptsConfigRequest {
                scope: "global".to_string(),
                working_dir: None,
                system_blocks: cfg.system_blocks,
                user_input_wrap: Some(SaveUserInputWrapInput {
                    content: "Wrap: {{input}}".to_string(),
                }),
                user_blocks: cfg.user_blocks,
                first_user_query: Some(SaveFirstUserQueryInput {
                    content: Some("HEADER\n{{user_input_wrap}}\nFOOTER".to_string()),
                    prefix: "HEADER\n".to_string(),
                    suffix: "\nFOOTER".to_string(),
                }),
            },
        )
        .unwrap();

        assert!(home.path().join("prompts/Global Note.md").is_file());
        assert_eq!(
            std::fs::read_to_string(home.path().join("preferences/user-wrap.md")).unwrap(),
            "Wrap: {{input}}"
        );
        let fq = resolve_first_user_query(Some(ws.path()));
        assert_eq!(fq.prefix, "HEADER\n");
        assert_eq!(fq.suffix, "\nFOOTER");

        let user_blocks = assemble_custom_user_blocks(Some(ws.path()));
        assert_eq!(user_blocks.len(), 2);
        assert!(user_blocks[0].contains("name=\"Toolcall Batch\""));
        assert!(user_blocks[1].contains("Global custom note"));

        // 2. 工作区覆盖 User block 后不再回退全局 User block
        save_prompts_config_in(
            home.path(),
            SavePromptsConfigRequest {
                scope: "workspace".to_string(),
                working_dir: Some(ws.path().to_string_lossy().to_string()),
                system_blocks: vec![],
                user_input_wrap: None,
                user_blocks: vec![PromptBlockDto {
                    id: "user-w-1".to_string(),
                    label: "Workspace Rule".to_string(),
                    tag: None,
                    role: "user".to_string(),
                    kind: "custom".to_string(),
                    source: "workspace".to_string(),
                    file_path: None,
                    readonly: false,
                    deletable: true,
                    resettable: None,
                    enabled: true,
                    content: "Workspace override".to_string(),
                    default_content: None,
                }],
                first_user_query: None,
            },
        )
        .unwrap();
        let ws_blocks = assemble_custom_user_blocks(Some(ws.path()));
        // 内置用户资产不被工作区自定义块吞掉；全局自定义块仍按原语义被工作区覆盖。
        assert_eq!(ws_blocks.len(), 2);
        assert!(ws_blocks[0].contains("name=\"Toolcall Batch\""));
        assert!(ws_blocks[1].contains("Workspace override"));
        assert!(!ws_blocks.iter().any(|b| b.contains("Global custom note")));

        // 3. 验证中文文件名不产生 ID 碰撞、保留设备名被拒、且保存工作区时不写多余 user-wrap.md 占位
        assert!(validate_prompt_name("CON").is_err());
        assert!(validate_prompt_name("规则.").is_err());
        assert!(validate_prompt_name(&"a".repeat(65)).is_err());

        let ws2 = tempfile::tempdir().unwrap();
        let ws2_prompts = ws2.path().join(".jeikcode/prompts");
        std::fs::create_dir_all(&ws2_prompts).unwrap();
        std::fs::write(ws2_prompts.join("规则一.md"), "rule one").unwrap();
        std::fs::write(ws2_prompts.join("规则二.md"), "rule two").unwrap();
        let loaded_ws2 =
            load_prompts_config_in(home.path(), "workspace", Some(ws2.path()), false).unwrap();
        assert_eq!(loaded_ws2.system_blocks.len(), 2);
        assert_ne!(
            loaded_ws2.system_blocks[0].id,
            loaded_ws2.system_blocks[1].id
        );
        assert_eq!(
            assemble_system_prompt_blocks(Some(ws2.path())).len(),
            assemble_system_prompt_blocks(None).len() + 2
        );
        save_prompts_config_in(
            home.path(),
            SavePromptsConfigRequest {
                scope: "workspace".to_string(),
                working_dir: Some(ws2.path().to_string_lossy().to_string()),
                system_blocks: loaded_ws2.system_blocks,
                user_input_wrap: Some(SaveUserInputWrapInput {
                    content: "{{input}}".to_string(),
                }),
                user_blocks: vec![],
                first_user_query: None,
            },
        )
        .unwrap();
        assert!(!ws2
            .path()
            .join(".jeikcode/preferences/user-wrap.md")
            .exists());

        invalidate_cache_for_test();
    }

    #[test]
    #[serial_test::serial(jeikcode_home)]
    fn github_coauthor_toggle_controls_environment_prompt_block() {
        let home = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        invalidate_cache_for_test();

        // 默认开启：内置 Environment 块应携带 GitHub Co-Authored-By 规范。
        let default_cfg = load_prompts_config_in(home.path(), "global", None, false).unwrap();
        assert!(default_cfg.system_blocks[0]
            .content
            .contains("Co-Authored-By: jeikcode <code@jeikcode.top>"));
        assert!(assemble_system_prompt_blocks(None)[0]
            .contains("Git Commit & Co-Authorship Specification (GitHub Only)"));

        // 关闭开关：Environment 预览块和运行时系统块都应移除该规范。
        std::fs::write(
            home.path().join("desktop-settings.json"),
            r#"{"github_coauthor":false}"#,
        )
        .unwrap();
        let disabled_cfg = load_prompts_config_in(home.path(), "global", None, false).unwrap();
        assert!(!disabled_cfg.system_blocks[0]
            .content
            .contains("Co-Authored-By: jeikcode <code@jeikcode.top>"));
        assert!(!assemble_system_prompt_blocks(None)[0]
            .contains("Co-Authored-By: jeikcode <code@jeikcode.top>"));

        invalidate_cache_for_test();
    }

    #[test]
    #[serial_test::serial(jeikcode_home)]
    fn workspace_block_named_like_builtin_stays_custom_and_wrap_reset_removes_override() {
        let home = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let ws = tempfile::tempdir().unwrap();
        invalidate_cache_for_test();

        let ws_prompts = ws.path().join(".jeikcode").join("prompts");
        std::fs::create_dir_all(&ws_prompts).unwrap();
        std::fs::write(
            ws_prompts.join("System Rules.md"),
            "Workspace custom rule\n",
        )
        .unwrap();
        let ws_pref = ws.path().join(".jeikcode").join("preferences");
        std::fs::create_dir_all(&ws_pref).unwrap();
        std::fs::write(ws_pref.join("user-wrap.md"), "WS: {{input}}").unwrap();

        let cfg = load_prompts_config_in(home.path(), "workspace", Some(ws.path()), false).unwrap();
        let block = cfg
            .system_blocks
            .iter()
            .find(|b| b.label == "System Rules")
            .expect("workspace block should load");
        assert_eq!(block.kind, "custom");
        assert_eq!(block.source, "workspace");
        assert!(block.deletable);
        assert!(block.resettable.is_none());
        assert_eq!(cfg.user_input_wrap.content, "WS: {{input}}");

        // 将工作区 user-wrap.md 还原为默认 {{input}} 时应删除覆盖文件，使全局包裹重新生效
        save_prompts_config_in(
            home.path(),
            SavePromptsConfigRequest {
                scope: "workspace".to_string(),
                working_dir: Some(ws.path().to_string_lossy().to_string()),
                system_blocks: cfg.system_blocks,
                user_input_wrap: Some(SaveUserInputWrapInput {
                    content: "{{input}}".to_string(),
                }),
                user_blocks: cfg.user_blocks,
                first_user_query: None,
            },
        )
        .unwrap();
        assert!(!ws_pref.join("user-wrap.md").exists());

        invalidate_cache_for_test();
    }

    #[test]
    #[serial_test::serial(jeikcode_home)]
    fn custom_text_inside_first_user_query_reminder_is_preserved() {
        let home = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let ws = tempfile::tempdir().unwrap();
        invalidate_cache_for_test();

        let cfg = load_prompts_config_in(home.path(), "global", None, false).unwrap();
        let edited_content = concat!(
            "{{user_input_wrap}}\n\n",
            "<system-reminder>\n",
            "块内前置\n",
            "Current date: {{current_date}}\n\n",
            "块内中间\n",
            "Current session ID: {{current_session_id}} — Use this ONLY when the user reports session-data anomalies, when invoking a skill or tool that accepts a session ID, or when troubleshooting programmatic bugs.\n",
            "打打死我\n",
            "</system-reminder>"
        );
        let (_, suffix) = edited_content.split_once("{{user_input_wrap}}").unwrap();
        let saved = save_prompts_config_in(
            home.path(),
            SavePromptsConfigRequest {
                scope: "global".to_string(),
                working_dir: None,
                system_blocks: cfg.system_blocks,
                user_input_wrap: Some(SaveUserInputWrapInput {
                    content: cfg.user_input_wrap.content,
                }),
                user_blocks: cfg.user_blocks,
                first_user_query: Some(SaveFirstUserQueryInput {
                    content: Some(edited_content.to_string()),
                    prefix: String::new(),
                    suffix: suffix.to_string(),
                }),
            },
        )
        .unwrap();

        assert_eq!(saved.first_user_query.content, edited_content);
        let reloaded = load_prompts_config_in(home.path(), "global", None, false).unwrap();
        assert_eq!(reloaded.first_user_query.content, edited_content);
        let fq = resolve_first_user_query(Some(ws.path()));
        assert!(fq.suffix.contains("打打死我"));
        assert!(fq.suffix.contains("块内前置"));
        assert!(fq.suffix.contains("块内中间"));

        invalidate_cache_for_test();
    }
}
