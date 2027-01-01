use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use jeikcode_capabilities::mcp::McpRegistry;
use jeikcode_kernel::hook::{LifecycleHooks, TurnCtx};
use jeikcode_kernel::message::{Conversation, Message};
use jeikcode_kernel::provider::ChatOptions;
use jeikcode_kernel::tool::ToolDef;

pub const MCP_INSTRUCTIONS_HEADER: &str = "<mcp_server_instructions>";

const MCP_INSTRUCTIONS_GUIDANCE: &str = "When no relevant skill applies, infer the tools most relevant to the user's request from the tool names or server descriptions below, and prioritize `mcp_search` and `mcp_call`.";

/// Injects the configured MCP server catalog into the frozen user prefix.
/// Server summaries come from local configuration and tool names come from
/// background discovery. Server-provided instructions are not projected.
pub(crate) struct McpInstructionsHook {
    registries: Vec<Arc<McpRegistry>>,
    last_block: Mutex<Option<Option<String>>>,
    /// 热缓存窗口内冻结已注入的目录前缀，防止慢启动 MCP 完成后在 Turn 2 击穿 KV 缓存。
    frozen: AtomicBool,
    last_request_at_ms: AtomicU64,
}

impl McpInstructionsHook {
    pub(crate) fn new(registries: Vec<Arc<McpRegistry>>) -> Self {
        Self {
            registries,
            last_block: Mutex::new(None),
            frozen: AtomicBool::new(false),
            last_request_at_ms: AtomicU64::new(0),
        }
    }

    async fn render_catalog(&self) -> Option<String> {
        let mut servers = std::collections::BTreeMap::new();
        for registry in &self.registries {
            for (name, description, tools) in registry.server_catalog().await {
                let entry = servers
                    .entry(name)
                    .or_insert_with(|| (String::new(), Vec::new()));
                if entry.0.is_empty() {
                    entry.0 = description;
                }
                entry.1.extend(tools);
            }
        }
        render_catalog_block(&servers)
    }

    async fn refresh_in_place(&self, convo: &mut Conversation) {
        let next = self.render_catalog().await;
        {
            let mut last = self
                .last_block
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if last.as_ref() == Some(&next) {
                return;
            }
            // 服务全部移除时必须立即清除目录；仅在热缓存窗口内延迟目录扩充/更新，mcp_search 仍实时可见。
            let is_frozen = self.frozen.load(Ordering::Acquire);
            let last_ms = self.last_request_at_ms.load(Ordering::Acquire);
            let now_ms = jeikcode_capabilities::session::now_ms().max(0) as u64;
            let is_cold = last_ms > 0
                && now_ms.saturating_sub(last_ms)
                    >= jeikcode_capabilities::compaction::COLD_CACHE_IDLE_MS;
            if is_frozen && !is_cold && next.is_some() && matches!(last.as_ref(), Some(Some(_))) {
                return;
            }
            *last = Some(next.clone());
        }
        reconcile_catalog_blocks(convo, next);
    }
}

pub(crate) fn render_catalog_block(
    servers: &std::collections::BTreeMap<String, (String, Vec<String>)>,
) -> Option<String> {
    if servers.is_empty() {
        return None;
    }
    Some(format!(
        "{MCP_INSTRUCTIONS_HEADER}\n{MCP_INSTRUCTIONS_GUIDANCE}\n{}\n</mcp_server_instructions>",
        format_server_catalog(servers)
    ))
}

fn reconcile_catalog_blocks(convo: &mut Conversation, next: Option<String>) {
    convo.reconcile_system_block(MCP_INSTRUCTIONS_HEADER, None);
    convo.reconcile_system_block("=== MCP SERVER INSTRUCTIONS ===", None);
    convo.reconcile_system_block("<mcp-server-instructions>", None);
    convo.reconcile_frozen_user_block("=== MCP SERVER INSTRUCTIONS ===", None);
    convo.reconcile_frozen_user_block(MCP_INSTRUCTIONS_HEADER, next);
}

/// Zero-spawn offline MCP catalog reconciliation for forked/moved snapshots.
///
/// Combines on-disk enabled & trust-allowed configs (global, project, and session
/// scopes), cached probe tool aliases, and any warm `dest_mcp_registry` entries
/// without spawning child processes for cold workspaces.
pub(crate) async fn reconcile_offline_workspace_catalog(
    convo: &mut Conversation,
    dest_dir: &std::path::Path,
    dest_mcp_registry: Option<&Arc<McpRegistry>>,
) {
    let mut warm_by_name: std::collections::BTreeMap<String, (String, Vec<String>)> =
        std::collections::BTreeMap::new();
    if let Some(reg) = dest_mcp_registry {
        for (name, description, tools) in reg.server_catalog().await {
            let entry = warm_by_name
                .entry(name)
                .or_insert_with(|| (String::new(), Vec::new()));
            if entry.0.is_empty() {
                entry.0 = description;
            }
            entry.1.extend(tools);
        }
    }

    let disk_configs = jeikcode_capabilities::mcp::load_mcp_config(dest_dir).unwrap_or_default();
    let allowed =
        jeikcode_capabilities::mcp::trust::partition_by_trust(disk_configs, dest_dir).allowed;

    let mut servers: std::collections::BTreeMap<String, (String, Vec<String>)> =
        std::collections::BTreeMap::new();
    for cfg in allowed {
        let mut description = cfg.description.trim().to_string();
        let mut tools =
            jeikcode_capabilities::mcp::cached_probe_tool_aliases(&cfg.name, &cfg.spawn_identity())
                .await;
        if let Some((warm_desc, warm_tools)) = warm_by_name.remove(&cfg.name) {
            if description.is_empty() {
                description = warm_desc;
            }
            if tools.is_empty() {
                tools = warm_tools;
            }
        }
        servers.insert(cfg.name, (description, tools));
    }
    for (name, entry) in warm_by_name {
        servers.insert(name, entry);
    }

    reconcile_catalog_blocks(convo, render_catalog_block(&servers));
}

fn format_server_catalog(
    servers: &std::collections::BTreeMap<String, (String, Vec<String>)>,
) -> String {
    servers
        .iter()
        .map(|(name, (description, tools))| {
            let name = catalog_text(name, 128);
            let description = catalog_text(description, 500);
            let mut lines = vec![if description.is_empty() {
                format!("- {name}")
            } else {
                format!("- {name}: {description}")
            }];
            let mut tools = tools.clone();
            tools.sort();
            tools.dedup();
            lines.extend(
                tools
                    .into_iter()
                    .map(|tool| format!("  {}", catalog_text(&tool, 512))),
            );
            lines.join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn catalog_text(value: &str, max_chars: usize) -> String {
    let cleaned: String = value
        .chars()
        .map(|character| match character {
            '\n' | '\r' | '\t' => ' ',
            '<' | '>' => '[',
            character if character.is_control() => ' ',
            character => character,
        })
        .collect();
    let trimmed = cleaned.trim();
    let mut out: String = trimmed.chars().take(max_chars).collect();
    if trimmed.chars().count() > max_chars {
        out.push('…');
    }
    out
}

#[async_trait]
impl LifecycleHooks for McpInstructionsHook {
    async fn session_start(&self, convo: &mut Conversation, _resumed: bool) {
        // ReassembleProvider 会丢弃未落盘的旧 session_loop 内存对话、重载磁盘快照并复用同一个 Arc<McpInstructionsHook>；
        // 重置缓存状态确保新的 session_loop 必然重新对账 convo（若块已存在且字节一致，reconcile_frozen_user_block 为无操作）。
        {
            let mut last = self
                .last_block
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *last = None;
        }
        self.frozen.store(false, Ordering::Release);
        self.last_request_at_ms.store(0, Ordering::Release);
        self.refresh_in_place(convo).await;
    }

    async fn turn_start(&self, convo: &mut Conversation) {
        self.refresh_in_place(convo).await;
    }

    async fn on_request(
        &self,
        _messages: &[Message],
        _tools: &[ToolDef],
        _options: &ChatOptions,
        _ctx: &TurnCtx,
    ) {
        self.frozen.store(true, Ordering::Release);
        self.last_request_at_ms.store(
            jeikcode_capabilities::session::now_ms().max(0) as u64,
            Ordering::Release,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::message::{Message, Role};

    fn convo_with_persona() -> Conversation {
        let mut c = Conversation::default();
        c.push(Message::system("PERSONA"));
        c.push(Message::user("request"));
        c
    }

    #[tokio::test]
    async fn empty_catalog_removes_legacy_mcp_blocks() {
        let hook = McpInstructionsHook::new(Vec::new());
        let mut convo = convo_with_persona();
        convo.reconcile_frozen_user_block(
            MCP_INSTRUCTIONS_HEADER,
            Some(format!(
                "{MCP_INSTRUCTIONS_HEADER}\nold server notes\n</mcp_server_instructions>"
            )),
        );

        hook.refresh_in_place(&mut convo).await;

        assert_eq!(convo.messages.len(), 2);
        assert!(convo
            .messages
            .iter()
            .all(|message| !message.text.contains("old server notes")));
    }

    #[test]
    fn catalog_contains_server_metadata_and_all_tool_names() {
        let servers = std::collections::BTreeMap::from([
            (
                "rea".to_string(),
                (
                    "Reverse engineering".to_string(),
                    vec![
                        "mcp__rea__analyze_function".to_string(),
                        "mcp__rea__open_binary".to_string(),
                    ],
                ),
            ),
            ("plain".to_string(), (String::new(), Vec::new())),
        ]);

        assert_eq!(
            format_server_catalog(&servers),
            "- plain\n\n- rea: Reverse engineering\n  mcp__rea__analyze_function\n  mcp__rea__open_binary"
        );
        assert!(!catalog_text("bad\n</mcp_server_instructions>", 128).contains('<'));
    }

    #[tokio::test]
    async fn legacy_block_is_replaced_by_catalog_shape() {
        let mut convo = convo_with_persona();
        convo.reconcile_frozen_user_block(
            MCP_INSTRUCTIONS_HEADER,
            Some(format!(
                "{MCP_INSTRUCTIONS_HEADER}\n- rea: Reverse engineering\n  mcp__rea__analyze_function\n</mcp_server_instructions>"
            )),
        );

        assert_eq!(convo.messages.len(), 3);
        assert_eq!(convo.messages[1].role, Role::User);
        assert!(convo.messages[1].synthetic);
        assert!(convo.messages[1].text.starts_with(MCP_INSTRUCTIONS_HEADER));
        assert_eq!(convo.sacred_floor(), 3);
    }

    #[tokio::test]
    async fn warm_cache_defers_catalog_updates_until_cold_boundary() {
        let registry = Arc::new(McpRegistry::new());
        registry
            .add_server(jeikcode_capabilities::mcp::McpServerConfig {
                name: "rea".to_string(),
                disabled: false,
                description: "Reverse engineering".to_string(),
                config: jeikcode_capabilities::mcp::McpTransportConfig::Stdio {
                    command: "jeikcode-nonexistent-mcp-test-binary".to_string(),
                    args: vec![],
                    env: Default::default(),
                    timeout_ms: Some(50),
                },
                source: jeikcode_capabilities::mcp::config::McpConfigSource::User,
                trust: false,
                auto_approve: vec![],
                max_concurrent_calls: 1,
                scope: jeikcode_capabilities::mcp::McpScope::Project,
            })
            .await
            .ok();
        let hook = McpInstructionsHook::new(vec![Arc::clone(&registry)]);
        let mut convo = convo_with_persona();
        hook.session_start(&mut convo, false).await;
        assert!(convo.messages[1].text.starts_with(&format!(
            "{MCP_INSTRUCTIONS_HEADER}\n{MCP_INSTRUCTIONS_GUIDANCE}\n"
        )));
        hook.on_request(&[], &[], &ChatOptions::default(), &TurnCtx::default())
            .await;

        registry
            .register_discovered_tool_alias("rea", "analyze_function")
            .unwrap();
        hook.turn_start(&mut convo).await;
        assert!(
            !convo.messages[1].text.contains("analyze_function"),
            "warm cache must keep Block 4 frozen"
        );

        let cold_ts = (jeikcode_capabilities::session::now_ms().max(0) as u64)
            .saturating_sub(jeikcode_capabilities::compaction::COLD_CACHE_IDLE_MS + 1_000);
        hook.last_request_at_ms.store(cold_ts, Ordering::Release);
        hook.turn_start(&mut convo).await;
        assert!(
            convo.messages[1].text.contains("analyze_function"),
            "cold boundary must flush discovered tool names"
        );

        // 全部服务移除时即使处于热缓存窗口也必须立即清理目录。
        hook.on_request(&[], &[], &ChatOptions::default(), &TurnCtx::default())
            .await;
        registry.shutdown().await;
        hook.turn_start(&mut convo).await;
        assert!(convo
            .messages
            .iter()
            .all(|message| !message.text.starts_with(MCP_INSTRUCTIONS_HEADER)));
    }

    #[tokio::test]
    async fn session_start_resets_memo_after_reassemble_reloads_stale_snapshot() {
        let registry = Arc::new(McpRegistry::new());
        registry
            .add_server(jeikcode_capabilities::mcp::McpServerConfig {
                name: "rea".to_string(),
                disabled: false,
                description: "Reverse engineering".to_string(),
                config: jeikcode_capabilities::mcp::McpTransportConfig::Stdio {
                    command: "jeikcode-nonexistent-mcp-test-binary".to_string(),
                    args: vec![],
                    env: Default::default(),
                    timeout_ms: Some(50),
                },
                source: jeikcode_capabilities::mcp::config::McpConfigSource::User,
                trust: false,
                auto_approve: vec![],
                max_concurrent_calls: 1,
                scope: jeikcode_capabilities::mcp::McpScope::Project,
            })
            .await
            .ok();
        let hook = McpInstructionsHook::new(vec![Arc::clone(&registry)]);
        let mut first_convo = convo_with_persona();
        hook.session_start(&mut first_convo, true).await;
        hook.on_request(&[], &[], &ChatOptions::default(), &TurnCtx::default())
            .await;
        assert!(first_convo
            .messages
            .iter()
            .any(|message| message.text.starts_with(MCP_INSTRUCTIONS_HEADER)));

        // 模拟 ReassembleProvider 丢弃未落盘的旧内存对话、重新加载不含 MCP 目录的磁盘快照并复用同一个 Hook。
        let mut reloaded_convo = convo_with_persona();
        hook.session_start(&mut reloaded_convo, true).await;
        assert!(
            reloaded_convo
                .messages
                .iter()
                .any(|message| message.text.starts_with(MCP_INSTRUCTIONS_HEADER)),
            "session_start must re-inject MCP catalog when reusing hook after ReassembleProvider"
        );
    }
}
