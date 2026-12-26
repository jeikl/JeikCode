use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const LAST_SEEN_VERSION_FILE: &str = ".last_seen_version";

/// 计算当前二进制内置资产（模板配置、提示词、词林、指南与废弃清单）的稳定指纹。
///
/// 用于区分“同版本号重新发版/热更新测试或资产变更”，避免 `.last_seen_version`
/// 仅记录版本号时把包含新版默认资产/提示词的更新静默吞掉。
pub fn bundled_assets_fingerprint() -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    let feed = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= b as u64;
            *h = h.wrapping_mul(0x100000001b3);
        }
    };
    for entry in BUNDLED_ASSETS {
        feed(&mut hash, entry.relative_path.as_bytes());
        feed(&mut hash, &[0]);
        feed(&mut hash, entry.content.as_bytes());
        feed(&mut hash, &[0xff]);
    }
    for stale in STALE_HOME_FILES {
        feed(&mut hash, stale.as_bytes());
        feed(&mut hash, &[0xfe]);
    }
    format!("{hash:016x}")
}

/// 返回当前版本的资产同步标记（`v<pkg_version>#<assets_fingerprint>`）。
pub fn current_assets_marker() -> String {
    format!(
        "v{}#{}",
        env!("CARGO_PKG_VERSION"),
        bundled_assets_fingerprint()
    )
}

/// 读取上一次同步或提示过的版本号/资产标记
pub fn get_last_seen_version(jeikcode_home: &Path) -> Option<String> {
    let p = jeikcode_home.join(LAST_SEEN_VERSION_FILE);
    fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

/// 写入当前记录的版本号
pub fn set_last_seen_version(jeikcode_home: &Path, version: &str) -> std::io::Result<()> {
    let p = jeikcode_home.join(LAST_SEEN_VERSION_FILE);
    fs::write(p, version.trim())
}

/// 内置全量默认模板条目定义
pub struct BundledFileEntry {
    pub relative_path: &'static str,
    pub content: &'static str,
    pub description: &'static str,
}

/// 默认 `prompts/order.json` 基线（与 `custom_prompts::default_order_json_string()` 一致，仅在缺失时创建）。
pub const DEFAULT_PROMPTS_ORDER_JSON: &str = r#"{
  "version": 1,
  "blocks": [
    {
      "id": "sys-2",
      "label": "System Rules",
      "role": "system",
      "kind": "core_editable",
      "tag": "system_rules",
      "enabled": true
    },
    {
      "id": "sys-3",
      "label": "Command Execution",
      "role": "system",
      "kind": "core_editable",
      "tag": "command_execution",
      "enabled": true
    },
    {
      "id": "sys-4",
      "label": "Explore Strategy",
      "role": "system",
      "kind": "core_editable",
      "tag": "explore_strategy",
      "enabled": true
    },
    {
      "id": "usr-1",
      "label": "Toolcall Batch",
      "role": "user",
      "kind": "core_editable",
      "enabled": true
    }
  ],
  "first_user_query": {
    "prefix": "",
    "suffix": ""
  }
}
"#;

/// 全量内置资产列表：包含 ~/.jeikcode 下的所有默认配置文件与纯 Markdown 提示词目录
pub const BUNDLED_ASSETS: &[BundledFileEntry] = &[
    BundledFileEntry {
        relative_path: "prompts/System Rules.md",
        content: include_str!("../assets/prompts/System Rules.md"),
        description: "系统执行规范 (prompts/System Rules.md)",
    },
    BundledFileEntry {
        relative_path: "prompts/Command Execution.md",
        content: include_str!("../assets/prompts/Command Execution.md"),
        description: "命令执行纪律 (prompts/Command Execution.md)",
    },
    BundledFileEntry {
        relative_path: "prompts/Explore Strategy.md",
        content: include_str!("../assets/prompts/Explore Strategy.md"),
        description: "代码库探索策略 (prompts/Explore Strategy.md)",
    },
    BundledFileEntry {
        relative_path: "prompts/Toolcall Batch.md",
        content: include_str!("../assets/prompts/Toolcall Batch.md"),
        description: "批量工具调用策略 (prompts/Toolcall Batch.md)",
    },
    BundledFileEntry {
        relative_path: "prompts/order.json",
        content: DEFAULT_PROMPTS_ORDER_JSON,
        description: "提示词块顺序清单 (prompts/order.json)",
    },
    BundledFileEntry {
        relative_path: "config.toml",
        content: include_str!("../assets/default-config.toml"),
        description: "系统与工具通用配置 (config.toml — 保留用户模型/账号)",
    },
    BundledFileEntry {
        relative_path: "config_teachs.md",
        content: include_str!("../assets/config_teachs.md"),
        description: "Agent 友好配置文件教程与配置指南 (config_teachs.md)",
    },
    BundledFileEntry {
        relative_path: "mcp.json",
        content: include_str!("../../jeikcode-capabilities/assets/mcp.json"),
        description: "默认 MCP 服务器 (mcp.json)",
    },
    BundledFileEntry {
        relative_path: "preferences/user-wrap.md",
        content: include_str!("../../jeikcode-capabilities/assets/user-wrap.md"),
        description: "用户提问包装模板 (preferences/user-wrap.md — 支持 {{input}} 动态占位符)",
    },
    BundledFileEntry {
        relative_path: ".codegraphignore",
        content: include_str!("../../jeikcode-capabilities/assets/.codegraphignore"),
        description: "代码图谱 + 搜索默认忽略规则 (.codegraphignore)",
    },
    BundledFileEntry {
        relative_path: ".codegraphignore.graph",
        content: include_str!("../../jeikcode-capabilities/assets/.codegraphignore.graph"),
        description: "敏感凭据忽略规则（图谱 + 搜索默认排除）(.codegraphignore.graph)",
    },
    BundledFileEntry {
        relative_path: "thesaurus/admin_system.txt",
        content: include_str!("../../jeikcode-capabilities/assets/thesaurus/admin_system.txt"),
        description: "词林 admin_system.txt",
    },
    BundledFileEntry {
        relative_path: "thesaurus/agent_core.txt",
        content: include_str!("../../jeikcode-capabilities/assets/thesaurus/agent_core.txt"),
        description: "词林 agent_core.txt",
    },
    BundledFileEntry {
        relative_path: "thesaurus/ai_agent.txt",
        content: include_str!("../../jeikcode-capabilities/assets/thesaurus/ai_agent.txt"),
        description: "词林 ai_agent.txt",
    },
    BundledFileEntry {
        relative_path: "thesaurus/computer_science.txt",
        content: include_str!("../../jeikcode-capabilities/assets/thesaurus/computer_science.txt"),
        description: "词林 computer_science.txt",
    },
    BundledFileEntry {
        relative_path: "thesaurus/ailaierp.txt",
        content: include_str!("../../jeikcode-capabilities/assets/thesaurus/ailaierp.txt"),
        description: "词林 ailaierp.txt (Ailai ERP与电商)",
    },
    BundledFileEntry {
        relative_path: "thesaurus/fullstack_dev.txt",
        content: include_str!("../../jeikcode-capabilities/assets/thesaurus/fullstack_dev.txt"),
        description: "词林 fullstack_dev.txt",
    },
    BundledFileEntry {
        relative_path: "thesaurus/medical.txt",
        content: include_str!("../../jeikcode-capabilities/assets/thesaurus/medical.txt"),
        description: "词林 medical.txt",
    },
    BundledFileEntry {
        relative_path: "thesaurus/robotics.txt",
        content: include_str!("../../jeikcode-capabilities/assets/thesaurus/robotics.txt"),
        description: "词林 robotics.txt",
    },
    BundledFileEntry {
        relative_path: "thesaurus/web_http.txt",
        content: include_str!("../../jeikcode-capabilities/assets/thesaurus/web_http.txt"),
        description: "词林 web_http.txt",
    },
    BundledFileEntry {
        relative_path: "teaches/00_overview_index.md",
        content: include_str!("../../jeikcode-capabilities/assets/teaches/00_overview_index.md"),
        description: "配置知识库索引 (teaches/00_overview_index.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/01_prompts_and_context.md",
        content: include_str!(
            "../../jeikcode-capabilities/assets/teaches/01_prompts_and_context.md"
        ),
        description: "提示词与上下文指南 (teaches/01_prompts_and_context.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/02_models_and_providers.md",
        content: include_str!(
            "../../jeikcode-capabilities/assets/teaches/02_models_and_providers.md"
        ),
        description: "模型与提供商指南 (teaches/02_models_and_providers.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/03_mcp_and_skills.md",
        content: include_str!("../../jeikcode-capabilities/assets/teaches/03_mcp_and_skills.md"),
        description: "MCP与Skills指南 (teaches/03_mcp_and_skills.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/04_thesaurus_and_retrieval.md",
        content: include_str!(
            "../../jeikcode-capabilities/assets/teaches/04_thesaurus_and_retrieval.md"
        ),
        description: "CodeExplore 代码图谱与词林指南 (teaches/04_thesaurus_and_retrieval.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/05_tools_and_timeouts.md",
        content: include_str!(
            "../../jeikcode-capabilities/assets/teaches/05_tools_and_timeouts.md"
        ),
        description: "工具超时与策略指南 (teaches/05_tools_and_timeouts.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/07_project_constraints_and_rules.md",
        content: include_str!(
            "../../jeikcode-capabilities/assets/teaches/07_project_constraints_and_rules.md"
        ),
        description: "项目约束与业务知识包指南 (teaches/07_project_constraints_and_rules.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/08_updates_and_releases.md",
        content: include_str!(
            "../../jeikcode-capabilities/assets/teaches/08_updates_and_releases.md"
        ),
        description: "升级与发版指南 (teaches/08_updates_and_releases.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/09_session_diagnostics.md",
        content: include_str!(
            "../../jeikcode-capabilities/assets/teaches/09_session_diagnostics.md"
        ),
        description: "会话存储与排查指南 (teaches/09_session_diagnostics.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/en/00_overview_index.md",
        content: include_str!("../../jeikcode-capabilities/assets/teaches/en/00_overview_index.md"),
        description: "英文配置知识库索引 (teaches/en/00_overview_index.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/en/01_prompts_and_context.md",
        content: include_str!(
            "../../jeikcode-capabilities/assets/teaches/en/01_prompts_and_context.md"
        ),
        description: "英文提示词与上下文指南 (teaches/en/01_prompts_and_context.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/en/02_models_and_providers.md",
        content: include_str!(
            "../../jeikcode-capabilities/assets/teaches/en/02_models_and_providers.md"
        ),
        description: "英文模型与提供商指南 (teaches/en/02_models_and_providers.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/en/03_mcp_and_skills.md",
        content: include_str!("../../jeikcode-capabilities/assets/teaches/en/03_mcp_and_skills.md"),
        description: "英文 MCP 与 Skills 指南 (teaches/en/03_mcp_and_skills.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/en/04_thesaurus_and_retrieval.md",
        content: include_str!(
            "../../jeikcode-capabilities/assets/teaches/en/04_thesaurus_and_retrieval.md"
        ),
        description:
            "英文 CodeExplore 代码图谱与词林指南 (teaches/en/04_thesaurus_and_retrieval.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/en/05_tools_and_timeouts.md",
        content: include_str!(
            "../../jeikcode-capabilities/assets/teaches/en/05_tools_and_timeouts.md"
        ),
        description: "英文工具超时与策略指南 (teaches/en/05_tools_and_timeouts.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/en/07_project_constraints_and_rules.md",
        content: include_str!(
            "../../jeikcode-capabilities/assets/teaches/en/07_project_constraints_and_rules.md"
        ),
        description: "英文项目约束与规范指南 (teaches/en/07_project_constraints_and_rules.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/en/08_updates_and_releases.md",
        content: include_str!(
            "../../jeikcode-capabilities/assets/teaches/en/08_updates_and_releases.md"
        ),
        description: "英文升级与发版指南 (teaches/en/08_updates_and_releases.md)",
    },
    BundledFileEntry {
        relative_path: "teaches/en/09_session_diagnostics.md",
        content: include_str!(
            "../../jeikcode-capabilities/assets/teaches/en/09_session_diagnostics.md"
        ),
        description: "英文会话存储与排查指南 (teaches/en/09_session_diagnostics.md)",
    },
];

/// 官方已废弃/重命名的历史遗留文件列表（需在升级时提示清理或迁移）
pub const STALE_HOME_FILES: &[&str] = &[
    "thesaurus/ecommerce.txt",
    "prompts/prompts.md",
    "prompts/内置工具.yaml",
    "prompts/内置技能.yaml",
    "prompts/root_docs_内置工具.yaml",
    "prompts/root_docs_内置技能.yaml",
    "prompts/root_docs_prompts.md",
    "prompts/init.yaml",
    "prompts/rules.yaml",
    "user-wrap.md",
    "memory.md",
    "AGENTS.md",
    "JEIKCODE.md",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffKind {
    /// 新增文件（内置模板存在，本地缺失）
    New,
    /// 修改文件（本地存在，与内置模板内容有差异）
    Modified,
    /// 废弃/删除文件（旧版遗留文件，已被新版淘汰重命名）
    Obsolete,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiffSourceKind {
    /// 内置默认模板（随当前可执行文件版本打包）
    BuiltinAsset,
    /// 由本地配置文件与内置默认模板合并生成（保留模型/账号/语言等自定义项）
    MergedWithLocal,
    /// 仅本地存在且已废弃的旧版本文件
    LocalObsolete,
}

fn default_source_kind() -> DiffSourceKind {
    DiffSourceKind::BuiltinAsset
}

fn builtin_asset_source_path(relative_path: &str) -> String {
    format!("builtin://v{}/{relative_path}", env!("CARGO_PKG_VERSION"))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConfigDiffItem {
    pub relative_path: String,
    pub description: String,
    pub target_path: PathBuf,
    #[serde(default = "default_source_kind")]
    pub source_kind: DiffSourceKind,
    #[serde(default)]
    pub source_path: String,
    #[serde(skip_serializing, default)]
    pub new_content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unified_diff: Option<String>,
    pub kind: DiffKind,
    pub selected: bool,
}

/// Keys that stay on upgrade: the user's model/account/provider customisation.
pub const PRESERVE_CONFIG_KEYS: &[&str] = &[
    "models",
    "default_model",
    "default_provider",
    "providers",
    "provider_accounts",
    "provider_endpoints",
    "provider",
    "model",
    "profiles",
    "reasoning_effort",
    "evaluator_provider",
    // The first-run / WebUI language switch. Upgrade must not flip it back
    // to the template default.
    "language",
];

fn ui_is_english() -> bool {
    jeikcode_config::i18n::current_locale() == jeikcode_config::locale::Locale::En
}

/// Description shown in the upgrade picker. Follows the global language switch.
pub fn localized_asset_description(relative_path: &str, zh_fallback: &str) -> String {
    if !ui_is_english() {
        return zh_fallback.to_string();
    }
    let en = match relative_path {
        "prompts/System Rules.md" => "Workflow and execution rules (prompts/System Rules.md)",
        "prompts/Command Execution.md" => "Command execution discipline (prompts/Command Execution.md)",
        "prompts/Explore Strategy.md" => "Codebase exploration strategy (prompts/Explore Strategy.md)",
        "prompts/Toolcall Batch.md" => "Batched tool-call strategy (prompts/Toolcall Batch.md)",
        "prompts/order.json" => "Prompt block order manifest (prompts/order.json)",
        "config.toml" => "Shared settings (config.toml — your models and accounts stay)",
        "config_teachs.md" => "Config guide for agents (config_teachs.md)",
        "mcp.json" => "Default MCP servers (mcp.json)",
        "preferences/user-wrap.md" => {
            "User prompt wrap template (preferences/user-wrap.md, {{input}})"
        }
        ".codegraphignore" => "Code graph + default search ignore rules (.codegraphignore)",
        ".codegraphignore.graph" => {
            "Sensitive-credential ignore rules (graph + default search exclusion) (.codegraphignore.graph)"
        }
        "thesaurus/admin_system.txt" => "Thesaurus: admin systems",
        "thesaurus/agent_core.txt" => "Thesaurus: agent core",
        "thesaurus/ai_agent.txt" => "Thesaurus: AI agent",
        "thesaurus/computer_science.txt" => "Thesaurus: computer science",
        "thesaurus/ailaierp.txt" => "Thesaurus: Ailai ERP and commerce",
        "thesaurus/fullstack_dev.txt" => "Thesaurus: fullstack development",
        "thesaurus/medical.txt" => "Thesaurus: medical",
        "thesaurus/robotics.txt" => "Thesaurus: robotics",
        "thesaurus/web_http.txt" => "Thesaurus: web and HTTP",
        "teaches/00_overview_index.md" => "Guide index (teaches/00_overview_index.md)",
        "teaches/01_prompts_and_context.md" => "Prompts and context guide",
        "teaches/02_models_and_providers.md" => "Models and providers guide",
        "teaches/03_mcp_and_skills.md" => "MCP and skills guide",
        "teaches/04_thesaurus_and_retrieval.md" => "CodeExplore and thesaurus guide",
        "teaches/05_tools_and_timeouts.md" => "Tools and timeouts guide",
        "teaches/07_project_constraints_and_rules.md" => "Project rules guide",
        "teaches/08_updates_and_releases.md" => "Updates and releases guide",
        "teaches/09_session_diagnostics.md" => "Session diagnostics guide",
        "teaches/en/00_overview_index.md" => "English guide index (teaches/en/00_overview_index.md)",
        "teaches/en/01_prompts_and_context.md" => "English prompts and context guide",
        "teaches/en/02_models_and_providers.md" => "English models and providers guide",
        "teaches/en/03_mcp_and_skills.md" => "English MCP and skills guide",
        "teaches/en/04_thesaurus_and_retrieval.md" => "English CodeExplore and thesaurus guide",
        "teaches/en/05_tools_and_timeouts.md" => "English tools and timeouts guide",
        "teaches/en/07_project_constraints_and_rules.md" => "English project rules guide",
        "teaches/en/08_updates_and_releases.md" => "English updates and releases guide",
        "teaches/en/09_session_diagnostics.md" => "English session diagnostics guide",
        _ => return zh_fallback.to_string(),
    };
    en.to_string()
}

fn fill_missing_defaults(
    existing: &mut toml::map::Map<String, toml::Value>,
    template: &toml::map::Map<String, toml::Value>,
) {
    for (k, tmpl_val) in template {
        match existing.get_mut(k) {
            Some(toml::Value::Table(exist_sub)) => {
                if let toml::Value::Table(tmpl_sub) = tmpl_val {
                    fill_missing_defaults(exist_sub, tmpl_sub);
                }
            }
            Some(_) => {}
            None => {
                existing.insert(k.clone(), tmpl_val.clone());
            }
        }
    }
}

/// Merge new-install defaults into existing user config without clobbering user settings.
pub fn merge_user_config_preserving_models(existing: &str, new_template: &str) -> String {
    let mut existing_val: toml::Value = match toml::from_str(existing) {
        Ok(v) => v,
        Err(_) => return existing.to_string(),
    };
    let new_val: toml::Value = match toml::from_str(new_template) {
        Ok(v) => v,
        Err(_) => return existing.to_string(),
    };

    if let (toml::Value::Table(ref mut exist_tab), toml::Value::Table(new_tab)) =
        (&mut existing_val, &new_val)
    {
        fill_missing_defaults(exist_tab, new_tab);

        // 清理已移出配置体系的历史顶层字段与子表废弃字段。
        exist_tab.remove("auto_commit");
        exist_tab.remove("loop_config");
        exist_tab.remove("notifications");
        exist_tab.remove("offline_mode");
        exist_tab.remove("offline_note");
        exist_tab.remove("datalog");
        exist_tab.remove("telemetry");
        if let Some(toml::Value::Table(ref mut ui_tab)) = exist_tab.get_mut("ui") {
            ui_tab.remove("auto_copy_on_select");
        }

        // `[subagent]`：清理历史残留字段（含已下线的 `max_concurrent`）。
        if let Some(toml::Value::Table(ref mut exist_sub)) = exist_tab.get_mut("subagent") {
            exist_sub.remove("enabled");
            exist_sub.remove("initial_turns");
            exist_sub.remove("max_turns");
            exist_sub.remove("timeout_secs");
            exist_sub.remove("max_concurrent");
        }

        // `[coding]`：清理已下线的 `max_rounds`。
        if let Some(toml::Value::Table(ref mut coding_tab)) = exist_tab.get_mut("coding") {
            coding_tab.remove("max_rounds");
        }

        // `[tools]`：清理已下线的 `[tools.todo]` 子表。
        if let Some(toml::Value::Table(ref mut tools_tab)) = exist_tab.get_mut("tools") {
            tools_tab.remove("todo");
        }

        // `[tools.tool_output]`：清理静态字节阈值字段，并将未改动的 3 元组 `no_fold_tools` 同步为最新默认白名单。
        if let Some(tool_out) = exist_tab.get_mut("tools").and_then(|t| {
            t.as_table_mut()
                .and_then(|tools| tools.get_mut("tool_output"))
                .and_then(|v| v.as_table_mut())
        }) {
            tool_out.remove("max_bytes");
            tool_out.remove("terminal_max_bytes");
            if let Some(toml::Value::Array(arr)) = tool_out.get("no_fold_tools") {
                let items: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).collect();
                if items == ["code_explore", "web_fetch", "web_search"] {
                    if let Some(new_list) = new_tab
                        .get("tools")
                        .and_then(|t| t.get("tool_output"))
                        .and_then(|v| v.get("no_fold_tools"))
                    {
                        tool_out.insert("no_fold_tools".to_string(), new_list.clone());
                    }
                }
            }
        }

        // `[tools.bash]`：清理历史残留开关；仅当 `max_timeout_secs` 严格等于早期默认值 `1800` 时迁至 `3600`。
        if let Some(bash) = exist_tab
            .get_mut("tools")
            .and_then(|t| t.as_table_mut())
            .and_then(|tools| tools.get_mut("bash"))
            .and_then(|v| v.as_table_mut())
        {
            bash.remove("default_timeout_secs");
            bash.remove("silent_kill_secs");
            bash.remove("second_levell_secs");
            bash.remove("long_bash_command_keyword");
            if bash.get("max_timeout_secs").and_then(|v| v.as_integer()) == Some(1800) {
                if let Some(new_val) = new_tab
                    .get("tools")
                    .and_then(|t| t.get("bash"))
                    .and_then(|v| v.get("max_timeout_secs"))
                {
                    bash.insert("max_timeout_secs".to_string(), new_val.clone());
                }
            }
        }

        // `[tools.timeouts]`：清理已合并至 `[coding].connect_timeout_secs` 的 `web_connect_secs`；
        // 仅当 `search_secs` 仍严格等于旧官方默认值（`72` 或 `20`）时迁至新版 `30`，用户自定义值保留。
        if let Some(timeouts) = exist_tab
            .get_mut("tools")
            .and_then(|t| t.as_table_mut())
            .and_then(|tools| tools.get_mut("timeouts"))
            .and_then(|v| v.as_table_mut())
        {
            timeouts.remove("web_connect_secs");
            if matches!(
                timeouts.get("search_secs").and_then(|v| v.as_integer()),
                Some(72) | Some(20)
            ) {
                if let Some(new_val) = new_tab
                    .get("tools")
                    .and_then(|t| t.get("timeouts"))
                    .and_then(|v| v.get("search_secs"))
                {
                    timeouts.insert("search_secs".to_string(), new_val.clone());
                }
            }
        }

        // `[coding]`：清理 `compact_max_tokens`；仅当 `compact_threshold` 仍严格等于 `0.9` 时迁至 `0.88`。
        if let Some(coding_tab) = exist_tab.get_mut("coding").and_then(|v| v.as_table_mut()) {
            coding_tab.remove("compact_max_tokens");
            let is_legacy_09 = coding_tab
                .get("compact_threshold")
                .and_then(|v| v.as_float())
                .is_some_and(|f| (f - 0.9).abs() < 1e-6);
            if is_legacy_09 {
                coding_tab.insert(
                    "compact_threshold".to_string(),
                    toml::Value::Float(jeikcode_config::config::DEFAULT_COMPACT_THRESHOLD),
                );
            }
        }
    }

    toml::to_string_pretty(&existing_val).unwrap_or_else(|_| existing.to_string())
}

/// MCP / skills 多为用户自定义接线与技能包，upgrade 交互勾选默认不覆盖。
/// `teaches/` 文档不在此列。
pub fn is_user_custom_mcp_or_skill(relative_path: &str) -> bool {
    let p = relative_path.replace('\\', "/");
    if p.starts_with("teaches/") {
        return false;
    }
    if p == "mcp.json" || p.ends_with("/mcp.json") || p == ".mcp.json" {
        return true;
    }
    p == "skills" || p.starts_with("skills/") || p.contains("/skills/")
}

/// 交互式 upgrade 的默认勾选：MCP / skills 与用户自定义偏好模板默认不选，废弃清理项仍默认勾选。
pub fn default_selected_for(relative_path: &str, kind: DiffKind) -> bool {
    match kind {
        DiffKind::Obsolete => true,
        DiffKind::New => !is_user_custom_mcp_or_skill(relative_path),
        DiffKind::Modified => {
            !is_user_custom_mcp_or_skill(relative_path)
                && relative_path != "preferences/user-wrap.md"
                && relative_path != "prompts/order.json"
        }
    }
}

const MAX_DIFF_DISPLAY_LINES: usize = 600;
const DIFF_CONTEXT_LINES: usize = 3;

#[derive(Clone, Copy)]
enum DiffOp {
    Equal(usize, usize),
    Delete(usize),
    Insert(usize),
}

fn normalize_diff_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

fn cap_diff_output(mut out: String, truncated_count: usize) -> String {
    if truncated_count > 0 {
        out.push_str(&format!("\n... (+{truncated_count} more lines omitted)"));
    }
    out
}

/// 为新增内置文件生成标准 Unified Diff（超长词林文件自动截断保留可读预览）。
pub fn compute_new_file_unified_diff(rel_path: &str, new_content: &str) -> String {
    let masked = redact_secrets_for_diff(rel_path, new_content);
    let lines = normalize_diff_lines(&masked);
    let total = lines.len();
    let shown = total.min(MAX_DIFF_DISPLAY_LINES);
    let new_start = if shown == 0 { 0 } else { 1 };
    let mut out = format!("--- /dev/null\n+++ b/{rel_path}\n@@ -0,0 +{new_start},{shown} @@");
    for line in &lines[..shown] {
        out.push_str("\n+");
        out.push_str(line);
    }
    cap_diff_output(out, total.saturating_sub(shown))
}

fn is_sensitive_config_key(key: &str) -> bool {
    let last_seg = key.rsplit('.').next().unwrap_or(key);
    let k = last_seg
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
        .to_ascii_lowercase()
        .replace('-', "_");
    matches!(
        k.as_str(),
        "api_key"
            | "apikey"
            | "secret_key"
            | "secret"
            | "client_secret"
            | "access_token"
            | "refresh_token"
            | "oauth_token"
            | "token"
            | "password"
            | "authorization"
            | "x_api_key"
            | "bearer"
            | "private_key"
            | "passphrase"
    ) || k.ends_with("_api_key")
        || k.ends_with("_secret")
        || k.ends_with("_token")
        || k.ends_with("_password")
        || k.ends_with("_passphrase")
}

enum QuotedMatch {
    SingleLine(usize),
    OpensMultiline(&'static str),
}

fn find_toml_triple_close(s: &str, from: usize, delim: &'static str) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = from;
    if delim == "\"\"\"" {
        while i + 3 <= b.len() {
            if b[i] == b'\\' {
                i += 1;
                if let Some(ch) = s[i..].chars().next() {
                    i += ch.len_utf8();
                }
                continue;
            }
            if &b[i..i + 3] == b"\"\"\"" {
                return Some(i);
            }
            if let Some(ch) = s[i..].chars().next() {
                i += ch.len_utf8();
            } else {
                break;
            }
        }
        None
    } else {
        s[from..].find(delim).map(|rel| from + rel)
    }
}

fn find_quoted_value_end(s: &str, start: usize, allow_single: bool) -> Option<QuotedMatch> {
    let rest = &s[start..];
    if allow_single && rest.starts_with("\"\"\"") {
        return Some(match find_toml_triple_close(s, start + 3, "\"\"\"") {
            Some(close_idx) => QuotedMatch::SingleLine(close_idx + 3),
            None => QuotedMatch::OpensMultiline("\"\"\""),
        });
    }
    if allow_single && rest.starts_with("'''") {
        return Some(match find_toml_triple_close(s, start + 3, "'''") {
            Some(close_idx) => QuotedMatch::SingleLine(close_idx + 3),
            None => QuotedMatch::OpensMultiline("'''"),
        });
    }
    if rest.starts_with('"') {
        let mut i = start + 1;
        let b = s.as_bytes();
        while i < b.len() {
            if b[i] == b'\\' {
                i += 1;
                if let Some(ch) = s[i..].chars().next() {
                    i += ch.len_utf8();
                }
                continue;
            }
            if b[i] == b'"' {
                return Some(QuotedMatch::SingleLine(i + 1));
            }
            if let Some(ch) = s[i..].chars().next() {
                i += ch.len_utf8();
            } else {
                break;
            }
        }
        return Some(QuotedMatch::SingleLine(s.len()));
    }
    if allow_single && rest.starts_with('\'') {
        if let Some(rel) = s[start + 1..].find('\'') {
            return Some(QuotedMatch::SingleLine(start + 1 + rel + 1));
        }
        return Some(QuotedMatch::SingleLine(s.len()));
    }
    None
}

fn redact_toml_or_json_line(
    line: &str,
    is_toml: bool,
    redacting_ml: &mut Option<&'static str>,
    skip_ml: &mut Option<&'static str>,
) -> Option<String> {
    if let Some(delim) = *redacting_ml {
        if let Some(close_idx) = find_toml_triple_close(line, 0, delim) {
            let after = &line[close_idx + delim.len()..];
            *redacting_ml = None;
            return if after.is_empty() {
                None
            } else {
                Some(after.to_string())
            };
        }
        return None;
    }
    if let Some(delim) = *skip_ml {
        if let Some(close_idx) = find_toml_triple_close(line, 0, delim) {
            *skip_ml = None;
            let tail = &line[close_idx + delim.len()..];
            if tail.trim().is_empty() || tail.trim_start().starts_with('#') {
                return Some(line.to_string());
            }
            // Multiline literal closed before inline suffix; emit prefix untouched and scan suffix.
            let prefix = &line[..close_idx + delim.len()];
            let mut out = String::from(prefix);
            if let Some(rest_redacted) =
                redact_toml_or_json_line(tail, is_toml, redacting_ml, skip_ml)
            {
                out.push_str(&rest_redacted);
            }
            return Some(out);
        }
        return Some(line.to_string());
    }

    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || trimmed.starts_with("//") {
        return Some(line.to_string());
    }

    let sep = if is_toml { '=' } else { ':' };
    let b = line.as_bytes();
    let mut i = 0usize;
    let mut segment_start = 0usize;
    let mut copied = 0usize;
    let mut out = String::new();
    let mut changed = false;

    while i < b.len() {
        let byte = b[i];
        if (is_toml && byte == b'#') || (byte == b'/' && i + 1 < b.len() && b[i + 1] == b'/') {
            break;
        }
        if byte == b'"' || (is_toml && byte == b'\'') {
            if let Some(m) = find_quoted_value_end(line, i, is_toml) {
                match m {
                    QuotedMatch::SingleLine(end_idx) => {
                        i = end_idx;
                        continue;
                    }
                    QuotedMatch::OpensMultiline(delim) => {
                        *skip_ml = Some(delim);
                        break;
                    }
                }
            }
        }
        if matches!(byte, b'{' | b',' | b'[') {
            segment_start = i + 1;
            i += 1;
            continue;
        }
        if byte == sep as u8 {
            let raw_key = &line[segment_start..i];
            let mut val_start = i + 1;
            while val_start < b.len() && b[val_start].is_ascii_whitespace() {
                val_start += 1;
            }
            if is_sensitive_config_key(raw_key) {
                if let Some(qm) = find_quoted_value_end(line, val_start, is_toml) {
                    out.push_str(&line[copied..val_start]);
                    out.push_str("\"***\"");
                    changed = true;
                    match qm {
                        QuotedMatch::SingleLine(end_idx) => {
                            copied = end_idx;
                            i = end_idx;
                            segment_start = end_idx;
                            continue;
                        }
                        QuotedMatch::OpensMultiline(delim) => {
                            *redacting_ml = Some(delim);
                            copied = line.len();
                            break;
                        }
                    }
                }
            } else if let Some(qm) = find_quoted_value_end(line, val_start, is_toml) {
                match qm {
                    QuotedMatch::SingleLine(end_idx) => {
                        i = end_idx;
                        continue;
                    }
                    QuotedMatch::OpensMultiline(delim) => {
                        *skip_ml = Some(delim);
                        break;
                    }
                }
            }
        }
        if let Some(ch) = line[i..].chars().next() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    if !changed {
        Some(line.to_string())
    } else {
        out.push_str(&line[copied..]);
        Some(out)
    }
}

fn redact_secrets_for_diff<'a>(rel_path: &str, content: &'a str) -> std::borrow::Cow<'a, str> {
    if !rel_path.ends_with(".toml") && !rel_path.ends_with(".json") {
        return std::borrow::Cow::Borrowed(content);
    }
    let is_toml = rel_path.ends_with(".toml");
    let mut out = String::with_capacity(content.len());
    let mut redacting_ml: Option<&'static str> = None;
    let mut skip_ml: Option<&'static str> = None;
    for chunk in content.split_inclusive('\n') {
        let (line, ending) = match chunk.strip_suffix('\n') {
            Some(l) => (l, "\n"),
            None => (chunk, ""),
        };
        if let Some(redacted) =
            redact_toml_or_json_line(line, is_toml, &mut redacting_ml, &mut skip_ml)
        {
            out.push_str(&redacted);
            out.push_str(ending);
        }
    }
    std::borrow::Cow::Owned(out)
}

/// 使用纯 Rust LCS 差分为修订文件生成标准 Unified Diff（上下 3 行上下文）。
pub fn compute_modified_unified_diff(
    rel_path: &str,
    old_content: &str,
    new_content: &str,
) -> String {
    let masked_old = redact_secrets_for_diff(rel_path, old_content);
    let masked_new = redact_secrets_for_diff(rel_path, new_content);
    let old_lines = normalize_diff_lines(&masked_old);
    let new_lines = normalize_diff_lines(&masked_new);

    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix < old_lines.len().saturating_sub(prefix)
        && suffix < new_lines.len().saturating_sub(prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid_end = old_lines.len() - suffix;
    let new_mid_end = new_lines.len() - suffix;
    let old_mid = &old_lines[prefix..old_mid_end];
    let new_mid = &new_lines[prefix..new_mid_end];

    let mut ops: Vec<DiffOp> = Vec::with_capacity(old_lines.len() + new_lines.len());
    for i in 0..prefix {
        ops.push(DiffOp::Equal(i, i));
    }

    if old_mid.len().saturating_mul(new_mid.len()) <= 2_500_000 {
        let m = old_mid.len();
        let n = new_mid.len();
        let stride = n + 1;
        let mut dp = vec![0u32; (m + 1) * (n + 1)];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                dp[i * stride + j] = if old_mid[i] == new_mid[j] {
                    dp[(i + 1) * stride + (j + 1)] + 1
                } else {
                    dp[(i + 1) * stride + j].max(dp[i * stride + (j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0usize, 0usize);
        while i < m && j < n {
            if old_mid[i] == new_mid[j] {
                ops.push(DiffOp::Equal(prefix + i, prefix + j));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * stride + j] >= dp[i * stride + (j + 1)] {
                ops.push(DiffOp::Delete(prefix + i));
                i += 1;
            } else {
                ops.push(DiffOp::Insert(prefix + j));
                j += 1;
            }
        }
        while i < m {
            ops.push(DiffOp::Delete(prefix + i));
            i += 1;
        }
        while j < n {
            ops.push(DiffOp::Insert(prefix + j));
            j += 1;
        }
    } else {
        for i in 0..old_mid.len() {
            ops.push(DiffOp::Delete(prefix + i));
        }
        for j in 0..new_mid.len() {
            ops.push(DiffOp::Insert(prefix + j));
        }
    }

    for k in 0..suffix {
        ops.push(DiffOp::Equal(old_mid_end + k, new_mid_end + k));
    }

    // 提取变更区间并按 3 行上下文聚类合并 hunk
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (idx, op) in ops.iter().enumerate() {
        if !matches!(op, DiffOp::Equal(_, _)) {
            let start = idx.saturating_sub(DIFF_CONTEXT_LINES);
            let end = (idx + DIFF_CONTEXT_LINES + 1).min(ops.len());
            if let Some(last) = ranges.last_mut() {
                if start <= last.1 {
                    last.1 = last.1.max(end);
                    continue;
                }
            }
            ranges.push((start, end));
        }
    }

    if ranges.is_empty() {
        return format!("--- a/{rel_path}\n+++ b/{rel_path}\n");
    }

    let mut out = format!("--- a/{rel_path}\n+++ b/{rel_path}");
    let mut emitted_lines = 0usize;
    let mut omitted_lines = 0usize;

    for (r_start, r_end) in ranges {
        // 计算 hunk 起始行号（1-based）与跨越行数
        let mut fallback_old = 0usize;
        let mut fallback_new = 0usize;
        for op in &ops[..r_start] {
            match op {
                DiffOp::Equal(oi, ni) => {
                    fallback_old = oi + 1;
                    fallback_new = ni + 1;
                }
                DiffOp::Delete(oi) => fallback_old = oi + 1,
                DiffOp::Insert(ni) => fallback_new = ni + 1,
            }
        }

        if emitted_lines + 1 >= MAX_DIFF_DISPLAY_LINES {
            omitted_lines += (r_end - r_start) + 1;
            continue;
        }
        let max_ops = (MAX_DIFF_DISPLAY_LINES - emitted_lines - 1).min(r_end - r_start);
        let slice_end = r_start + max_ops;
        let truncated_in_hunk = r_end - slice_end;
        let mut h_old_start: Option<usize> = None;
        let mut h_new_start: Option<usize> = None;
        let mut h_old_len = 0usize;
        let mut h_new_len = 0usize;
        for op in &ops[r_start..slice_end] {
            match *op {
                DiffOp::Equal(oi, ni) => {
                    h_old_start.get_or_insert(oi + 1);
                    h_new_start.get_or_insert(ni + 1);
                    h_old_len += 1;
                    h_new_len += 1;
                }
                DiffOp::Delete(oi) => {
                    h_old_start.get_or_insert(oi + 1);
                    h_old_len += 1;
                }
                DiffOp::Insert(ni) => {
                    h_new_start.get_or_insert(ni + 1);
                    h_new_len += 1;
                }
            }
        }

        let os = h_old_start.unwrap_or(fallback_old + if h_old_len > 0 { 1 } else { 0 });
        let ns = h_new_start.unwrap_or(fallback_new + if h_new_len > 0 { 1 } else { 0 });
        out.push_str(&format!("\n@@ -{os},{h_old_len} +{ns},{h_new_len} @@"));
        emitted_lines += 1;

        for op in &ops[r_start..slice_end] {
            match *op {
                DiffOp::Equal(oi, _) => {
                    out.push_str("\n ");
                    out.push_str(old_lines[oi]);
                }
                DiffOp::Delete(oi) => {
                    out.push_str("\n-");
                    out.push_str(old_lines[oi]);
                }
                DiffOp::Insert(ni) => {
                    out.push_str("\n+");
                    out.push_str(new_lines[ni]);
                }
            }
            emitted_lines += 1;
        }
        omitted_lines += truncated_in_hunk;
    }

    cap_diff_output(out, omitted_lines)
}

/// 扫描 ~/.jeikcode 目录下所有涉及的内置非模型配置变更项（新增、更新修改、废弃清理）
pub fn scan_jeikcode_config_diffs(jeikcode_home: &Path) -> Vec<ConfigDiffItem> {
    let mut diffs = Vec::new();

    // 1. 扫描内置官方资产：检测新增与修改更新
    for entry in BUNDLED_ASSETS {
        let target = jeikcode_home.join(entry.relative_path);
        let bundled_content = entry.content;

        if entry.relative_path == "prompts/order.json" && target.exists() {
            // 用户提示词顺序/开关清单一旦存在即视为用户所有，不通过差异覆写
            continue;
        }

        if !target.exists() {
            if entry.relative_path == "preferences/user-wrap.md"
                && jeikcode_home.join("user-wrap.md").is_file()
            {
                // 旧版根路径 user-wrap.md 将由废弃项迁移逻辑无损移至 preferences/，避免下发空白模板冲突
                continue;
            }
            diffs.push(ConfigDiffItem {
                relative_path: entry.relative_path.to_string(),
                description: localized_asset_description(entry.relative_path, entry.description),
                source_kind: DiffSourceKind::BuiltinAsset,
                source_path: builtin_asset_source_path(entry.relative_path),
                target_path: target,
                new_content: bundled_content.to_string(),
                unified_diff: Some(compute_new_file_unified_diff(
                    entry.relative_path,
                    bundled_content,
                )),
                kind: DiffKind::New,
                selected: default_selected_for(entry.relative_path, DiffKind::New),
            });
            continue;
        }

        let existing_content = fs::read_to_string(&target).unwrap_or_default();

        if entry.relative_path == "config.toml" {
            let merged = merge_user_config_preserving_models(&existing_content, bundled_content);
            if !toml_semantically_equal(&existing_content, &merged)
                && merged.trim() != existing_content.trim()
            {
                let unified_diff =
                    compute_modified_unified_diff(entry.relative_path, &existing_content, &merged);
                let source_path = format!(
                    "{} + {}",
                    builtin_asset_source_path(entry.relative_path),
                    target.display()
                );
                diffs.push(ConfigDiffItem {
                    relative_path: entry.relative_path.to_string(),
                    description: localized_asset_description(
                        entry.relative_path,
                        entry.description,
                    ),
                    source_kind: DiffSourceKind::MergedWithLocal,
                    source_path,
                    target_path: target,
                    new_content: merged,
                    unified_diff: Some(unified_diff),
                    kind: DiffKind::Modified,
                    selected: default_selected_for(entry.relative_path, DiffKind::Modified),
                });
            }
        } else if existing_content.trim() != bundled_content.trim() {
            diffs.push(ConfigDiffItem {
                relative_path: entry.relative_path.to_string(),
                description: localized_asset_description(entry.relative_path, entry.description),
                source_kind: DiffSourceKind::BuiltinAsset,
                source_path: builtin_asset_source_path(entry.relative_path),
                target_path: target,
                new_content: bundled_content.to_string(),
                unified_diff: Some(compute_modified_unified_diff(
                    entry.relative_path,
                    &existing_content,
                    bundled_content,
                )),
                kind: DiffKind::Modified,
                selected: default_selected_for(entry.relative_path, DiffKind::Modified),
            });
        }
    }

    // 2. 扫描历史已知废弃或已被替换的旧文件
    for stale_rel in STALE_HOME_FILES {
        let stale_path = jeikcode_home.join(stale_rel);
        if stale_path.is_file() {
            let description = if ui_is_english() {
                format!("Obsolete leftover ({stale_rel})")
            } else {
                format!("废弃/旧版本遗留项 ({stale_rel})")
            };
            let source_path = stale_path.display().to_string();
            diffs.push(ConfigDiffItem {
                relative_path: stale_rel.to_string(),
                description,
                source_kind: DiffSourceKind::LocalObsolete,
                source_path,
                target_path: stale_path,
                new_content: String::new(),
                unified_diff: None,
                kind: DiffKind::Obsolete,
                selected: default_selected_for(stale_rel, DiffKind::Obsolete),
            });
        }
    }

    diffs
}

/// 安全移除历史废弃文件（清理旧版 `prompts/rules.yaml` 或旧根路径偏好文件前先幂等迁移有效自定义内容）。
fn cleanup_obsolete_file_safely(rel: &str, target_path: &Path) -> bool {
    if rel == "prompts/rules.yaml" || rel == "prompts/init.yaml" {
        if let Some(prompts_dir) = target_path.parent() {
            crate::custom_prompts::migrate_legacy_prompts_dir(prompts_dir);
        }
        // `rules.yaml` 若因语法异常未被迁移，保留原文件避免静默丢弃用户配置
        if rel == "prompts/rules.yaml" && target_path.exists() {
            return false;
        }
    } else if matches!(
        rel,
        "user-wrap.md" | "memory.md" | "AGENTS.md" | "JEIKCODE.md"
    ) {
        if let Some(home) = target_path.parent() {
            let new_target = jeikcode_config::util::preferences_dir_in(home).join(rel);
            jeikcode_config::util::migrate_legacy_file(target_path, &new_target);
            if target_path.exists() && new_target.exists() {
                if let (Ok(old_bytes), Ok(new_bytes)) =
                    (fs::read(target_path), fs::read(&new_target))
                {
                    if old_bytes != new_bytes {
                        let backup_dir = home.join(".legacy");
                        let _ = fs::create_dir_all(&backup_dir);
                        let backup_path = backup_dir.join(rel);
                        if !backup_path.exists() {
                            let _ = fs::write(&backup_path, old_bytes);
                        }
                    }
                }
            }
        }
    }
    if !target_path.exists() {
        return true;
    }
    fs::remove_file(target_path).is_ok()
}

pub fn remove_stale_home_files(jeikcode_home: &Path) {
    for rel in STALE_HOME_FILES {
        let p = jeikcode_home.join(rel);
        if p.exists() {
            let _ = cleanup_obsolete_file_safely(rel, &p);
        }
    }
}

/// 自动应用已选中的差异项（供 `upgrade -y` / `--auto` 以及 WebUI 批量应用使用，自动保护 MCP / skills 与用户模型）
pub fn apply_selected_diffs(items: Vec<ConfigDiffItem>) -> usize {
    let mut obsolete_items = Vec::new();
    let mut write_items = Vec::new();
    for item in items.into_iter().filter(|it| it.selected) {
        match item.kind {
            DiffKind::Obsolete => obsolete_items.push(item),
            DiffKind::New | DiffKind::Modified => write_items.push(item),
        }
    }

    let mut applied_count = 0;
    // 先执行废弃清理与旧版迁移（如 user-wrap.md / rules.yaml），再写入新增或更新项
    for item in obsolete_items {
        if cleanup_obsolete_file_safely(&item.relative_path, &item.target_path) {
            if ui_is_english() {
                println!("  ✔ removed obsolete: {}", item.relative_path);
            } else {
                println!("  ✔ 已清理废弃项: {}", item.relative_path);
            }
            applied_count += 1;
        }
    }

    for item in write_items {
        // 若前置迁移步骤已生成目标文件，则跳过 DiffKind::New 避免覆写迁移后的用户内容
        if item.kind == DiffKind::New && item.target_path.exists() {
            continue;
        }
        if let Some(parent) = item.target_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if fs::write(&item.target_path, &item.new_content).is_ok() {
            let tag = if ui_is_english() {
                if item.kind == DiffKind::New {
                    "added"
                } else {
                    "updated"
                }
            } else if item.kind == DiffKind::New {
                "已新增"
            } else {
                "已更新"
            };
            println!("  ✔ {tag}: {}", item.relative_path);
            applied_count += 1;
        }
    }

    if applied_count > 0 {
        if ui_is_english() {
            println!(
                "Synced {applied_count} config file(s). Your models, accounts, and language choice were kept."
            );
        } else {
            println!(
                "✨ 成功同步了 {applied_count} 个配置文件（已自动保护用户模型配置、语言选择与 MCP/Skills）！"
            );
        }
    }
    applied_count
}

fn is_user_protected_prompt_or_pref(rel: &str) -> bool {
    rel == "preferences/user-wrap.md" || (rel.starts_with("prompts/") && rel.ends_with(".md"))
}

fn toml_semantically_equal(a: &str, b: &str) -> bool {
    match (
        toml::from_str::<toml::Value>(a),
        toml::from_str::<toml::Value>(b),
    ) {
        (Ok(va), Ok(vb)) => va == vb,
        _ => false,
    }
}

fn is_missing_or_empty_file(path: &Path) -> bool {
    if !path.exists() {
        return true;
    }
    if !path.is_file() {
        return false;
    }
    fs::read_to_string(path)
        .map(|s| s.trim().is_empty())
        .unwrap_or(false)
}

fn config_has_user_models_or_providers(config_path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(config_path) else {
        return false;
    };
    let Ok(toml::Value::Table(tab)) = toml::from_str::<toml::Value>(&raw) else {
        return false;
    };
    let non_empty_entry = |key: &str| match tab.get(key) {
        Some(toml::Value::Array(arr)) => !arr.is_empty(),
        Some(toml::Value::Table(t)) => !t.is_empty(),
        Some(toml::Value::String(s)) => !s.trim().is_empty(),
        _ => false,
    };
    non_empty_entry("models")
        || non_empty_entry("providers")
        || non_empty_entry("provider_accounts")
        || non_empty_entry("default_model")
        || non_empty_entry("default_provider")
}

/// 检查配置目录是否尚未完成资产初始化，或除 `config.toml` 外所有内置/历史资产文件均缺失或内容为空。
/// 用于首次安装 / 清空资产后的静默初始化，避免误弹升级差异框。
pub fn is_assets_uninitialized_or_empty(jeikcode_home: &Path) -> bool {
    if get_last_seen_version(jeikcode_home).is_some() {
        return false;
    }
    if config_has_user_models_or_providers(&jeikcode_home.join("config.toml")) {
        return false;
    }
    for rel in STALE_HOME_FILES {
        if !is_missing_or_empty_file(&jeikcode_home.join(rel)) {
            return false;
        }
    }
    for legacy in ["prompts/init.yaml", "prompts/rules.yaml"] {
        if !is_missing_or_empty_file(&jeikcode_home.join(legacy)) {
            return false;
        }
    }
    for entry in BUNDLED_ASSETS {
        if entry.relative_path == "config.toml" {
            continue;
        }
        if !is_missing_or_empty_file(&jeikcode_home.join(entry.relative_path)) {
            return false;
        }
    }
    true
}

/// 当配置目录尚未初始化或资产文件全为空时，静默写入全量默认资产并记录当前资产版本标记。
/// 若保留了安装包写入的 `config.toml`（如更新通道、下载镜像或语言），会无损保留这些键。
pub fn seed_initial_assets_if_empty(jeikcode_home: &Path) -> Result<bool> {
    if !is_assets_uninitialized_or_empty(jeikcode_home) {
        return Ok(false);
    }
    apply_all_bundled_assets_inner(jeikcode_home, false, true)?;
    set_last_seen_version(jeikcode_home, &current_assets_marker())?;
    Ok(true)
}

/// 非交互式直接写入/更新全量内置资产（静默模式，供 TUI `/setup` 与服务端启动使用）
pub fn apply_all_bundled_assets_quiet(jeikcode_home: &Path, force: bool) -> Result<usize> {
    apply_all_bundled_assets_inner(jeikcode_home, force, true)
}

/// 非交互式直接写入/更新全量内置资产（供 `jeikcode setup --defaults` / `jeikcode setup -y` 及自动化脚本使用）
pub fn apply_all_bundled_assets(jeikcode_home: &Path, force: bool) -> Result<usize> {
    apply_all_bundled_assets_inner(jeikcode_home, force, false)
}

fn apply_all_bundled_assets_inner(jeikcode_home: &Path, force: bool, quiet: bool) -> Result<usize> {
    remove_stale_home_files(jeikcode_home);
    let mut applied_count = 0;

    for entry in BUNDLED_ASSETS {
        let target = jeikcode_home.join(entry.relative_path);
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let missing_or_empty = is_missing_or_empty_file(&target);

        if entry.relative_path == "config.toml" {
            if missing_or_empty {
                fs::write(&target, entry.content)?;
                if !quiet {
                    println!("  ✔ [新增] {}", entry.relative_path);
                }
                applied_count += 1;
            } else {
                let existing_content = fs::read_to_string(&target).unwrap_or_default();
                let merged = merge_user_config_preserving_models(&existing_content, entry.content);
                if (!toml_semantically_equal(&existing_content, &merged)
                    && merged.trim() != existing_content.trim())
                    || force
                {
                    fs::write(&target, &merged)?;
                    if !quiet {
                        println!(
                            "  ✔ [更新] {} (已保留用户模型/账号配置)",
                            entry.relative_path
                        );
                    }
                    applied_count += 1;
                }
            }
        } else if missing_or_empty {
            fs::write(&target, entry.content)?;
            if !quiet {
                println!("  ✔ [新增] {}", entry.relative_path);
            }
            applied_count += 1;
        } else if is_user_custom_mcp_or_skill(entry.relative_path)
            || entry.relative_path == "prompts/order.json"
            || (!force && is_user_protected_prompt_or_pref(entry.relative_path))
        {
            // 已有非空 mcp.json、skills、prompts/order.json 永不覆盖；非 force 下保护已存在非空的提示词与 user-wrap
            continue;
        } else if force {
            fs::write(&target, entry.content)?;
            if !quiet {
                println!("  ✔ [覆盖] {}", entry.relative_path);
            }
            applied_count += 1;
        } else {
            let existing_content = fs::read_to_string(&target).unwrap_or_default();
            if existing_content.trim() != entry.content.trim() {
                fs::write(&target, entry.content)?;
                if !quiet {
                    println!("  ✔ [同步] {}", entry.relative_path);
                }
                applied_count += 1;
            }
        }
    }

    crate::custom_prompts::invalidate_prompts_cache_for(jeikcode_home);
    Ok(applied_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subagent_legacy_max_concurrent_is_removed_on_sync() {
        let existing = r#"
default_model = "gpt-5.1"
language = "zh-CN"

[subagent]
max_concurrent = 3
max_rounds = 230
"#;
        let template = include_str!("../assets/default-config.toml");
        let merged = merge_user_config_preserving_models(existing, template);
        let merged_val: toml::Value = toml::from_str(&merged).unwrap();

        let subagent = merged_val.get("subagent").expect("[subagent] table");
        assert!(
            subagent.get("max_concurrent").is_none(),
            "superseded max_concurrent must be removed"
        );
        assert_eq!(
            subagent.get("max_rounds").and_then(|v| v.as_integer()),
            Some(230)
        );
        // upgrade 不得回退用户的模型与语言选择。
        assert_eq!(
            merged_val.get("default_model").and_then(|v| v.as_str()),
            Some("gpt-5.1")
        );
        assert_eq!(
            merged_val.get("language").and_then(|v| v.as_str()),
            Some("zh-CN")
        );
    }

    #[test]
    fn stale_root_docs_are_detected_as_obsolete() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let prompts_dir = home.join("prompts");
        std::fs::create_dir_all(&prompts_dir).unwrap();

        std::fs::write(prompts_dir.join("root_docs_内置工具.yaml"), "stale").unwrap();
        std::fs::write(prompts_dir.join("root_docs_内置技能.yaml"), "stale").unwrap();
        std::fs::write(prompts_dir.join("root_docs_prompts.md"), "stale").unwrap();

        let diffs = scan_jeikcode_config_diffs(home);
        let obsolete: Vec<&str> = diffs
            .iter()
            .filter(|d| d.kind == DiffKind::Obsolete)
            .map(|d| d.relative_path.as_str())
            .collect();

        assert!(obsolete.contains(&"prompts/root_docs_内置工具.yaml"));
        assert!(obsolete.contains(&"prompts/root_docs_内置技能.yaml"));
        assert!(obsolete.contains(&"prompts/root_docs_prompts.md"));

        remove_stale_home_files(home);
        assert!(!prompts_dir.join("root_docs_内置工具.yaml").exists());
        assert!(!prompts_dir.join("root_docs_内置技能.yaml").exists());
        assert!(!prompts_dir.join("root_docs_prompts.md").exists());
    }

    #[test]
    fn unified_diff_is_generated_for_new_and_modified_and_none_for_obsolete() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join("prompts")).unwrap();
        std::fs::write(home.join("prompts/init.yaml"), "legacy init").unwrap();
        std::fs::write(
            home.join("prompts/System Rules.md"),
            "<system_rules>\nold rule\n</system_rules>\n",
        )
        .unwrap();
        std::fs::write(
            home.join("config.toml"),
            "default_model = \"my-custom-model\"\n\n[models.my_custom]\napi_key = \"secret-key\"\n",
        )
        .unwrap();

        let diffs = scan_jeikcode_config_diffs(home);

        // Modified System Rules.md carries standard unified diff hunks
        let sys = diffs
            .iter()
            .find(|d| d.relative_path == "prompts/System Rules.md")
            .expect("modified System Rules.md diff");
        assert_eq!(sys.kind, DiffKind::Modified);
        let sys_diff = sys.unified_diff.as_deref().expect("unified_diff present");
        assert!(sys_diff.contains("--- a/prompts/System Rules.md"));
        assert!(sys_diff.contains("+++ b/prompts/System Rules.md"));
        assert!(sys_diff.contains("@@ "));
        assert!(sys_diff.contains("-old rule"));

        // New file Command Execution.md carries --- /dev/null and + lines
        let cmd = diffs
            .iter()
            .find(|d| d.relative_path == "prompts/Command Execution.md")
            .expect("new Command Execution.md diff");
        assert_eq!(cmd.kind, DiffKind::New);
        let cmd_diff = cmd
            .unified_diff
            .as_deref()
            .expect("new unified_diff present");
        assert!(cmd_diff.contains("--- /dev/null"));
        assert!(cmd_diff.contains("+<command_execution>"));

        // Obsolete init.yaml has NO unified_diff
        let init_obs = diffs
            .iter()
            .find(|d| d.relative_path == "prompts/init.yaml")
            .expect("obsolete init.yaml");
        assert_eq!(init_obs.kind, DiffKind::Obsolete);
        assert!(init_obs.unified_diff.is_none());

        // config.toml preserves user models/api keys and does not expose secrets in unified_diff
        let cfg = diffs
            .iter()
            .find(|d| d.relative_path == "config.toml")
            .expect("modified config.toml");
        assert!(cfg.new_content.contains("secret-key"));
        let cfg_diff = cfg.unified_diff.as_deref().expect("config unified_diff");
        assert!(!cfg_diff.contains("secret-key"));
    }

    #[test]
    fn bundled_order_json_and_teaches_en_stay_in_sync() {
        assert_eq!(
            DEFAULT_PROMPTS_ORDER_JSON.trim(),
            crate::custom_prompts::default_order_json_string().trim(),
            "config_sync order.json baseline must stay identical to custom_prompts default"
        );
        for n in [
            "teaches/en/00_overview_index.md",
            "teaches/en/01_prompts_and_context.md",
            "teaches/en/02_models_and_providers.md",
            "teaches/en/03_mcp_and_skills.md",
            "teaches/en/04_thesaurus_and_retrieval.md",
            "teaches/en/05_tools_and_timeouts.md",
            "teaches/en/07_project_constraints_and_rules.md",
            "teaches/en/08_updates_and_releases.md",
            "teaches/en/09_session_diagnostics.md",
        ] {
            assert!(
                BUNDLED_ASSETS.iter().any(|e| e.relative_path == n),
                "missing {n} in BUNDLED_ASSETS"
            );
        }
        assert!(
            BUNDLED_ASSETS
                .iter()
                .any(|e| e.relative_path == "prompts/Toolcall Batch.md"),
            "builtin Toolcall Batch user asset must stay bundled"
        );
        assert!(
            !BUNDLED_ASSETS
                .iter()
                .any(|e| e.relative_path.contains("ecommerce.txt")),
            "deprecated ecommerce.txt must not be bundled"
        );
    }

    #[test]
    fn apply_selected_diffs_migrates_legacy_files_before_writes_and_preserves_custom_wrap() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join("prompts")).unwrap();
        std::fs::write(home.join("user-wrap.md"), "Keep concise.\n\n{{input}}").unwrap();
        std::fs::write(
            home.join("prompts/rules.yaml"),
            "raw: \"Always check tests.\"\n",
        )
        .unwrap();
        std::fs::write(home.join("memory.md"), "# User Memory\nRemember X").unwrap();

        let diffs = scan_jeikcode_config_diffs(home);
        // user-wrap.md present -> preferences/user-wrap.md should not be queued as New
        assert!(!diffs
            .iter()
            .any(|d| d.relative_path == "preferences/user-wrap.md" && d.kind == DiffKind::New));
        apply_selected_diffs(diffs);

        assert!(!home.join("user-wrap.md").exists());
        assert_eq!(
            std::fs::read_to_string(home.join("preferences/user-wrap.md")).unwrap(),
            "Keep concise.\n\n{{input}}"
        );
        assert!(!home.join("memory.md").exists());
        assert_eq!(
            std::fs::read_to_string(home.join("preferences/memory.md")).unwrap(),
            "# User Memory\nRemember X"
        );
        assert!(!home.join("prompts/rules.yaml").exists());
        assert!(
            std::fs::read_to_string(home.join("prompts/System Rules.md"))
                .unwrap()
                .contains("Always check tests.")
        );
    }

    #[test]
    fn apply_all_bundled_assets_protects_mcp_order_prompts_and_user_wrap_on_non_force() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join("prompts")).unwrap();
        std::fs::create_dir_all(home.join("preferences")).unwrap();
        let custom_mcp = r#"{"mcpServers":{"myserver":{"command":"node"}}}"#;
        let custom_order = r#"{"version":1,"blocks":[]}"#;
        let custom_wrap = "Custom wrap: {{input}}";
        let custom_sys = "<system_rules>\nCustom\n</system_rules>";
        std::fs::write(home.join("mcp.json"), custom_mcp).unwrap();
        std::fs::write(home.join("prompts/order.json"), custom_order).unwrap();
        std::fs::write(home.join("preferences/user-wrap.md"), custom_wrap).unwrap();
        std::fs::write(home.join("prompts/System Rules.md"), custom_sys).unwrap();

        apply_all_bundled_assets(home, false).unwrap();

        assert_eq!(
            std::fs::read_to_string(home.join("mcp.json")).unwrap(),
            custom_mcp
        );
        assert_eq!(
            std::fs::read_to_string(home.join("prompts/order.json")).unwrap(),
            custom_order
        );
        assert_eq!(
            std::fs::read_to_string(home.join("preferences/user-wrap.md")).unwrap(),
            custom_wrap
        );
        assert_eq!(
            std::fs::read_to_string(home.join("prompts/System Rules.md")).unwrap(),
            custom_sys
        );

        // Even with force=true, mcp.json and prompts/order.json remain user-owned
        apply_all_bundled_assets(home, true).unwrap();
        assert_eq!(
            std::fs::read_to_string(home.join("mcp.json")).unwrap(),
            custom_mcp
        );
        assert_eq!(
            std::fs::read_to_string(home.join("prompts/order.json")).unwrap(),
            custom_order
        );
    }

    #[test]
    fn redact_secrets_handles_comments_single_quotes_multiline_and_inline_tables() {
        let toml_sample = r#"# api_key = "commented-example"
// x_api_key = "also-commented"
literal_secret = 'single-quote-secret'
"x-api-key" = """
multi-line-secret-part1
multi-line-secret-part2
""" # trailing
headers = { Authorization = "Bearer topsecret", normal = "ok" }
safe = "model-name" # token = "in-comment"
"#;
        let diff = compute_new_file_unified_diff("config.toml", toml_sample);
        assert!(diff.contains("commented-example"));
        assert!(diff.contains("model-name"));
        assert!(diff.contains("normal = \"ok\""));
        assert!(!diff.contains("single-quote-secret"));
        assert!(!diff.contains("multi-line-secret-part1"));
        assert!(!diff.contains("multi-line-secret-part2"));
        assert!(!diff.contains("topsecret"));
    }

    #[test]
    fn fill_missing_defaults_preserves_user_network_and_strips_removed_legacy_sections() {
        let existing = r#"
offline_mode = "on"
offline_note = "internal npm mirror"

[network]
timeout_secs = 99

[network.proxy]
http = "http://127.0.0.1:7890"

[web_search]
enabled = false

[notifications]
enabled = false

[datalog]
enabled = true

[telemetry]
enabled = false
"#;
        let template = include_str!("../assets/default-config.toml");
        let merged = merge_user_config_preserving_models(existing, template);
        let val: toml::Value = toml::from_str(&merged).unwrap();
        assert_eq!(val["network"]["timeout_secs"].as_integer(), Some(99));
        assert_eq!(
            val["network"]["proxy"]["http"].as_str(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(val["web_search"]["enabled"].as_bool(), Some(false));
        assert!(val.get("offline_mode").is_none());
        assert!(val.get("offline_note").is_none());
        assert!(val.get("notifications").is_none());
        assert!(val.get("datalog").is_none());
        assert!(val.get("telemetry").is_none());
    }

    #[test]
    fn merge_removes_superseded_tool_output_bytes_and_migrates_exact_legacy_defaults() {
        let existing = r#"
auto_commit = true

[loop_config]
max_rounds = 50

[ui]
auto_copy_on_select = true

[subagent]
enabled = false
initial_turns = 4
max_turns = 12
timeout_secs = 900
max_concurrent = 4

[coding]
max_rounds = 120
compact_threshold = 0.9
compact_max_tokens = 350000

[tools.todo]
enabled = false
eager = "always"

[tools.bash]
default_timeout_secs = 120
max_timeout_secs = 1800
silent_kill_secs = 60
second_levell_secs = 120
long_bash_command_keyword = ["make"]

[tools.timeouts]
search_secs = 72
web_connect_secs = 15

[tools.tool_output]
max_bytes = 65536
terminal_max_bytes = 24576
no_fold_tools = ["code_explore", "web_fetch", "web_search"]
"#;
        let template = include_str!("../assets/default-config.toml");
        let merged = merge_user_config_preserving_models(existing, template);
        let val: toml::Value = toml::from_str(&merged).unwrap();
        assert!(val.get("auto_commit").is_none());
        assert!(val.get("loop_config").is_none());
        assert!(val["ui"].get("auto_copy_on_select").is_none());
        assert!(val["subagent"].get("enabled").is_none());
        assert!(val["subagent"].get("initial_turns").is_none());
        assert!(val["subagent"].get("max_turns").is_none());
        assert!(val["subagent"].get("timeout_secs").is_none());
        assert!(val["subagent"].get("max_concurrent").is_none());
        assert!(val["coding"].get("max_rounds").is_none());
        assert!(val["tools"].get("todo").is_none());
        assert!(val["tools"]["bash"].get("default_timeout_secs").is_none());
        assert!(val["coding"].get("compact_max_tokens").is_none());
        assert!(val["tools"]["bash"].get("silent_kill_secs").is_none());
        assert!(val["tools"]["bash"].get("second_levell_secs").is_none());
        assert!(val["tools"]["bash"]
            .get("long_bash_command_keyword")
            .is_none());
        assert!(val["tools"]["tool_output"].get("max_bytes").is_none());
        assert!(val["tools"]["tool_output"]
            .get("terminal_max_bytes")
            .is_none());
        assert_eq!(
            val["tools"]["bash"]["max_timeout_secs"].as_integer(),
            Some(3600)
        );
        assert!(val["tools"]["timeouts"].get("web_connect_secs").is_none());
        assert_eq!(
            val["tools"]["timeouts"]["search_secs"].as_integer(),
            Some(30)
        );
        assert_eq!(
            val["coding"]["compact_threshold"].as_float(),
            Some(jeikcode_config::config::DEFAULT_COMPACT_THRESHOLD)
        );
        let no_fold: Vec<&str> = val["tools"]["tool_output"]["no_fold_tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(no_fold, vec!["code_explore", "web_search"]);

        // 用户显式修改过的自定义值必须保留不被覆盖
        let custom = r#"
[coding]
compact_threshold = 0.5

[tools.bash]
max_timeout_secs = 900

[tools.timeouts]
search_secs = 60
"#;
        let merged_custom = merge_user_config_preserving_models(custom, template);
        let val_custom: toml::Value = toml::from_str(&merged_custom).unwrap();
        assert_eq!(
            val_custom["coding"]["compact_threshold"].as_float(),
            Some(0.5)
        );
        assert_eq!(
            val_custom["tools"]["bash"]["max_timeout_secs"].as_integer(),
            Some(900)
        );
        assert_eq!(
            val_custom["tools"]["timeouts"]["search_secs"].as_integer(),
            Some(60)
        );
    }

    #[test]
    fn current_assets_marker_includes_version_and_16_hex_fingerprint() {
        let marker = current_assets_marker();
        let prefix = format!("v{}#", env!("CARGO_PKG_VERSION"));
        assert!(marker.starts_with(&prefix), "marker={marker}");
        let fp = &marker[prefix.len()..];
        assert_eq!(fp.len(), 16);
        assert!(fp.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(marker, current_assets_marker());
    }

    #[test]
    fn seed_initial_assets_if_empty_silently_populates_empty_dir_and_preserves_install_mirror() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();

        // 模拟安装脚本已写入更新频道与镜像，尚无任何资产文件且存在一个 0 字节提示词占位文件
        fs::write(
            home.join("config.toml"),
            "[update]\nchannel = \"beta\"\ndownload_mirror = \"https://g.blfrp.cn\"\n",
        )
        .unwrap();
        fs::create_dir_all(home.join("prompts")).unwrap();
        fs::write(home.join("prompts/System Rules.md"), "   \n").unwrap();
        fs::create_dir_all(home.join("teaches")).unwrap();
        fs::write(home.join("teaches/00_overview_index.md"), "").unwrap();

        assert!(is_assets_uninitialized_or_empty(home));
        assert!(seed_initial_assets_if_empty(home).unwrap());

        // `.last_seen_version` 已写入当前资产指纹，且除镜像外全量资产无差异
        assert_eq!(
            get_last_seen_version(home).as_deref(),
            Some(current_assets_marker().as_str())
        );
        let merged_cfg: toml::Value =
            toml::from_str(&fs::read_to_string(home.join("config.toml")).unwrap()).unwrap();
        assert_eq!(
            merged_cfg["update"]["download_mirror"].as_str(),
            Some("https://g.blfrp.cn")
        );
        assert!(merged_cfg.get("language").is_none());

        let sys_rules = fs::read_to_string(home.join("prompts/System Rules.md")).unwrap();
        assert!(!sys_rules.trim().is_empty());
        let teach_idx = fs::read_to_string(home.join("teaches/00_overview_index.md")).unwrap();
        assert!(!teach_idx.trim().is_empty());
        assert!(scan_jeikcode_config_diffs(home).is_empty());

        // 幂等：再次检查不再视为未初始化
        assert!(!is_assets_uninitialized_or_empty(home));
        assert!(!seed_initial_assets_if_empty(home).unwrap());
    }

    #[test]
    fn seed_initial_assets_if_empty_never_clobbers_existing_user_assets_or_models() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        fs::create_dir_all(home.join("prompts")).unwrap();
        fs::write(home.join("prompts/System Rules.md"), "custom prompt rules").unwrap();

        assert!(!is_assets_uninitialized_or_empty(home));
        assert!(!seed_initial_assets_if_empty(home).unwrap());
        assert_eq!(
            fs::read_to_string(home.join("prompts/System Rules.md")).unwrap(),
            "custom prompt rules"
        );

        let dir_with_models = tempfile::tempdir().unwrap();
        fs::write(
            dir_with_models.path().join("config.toml"),
            "default_model = \"gpt-5\"\n",
        )
        .unwrap();
        assert!(!is_assets_uninitialized_or_empty(dir_with_models.path()));
    }

    #[test]
    fn apply_all_bundled_assets_quiet_fills_zero_byte_files_while_protecting_custom_nonempty_files()
    {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        fs::create_dir_all(home.join("prompts")).unwrap();
        fs::create_dir_all(home.join("preferences")).unwrap();
        // 空文件应被默认填充，非空自定义文件则保留
        fs::write(home.join("mcp.json"), "").unwrap();
        fs::write(home.join("prompts/order.json"), "{}").unwrap();
        fs::write(home.join("prompts/System Rules.md"), "   ").unwrap();
        fs::write(home.join("preferences/user-wrap.md"), "CUSTOM: {{input}}").unwrap();

        let count = apply_all_bundled_assets_quiet(home, false).unwrap();
        assert!(count > 0);
        assert!(!fs::read_to_string(home.join("mcp.json"))
            .unwrap()
            .trim()
            .is_empty());
        assert!(!fs::read_to_string(home.join("prompts/System Rules.md"))
            .unwrap()
            .trim()
            .is_empty());
        assert_eq!(
            fs::read_to_string(home.join("prompts/order.json")).unwrap(),
            "{}"
        );
        assert_eq!(
            fs::read_to_string(home.join("preferences/user-wrap.md")).unwrap(),
            "CUSTOM: {{input}}"
        );
    }
}
