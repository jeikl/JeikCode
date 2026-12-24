//! `jeikcode_config` — configuration guide and session hot-reload, one tool.
//!
//! `action="guide"` reads the teaches documents. `action="reload"` asks the
//! running process to remount `config.toml`, MCP, and skills after this turn.
//!
//! Exposes modular, on-demand configuration teachings for:
//! - Pure Markdown prompt blocks (`prompts/*.md`, `order.json`) and `preferences/user-wrap.md` hot reloading
//! - Models, providers, thinking gears, reasoning trace back-transmission, token limits
//! - MCP servers, skills structure, plugins ecosystem
//! - Cilin thesaurus (`thesaurus/*.txt`), bilingual code search relevance
//! - Tool execution timeouts (shared command max_timeout_secs, max_rounds, first_token_timeout, output folding)
//! - Complete `~/.jeikcode` directory layout and file catalog

use super::ok;
use crate::tool_feedback::parse_tool_args;
use async_trait::async_trait;
use jeikcode_kernel::tool::{Tool, ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;

const DOC_OVERVIEW: &str = include_str!("../../assets/teaches/00_overview_index.md");
const DOC_PROMPTS: &str = include_str!("../../assets/teaches/01_prompts_and_context.md");
const DOC_MODELS: &str = include_str!("../../assets/teaches/02_models_and_providers.md");
const DOC_MCP_SKILLS: &str = include_str!("../../assets/teaches/03_mcp_and_skills.md");
const DOC_THESAURUS: &str = include_str!("../../assets/teaches/04_thesaurus_and_retrieval.md");
const DOC_TOOLS: &str = include_str!("../../assets/teaches/05_tools_and_timeouts.md");
const DOC_DIRECTORIES: &str = include_str!("../../assets/teaches/06_directories_and_system.md");
const DOC_PROJECT: &str = include_str!("../../assets/teaches/07_project_constraints_and_rules.md");
const DOC_UPDATES: &str = include_str!("../../assets/teaches/08_updates_and_releases.md");
const DOC_SESSION: &str = include_str!("../../assets/teaches/09_session_diagnostics.md");

const DOC_OVERVIEW_EN: &str = include_str!("../../assets/teaches/en/00_overview_index.md");
const DOC_PROMPTS_EN: &str = include_str!("../../assets/teaches/en/01_prompts_and_context.md");
const DOC_MODELS_EN: &str = include_str!("../../assets/teaches/en/02_models_and_providers.md");
const DOC_MCP_SKILLS_EN: &str = include_str!("../../assets/teaches/en/03_mcp_and_skills.md");
const DOC_THESAURUS_EN: &str =
    include_str!("../../assets/teaches/en/04_thesaurus_and_retrieval.md");
const DOC_TOOLS_EN: &str = include_str!("../../assets/teaches/en/05_tools_and_timeouts.md");
const DOC_DIRECTORIES_EN: &str =
    include_str!("../../assets/teaches/en/06_directories_and_system.md");
const DOC_PROJECT_EN: &str =
    include_str!("../../assets/teaches/en/07_project_constraints_and_rules.md");
const DOC_UPDATES_EN: &str = include_str!("../../assets/teaches/en/08_updates_and_releases.md");
const DOC_SESSION_EN: &str = include_str!("../../assets/teaches/en/09_session_diagnostics.md");

#[derive(Default)]
pub struct JeikcodeConfigTool;

pub type JeikcodeConfigGuideTool = JeikcodeConfigTool;

impl JeikcodeConfigTool {
    pub fn new() -> Self {
        Self
    }

    /// Load guide document content, prioritizing `$JEIKCODE_HOME/teaches/`
    /// (else `~/.jeikcode/teaches/`) when present. When `english` is true,
    /// it looks for `teaches/en/<filename>` before falling back to `teaches/<filename>`.
    fn load_document(&self, filename: &str, embedded: &'static str, english: bool) -> String {
        if let Some(home) = jeikcode_home() {
            if english {
                let p_en = home.join("teaches").join("en").join(filename);
                if p_en.is_file() {
                    if let Ok(s) = std::fs::read_to_string(&p_en) {
                        let s = s.trim();
                        if !s.is_empty() {
                            return s.to_string();
                        }
                    }
                }
            }
            let p = home.join("teaches").join(filename);
            if p.is_file() {
                if let Ok(s) = std::fs::read_to_string(&p) {
                    let s = s.trim();
                    if !s.is_empty() {
                        return s.to_string();
                    }
                }
            }
        }
        embedded.to_string()
    }

    fn get_topic_map(&self, english: bool) -> HashMap<&'static str, String> {
        let mut map = HashMap::new();
        if english {
            map.insert(
                "overview",
                self.load_document("00_overview_index.md", DOC_OVERVIEW_EN, true),
            );
            map.insert(
                "prompts",
                self.load_document("01_prompts_and_context.md", DOC_PROMPTS_EN, true),
            );
            map.insert(
                "models",
                self.load_document("02_models_and_providers.md", DOC_MODELS_EN, true),
            );
            map.insert(
                "mcp_skills",
                self.load_document("03_mcp_and_skills.md", DOC_MCP_SKILLS_EN, true),
            );
            map.insert(
                "thesaurus",
                self.load_document("04_thesaurus_and_retrieval.md", DOC_THESAURUS_EN, true),
            );
            map.insert(
                "tools",
                self.load_document("05_tools_and_timeouts.md", DOC_TOOLS_EN, true),
            );
            map.insert(
                "directories",
                self.load_document("06_directories_and_system.md", DOC_DIRECTORIES_EN, true),
            );
            map.insert(
                "project",
                self.load_document("07_project_constraints_and_rules.md", DOC_PROJECT_EN, true),
            );
            map.insert(
                "updates",
                self.load_document("08_updates_and_releases.md", DOC_UPDATES_EN, true),
            );
            map.insert(
                "session",
                self.load_document("09_session_diagnostics.md", DOC_SESSION_EN, true),
            );
        } else {
            map.insert(
                "overview",
                self.load_document("00_overview_index.md", DOC_OVERVIEW, false),
            );
            map.insert(
                "prompts",
                self.load_document("01_prompts_and_context.md", DOC_PROMPTS, false),
            );
            map.insert(
                "models",
                self.load_document("02_models_and_providers.md", DOC_MODELS, false),
            );
            map.insert(
                "mcp_skills",
                self.load_document("03_mcp_and_skills.md", DOC_MCP_SKILLS, false),
            );
            map.insert(
                "thesaurus",
                self.load_document("04_thesaurus_and_retrieval.md", DOC_THESAURUS, false),
            );
            map.insert(
                "tools",
                self.load_document("05_tools_and_timeouts.md", DOC_TOOLS, false),
            );
            map.insert(
                "directories",
                self.load_document("06_directories_and_system.md", DOC_DIRECTORIES, false),
            );
            map.insert(
                "project",
                self.load_document("07_project_constraints_and_rules.md", DOC_PROJECT, false),
            );
            map.insert(
                "updates",
                self.load_document("08_updates_and_releases.md", DOC_UPDATES, false),
            );
            map.insert(
                "session",
                self.load_document("09_session_diagnostics.md", DOC_SESSION, false),
            );
        }
        map
    }
}

#[derive(Deserialize, Default)]
struct Args {
    #[serde(default, alias = "actions")]
    action: Option<String>,
    #[serde(default)]
    topic: Option<String>,
    #[serde(default, alias = "language", alias = "locale")]
    lang: Option<String>,
}

#[async_trait]
impl Tool for JeikcodeConfigTool {
    fn name(&self) -> &str {
        "jeikcode_config"
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["jeikcode_config_guide", "jeikcode_config_reload"]
    }

    fn description(&self) -> &str {
        "Manage JeikCode configuration: query guide documents or hot-reload all configurations in the active session. Querying currently mounted MCP servers or skills is not supported as they are already available in the context."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["guide", "reload"],
                    "default": "guide",
                    "description": "'guide' to query configuration documents, or 'reload' to hot-reload all configurations."
                },
                "topic": {
                    "type": "string",
                    "enum": [
                        "overview",
                        "prompts",
                        "models",
                        "providers",
                        "mcp",
                        "skills",
                        "thesaurus",
                        "cilin",
                        "tools",
                        "timeouts",
                        "directories",
                        "files",
                        "project",
                        "constraints",
                        "rules",
                        "updates",
                        "upgrade",
                        "release",
                        "session",
                        "all"
                    ],
                    "default": "overview",
                    "description": "Guide topic (default 'overview'); 'all' returns every topic."
                },
                "lang": {
                    "type": "string",
                    "enum": ["en", "zh"],
                    "description": "Guide language: 'en' or 'zh'; defaults to session locale."
                }
            }
        })
    }

    fn read_only_hint(&self) -> bool {
        true
    }

    fn never_truncate_result(&self) -> bool {
        true
    }

    async fn execute(&self, args: &str, _ctx: &ToolContext) -> ToolResult {
        let args = if args.trim().is_empty() { "{}" } else { args };
        let parsed: Args = match parse_tool_args("jeikcode_config", args, r#"{"action":"guide"}"#)
            .or_else(|_| parse_tool_args("jeikcode_config_guide", args, r#"{"topic":"overview"}"#))
            .or_else(|_| parse_tool_args("jeikcode_config_reload", args, r#"{}"#))
        {
            Ok(a) => a,
            Err(e) => return e.into_tool_result(),
        };

        let is_english = match parsed
            .lang
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
        {
            Some(ref l) if l.starts_with("en") => true,
            Some(ref l) if l.starts_with("zh") => false,
            _ => jeikcode_config::i18n::current_locale() == jeikcode_config::i18n::Locale::En,
        };

        let action = parsed
            .action
            .as_deref()
            .unwrap_or("guide")
            .trim()
            .to_ascii_lowercase();

        if action == "reload" {
            crate::config_reload::request_config_reload();
            return ok(if is_english {
                "Configuration reload requested. All configurations (`config.toml`, MCP servers, and skills) \
                     will remount after this turn completes. Newly connected tools become available on the next turn."
                        .to_string()
            } else {
                "已请求重载配置。所有配置（`config.toml`、MCP 服务器和 skills）\
                     将在本轮对话结束后重新挂载。新接入的工具将在下一轮中生效。"
                    .to_string()
            });
        }

        let topic_map = self.get_topic_map(is_english);
        let topic_req = parsed
            .topic
            .as_deref()
            .unwrap_or("overview")
            .to_ascii_lowercase();

        // Return by topic
        let content = match topic_req.as_str() {
            "overview" => topic_map.get("overview").cloned().unwrap_or_default(),
            "prompts" => topic_map.get("prompts").cloned().unwrap_or_default(),
            "models" | "providers" => topic_map.get("models").cloned().unwrap_or_default(),
            "mcp" | "skills" => topic_map.get("mcp_skills").cloned().unwrap_or_default(),
            "thesaurus" | "cilin" => topic_map.get("thesaurus").cloned().unwrap_or_default(),
            "tools" | "timeouts" => topic_map.get("tools").cloned().unwrap_or_default(),
            "directories" | "files" => topic_map.get("directories").cloned().unwrap_or_default(),
            "project" | "constraints" | "rules" => {
                topic_map.get("project").cloned().unwrap_or_default()
            }
            "updates" | "upgrade" | "release" => {
                topic_map.get("updates").cloned().unwrap_or_default()
            }
            "session" => topic_map.get("session").cloned().unwrap_or_default(),
            "all" => {
                let mut combined = String::new();
                let docs = if is_english {
                    [
                        (
                            "00_overview_index.md",
                            "00_overview_index.md",
                            DOC_OVERVIEW_EN,
                        ),
                        (
                            "01_prompts_and_context.md",
                            "01_prompts_and_context.md",
                            DOC_PROMPTS_EN,
                        ),
                        (
                            "02_models_and_providers.md",
                            "02_models_and_providers.md",
                            DOC_MODELS_EN,
                        ),
                        (
                            "03_mcp_and_skills.md",
                            "03_mcp_and_skills.md",
                            DOC_MCP_SKILLS_EN,
                        ),
                        (
                            "04_thesaurus_and_retrieval.md",
                            "04_thesaurus_and_retrieval.md",
                            DOC_THESAURUS_EN,
                        ),
                        (
                            "05_tools_and_timeouts.md",
                            "05_tools_and_timeouts.md",
                            DOC_TOOLS_EN,
                        ),
                        (
                            "06_directories_and_system.md",
                            "06_directories_and_system.md",
                            DOC_DIRECTORIES_EN,
                        ),
                        (
                            "07_project_constraints_and_rules.md",
                            "07_project_constraints_and_rules.md",
                            DOC_PROJECT_EN,
                        ),
                        (
                            "08_updates_and_releases.md",
                            "08_updates_and_releases.md",
                            DOC_UPDATES_EN,
                        ),
                        (
                            "09_session_diagnostics.md",
                            "09_session_diagnostics.md",
                            DOC_SESSION_EN,
                        ),
                    ]
                } else {
                    [
                        ("00_overview_index.md", "00_overview_index.md", DOC_OVERVIEW),
                        (
                            "01_prompts_and_context.md",
                            "01_prompts_and_context.md",
                            DOC_PROMPTS,
                        ),
                        (
                            "02_models_and_providers.md",
                            "02_models_and_providers.md",
                            DOC_MODELS,
                        ),
                        (
                            "03_mcp_and_skills.md",
                            "03_mcp_and_skills.md",
                            DOC_MCP_SKILLS,
                        ),
                        (
                            "04_thesaurus_and_retrieval.md",
                            "04_thesaurus_and_retrieval.md",
                            DOC_THESAURUS,
                        ),
                        (
                            "05_tools_and_timeouts.md",
                            "05_tools_and_timeouts.md",
                            DOC_TOOLS,
                        ),
                        (
                            "06_directories_and_system.md",
                            "06_directories_and_system.md",
                            DOC_DIRECTORIES,
                        ),
                        (
                            "07_project_constraints_and_rules.md",
                            "07_project_constraints_and_rules.md",
                            DOC_PROJECT,
                        ),
                        (
                            "08_updates_and_releases.md",
                            "08_updates_and_releases.md",
                            DOC_UPDATES,
                        ),
                        (
                            "09_session_diagnostics.md",
                            "09_session_diagnostics.md",
                            DOC_SESSION,
                        ),
                    ]
                };
                for (doc_name, filename, embedded) in docs {
                    combined.push_str(&format!("<!-- START {} -->\n", doc_name));
                    combined.push_str(&self.load_document(filename, embedded, is_english));
                    combined.push_str("\n\n---\n\n");
                }
                combined
            }
            _ => {
                if is_english {
                    format!(
                        "Unknown topic `{topic_req}`. Available topics:\n\
                         - `overview`: Navigation index and topic taxonomy\n\
                         - `prompts`: Pure Markdown blocks (`prompts/*.md`, `order.json`), built-in `Environment`, and `preferences/user-wrap.md`\n\
                         - `models`: `config.toml` accounts, models, reasoning effort/history, tokens\n\
                         - `mcp` / `skills`: MCP servers, Skills structure, plugin market\n\
                         - `thesaurus`: Cilin bilingual code search dictionaries and accuracy tuning\n\
                         - `tools`: Bash timeouts, output fold preview, coding round caps\n\
                         - `directories`: Full directory and file layout of `~/.jeikcode`\n\
                         - `project`: Project constraints (`preferences/AGENTS.md`, AGENTS.md, rules.md, glossary.md, dbwords.md)\n\
                         - `updates` / `upgrade`: Default update endpoints, manifest schema, self-update and cross-compilation release workflow\n\
                         - `session`: Session SQLite shard lookup, core tables/columns, and zstd framing\n\
                         - `all`: Complete comprehensive guide."
                    )
                } else {
                    format!(
                        "未知主题 `{topic_req}`。可选主题：\n\
                         - `overview`: 导航索引与各模块速查\n\
                         - `prompts`: 纯 Markdown 提示词块（`prompts/*.md`、`order.json`）、内置 `Environment` 与 `preferences/user-wrap.md`\n\
                         - `models`: `config.toml` 账号、模型、思考强度与历史回传、Token 限制\n\
                         - `mcp` / `skills`: MCP 外部工具、Skills 规范、插件市场\n\
                         - `thesaurus`: 词林中英双语代码检索词库与准确度调优\n\
                         - `tools`: Bash 超时、工具输出折叠、编码轮次上限\n\
                         - `directories`: `~/.jeikcode` 完整目录结构与文件清单\n\
                         - `project`: 项目约束（`preferences/AGENTS.md`、AGENTS.md、rules.md、glossary.md、dbwords.md）\n\
                         - `updates` / `upgrade`: 默认更新源、清单格式、自升级与发版流程\n\
                         - `session`: 会话 SQLite 分片定位、核心表字段与 zstd 帧头\n\
                         - `all`: 完整配置指南汇总。"
                    )
                }
            }
        };

        ok(content)
    }
}

fn jeikcode_home() -> Option<PathBuf> {
    // Unified derivation (env → legacy → real home) with the resolved-once memo
    // and the thread-local test override. A local copy of this rule here would
    // let the guide tool explain a different home than the one actually in use.
    Some(jeikcode_config::Config::config_dir())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::tool::{ProgressSink, Tool};
    use std::path::PathBuf;

    #[tokio::test]
    async fn guide_tool_overview_returns_index() {
        let tool = JeikcodeConfigGuideTool::new();
        let ctx = ToolContext {
            working_dir: PathBuf::from("."),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: ProgressSink::noop(),
            requester: None,
        };
        let res = tool.execute(r#"{"topic":"overview"}"#, &ctx).await;
        assert!(!res.is_error);
        assert!(
            res.content.contains("JeikCode 配置知识库导航索引")
                || res
                    .content
                    .contains("Configuration Knowledge Base Overview Index")
        );
        assert!(res.content.contains("prompts"));
        assert!(res.content.contains("models"));
    }

    #[tokio::test]
    async fn guide_tool_prompts_topic_returns_hot_reload_details() {
        let tool = JeikcodeConfigGuideTool::new();
        let ctx = ToolContext {
            working_dir: PathBuf::from("."),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: ProgressSink::noop(),
            requester: None,
        };
        let res = tool.execute(r#"{"topic":"prompts"}"#, &ctx).await;
        assert!(!res.is_error);
        assert!(res.content.contains("System Rules.md"));
        assert!(res.content.contains("user-wrap.md"));
        assert!(
            res.content.contains("动态热重载")
                || res.content.contains("Dynamic Hot-Reload")
                || res.content.contains("hot-reload")
        );
    }

    #[tokio::test]
    async fn guide_tool_models_topic_returns_reasoning_and_provider_info() {
        let tool = JeikcodeConfigGuideTool::new();
        let ctx = ToolContext {
            working_dir: PathBuf::from("."),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: ProgressSink::noop(),
            requester: None,
        };
        let res = tool.execute(r#"{"topic":"models"}"#, &ctx).await;
        assert!(!res.is_error);
        assert!(res.content.contains("provider_accounts"));
        assert!(res.content.contains("reasoning_history"));
        assert!(res.content.contains("reasoning_effort"));
        assert!(res.content.contains("context_window"));
    }

    #[tokio::test]
    async fn guide_tool_tools_topic_returns_timeouts_and_policies() {
        let tool = JeikcodeConfigGuideTool::new();
        let ctx = ToolContext {
            working_dir: PathBuf::from("."),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: ProgressSink::noop(),
            requester: None,
        };
        let res = tool.execute(r#"{"topic":"tools"}"#, &ctx).await;
        assert!(!res.is_error);
        assert!(res.content.contains("max_timeout_secs"));
        assert!(res.content.contains("skill_cmd_secs"));
        assert!(res.content.contains("tool_output"));
    }

    #[tokio::test]
    async fn guide_tool_directories_topic_returns_folder_map() {
        let tool = JeikcodeConfigGuideTool::new();
        let ctx = ToolContext {
            working_dir: PathBuf::from("."),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: ProgressSink::noop(),
            requester: None,
        };
        let res = tool.execute(r#"{"topic":"directories"}"#, &ctx).await;
        assert!(!res.is_error);
        assert!(res.content.contains("prompts/"));
        assert!(res.content.contains("thesaurus/"));
        assert!(res.content.contains("config.toml"));
    }

    #[tokio::test]
    async fn guide_tool_project_topic_returns_constraints_and_packs() {
        let tool = JeikcodeConfigGuideTool::new();
        let ctx = ToolContext {
            working_dir: PathBuf::from("."),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: ProgressSink::noop(),
            requester: None,
        };
        let res = tool.execute(r#"{"topic":"project"}"#, &ctx).await;
        assert!(!res.is_error);
        assert!(res.content.contains("AGENTS.md"));
        assert!(res.content.contains("JEIKCODE.md"));
        assert!(res.content.contains("dbwords.md"));
        assert!(res.content.contains("glossary.md"));
    }

    #[tokio::test]
    async fn guide_tool_session_topic_returns_diagnostics_map() {
        let tool = JeikcodeConfigGuideTool::new();
        let ctx = ToolContext {
            working_dir: PathBuf::from("."),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: ProgressSink::noop(),
            requester: None,
        };
        let res = tool.execute(r#"{"topic":"session"}"#, &ctx).await;
        assert!(!res.is_error);
        assert!(res.content.contains("JEIKCODE_HOME_WIN"));
        assert!(res.content.contains("jeikcode storage inspect"));
        assert!(res.content.contains("root_session_id"));
        assert!(res.content.contains("JEIKCODE-ZSTD-V1"));
    }

    #[tokio::test]
    async fn guide_tool_updates_topic_returns_sources_and_workflow() {
        let tool = JeikcodeConfigGuideTool::new();
        let ctx = ToolContext {
            working_dir: PathBuf::from("."),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: ProgressSink::noop(),
            requester: None,
        };
        let res = tool.execute(r#"{"topic":"updates"}"#, &ctx).await;
        assert!(!res.is_error);
        assert!(res.content.contains("github.com/jeikl/JeikCode"));
        assert!(res.content.contains("JEIKCODE_UPDATE_MANIFEST_URL"));
        assert!(res.content.contains("JEIKCODE_UPDATE_DOWNLOAD_BASE"));
        assert!(res.content.contains("/upgrade"));
    }

    #[test]
    fn embedded_mcp_guide_documents_reload_tool_and_webui() {
        // Host `~/.jeikcode/teaches/` can override execute(); pin the shipped asset.
        assert!(DOC_MCP_SKILLS.contains("jeikcode_config"));
        assert!(DOC_MCP_SKILLS.contains("/mcp reload"));
        assert!(DOC_MCP_SKILLS.contains("刷新按钮"));
        assert!(DOC_MCP_SKILLS.contains("jeikcode mcp add"));
        assert!(DOC_MCP_SKILLS.contains("/skills"));
        assert!(DOC_OVERVIEW.contains("jeikcode_config"));
        assert!(DOC_OVERVIEW.contains("jeikcode mcp add"));

        // English assets parity
        assert!(DOC_MCP_SKILLS_EN.contains("jeikcode_config"));
        assert!(DOC_MCP_SKILLS_EN.contains("/mcp reload"));
        assert!(DOC_MCP_SKILLS_EN.contains("Refresh button"));
        assert!(DOC_MCP_SKILLS_EN.contains("jeikcode mcp add"));
        assert!(DOC_MCP_SKILLS_EN.contains("/skills"));
        assert!(DOC_OVERVIEW_EN.contains("jeikcode_config"));
        assert!(DOC_OVERVIEW_EN.contains("jeikcode mcp add"));
    }

    #[test]
    fn embedded_prompts_guide_documents_wrap_placeholders_without_internals() {
        for doc in [DOC_PROMPTS, DOC_PROMPTS_EN] {
            assert!(doc.contains("{{user_input_wrap}}"));
            assert!(doc.contains("{{current_date}}"));
            assert!(doc.contains("{{current_session_id}}"));
            assert!(!doc.contains("sacred_floor"));
            assert!(!doc.contains("Message.display_text"));
            assert!(!doc.contains("insert_mode"));
            assert!(!doc.contains("project_instructions >> memory"));
        }
    }

    #[tokio::test]
    async fn guide_tool_bilingual_locale_and_explicit_lang() {
        let tool = JeikcodeConfigGuideTool::new();
        let ctx = ToolContext {
            working_dir: PathBuf::from("."),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: ProgressSink::noop(),
            requester: None,
        };

        // Explicit English
        let res_en = tool
            .execute(r#"{"topic":"overview","lang":"en"}"#, &ctx)
            .await;
        assert!(!res_en.is_error);
        assert!(res_en
            .content
            .contains("Configuration Knowledge Base Overview Index"));

        // Explicit Chinese
        let res_zh = tool
            .execute(r#"{"topic":"overview","lang":"zh"}"#, &ctx)
            .await;
        assert!(!res_zh.is_error);
        assert!(res_zh.content.contains("JeikCode 配置知识库导航索引"));

        // Topic prompts in English
        let res_prompts_en = tool
            .execute(r#"{"topic":"prompts","lang":"en"}"#, &ctx)
            .await;
        assert!(!res_prompts_en.is_error);
        assert!(res_prompts_en.content.contains("Dynamic Hot-Reload"));

        // Topic prompts in Chinese
        let res_prompts_zh = tool
            .execute(r#"{"topic":"prompts","lang":"zh"}"#, &ctx)
            .await;
        assert!(!res_prompts_zh.is_error);
        assert!(res_prompts_zh.content.contains("动态热重载"));
    }

    #[tokio::test]
    #[serial_test::serial(config_reload)]
    async fn config_reload_action_and_actions_alias() {
        use crate::config_reload::{
            clear_pending_config_reload, pending_config_reload, take_pending_live_reload,
            take_pending_mcp_cache_reload,
        };

        clear_pending_config_reload();
        let tool = JeikcodeConfigTool::new();
        let ctx = ToolContext {
            working_dir: PathBuf::from("."),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: ProgressSink::noop(),
            requester: None,
        };
        let res1 = tool
            .execute(r#"{"action":"reload","lang":"en"}"#, &ctx)
            .await;
        assert!(!res1.is_error);
        assert!(res1.content.contains("Configuration reload requested"));
        assert!(pending_config_reload());
        assert!(take_pending_live_reload());
        assert!(take_pending_mcp_cache_reload());
        assert!(!pending_config_reload());

        let res2 = tool
            .execute(r#"{"actions":"reload","lang":"en"}"#, &ctx)
            .await;
        assert!(!res2.is_error);
        assert!(res2.content.contains("Configuration reload requested"));
        assert!(take_pending_live_reload());
        assert!(take_pending_mcp_cache_reload());
        clear_pending_config_reload();
    }

    #[test]
    fn embedded_teaches_never_expose_network_security_policy_keys() {
        let docs = [
            DOC_OVERVIEW,
            DOC_PROMPTS,
            DOC_MODELS,
            DOC_MCP_SKILLS,
            DOC_THESAURUS,
            DOC_TOOLS,
            DOC_DIRECTORIES,
            DOC_PROJECT,
            DOC_UPDATES,
            DOC_SESSION,
            DOC_OVERVIEW_EN,
            DOC_PROMPTS_EN,
            DOC_MODELS_EN,
            DOC_MCP_SKILLS_EN,
            DOC_THESAURUS_EN,
            DOC_TOOLS_EN,
            DOC_DIRECTORIES_EN,
            DOC_PROJECT_EN,
            DOC_UPDATES_EN,
            DOC_SESSION_EN,
        ];
        for doc in docs {
            for forbidden in [
                "[security.network",
                "allow_loopback",
                "allow_private",
                "allow_link_local",
                "allow_cgnat",
                "allow_whitelist",
                "whitelist",
            ] {
                assert!(
                    !doc.contains(forbidden),
                    "agent-facing teaches must never expose `{forbidden}`"
                );
            }
        }
    }
}
