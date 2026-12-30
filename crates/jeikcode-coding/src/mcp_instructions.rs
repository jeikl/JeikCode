use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use jeikcode_capabilities::mcp::McpRegistry;
use jeikcode_kernel::hook::LifecycleHooks;
use jeikcode_kernel::message::Conversation;

pub const MCP_INSTRUCTIONS_HEADER: &str = "<mcp_server_instructions>";

/// Injects the configured MCP server catalog into the frozen user prefix.
/// Server summaries come from local configuration and tool names come from
/// background discovery. Server-provided instructions are not projected.
pub(crate) struct McpInstructionsHook {
    registries: Vec<Arc<McpRegistry>>,
    last_block: Mutex<Option<Option<String>>>,
}

impl McpInstructionsHook {
    pub(crate) fn new(registries: Vec<Arc<McpRegistry>>) -> Self {
        Self {
            registries,
            last_block: Mutex::new(None),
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
        if servers.is_empty() {
            return None;
        }
        Some(format!(
            "{MCP_INSTRUCTIONS_HEADER}\n{}\n</mcp_server_instructions>",
            format_server_catalog(&servers)
        ))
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
            *last = Some(next.clone());
        }
        convo.reconcile_system_block(MCP_INSTRUCTIONS_HEADER, None);
        convo.reconcile_system_block("=== MCP SERVER INSTRUCTIONS ===", None);
        convo.reconcile_system_block("<mcp-server-instructions>", None);
        convo.reconcile_frozen_user_block("=== MCP SERVER INSTRUCTIONS ===", None);
        convo.reconcile_frozen_user_block(MCP_INSTRUCTIONS_HEADER, next);
    }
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
        self.refresh_in_place(convo).await;
    }

    async fn turn_start(&self, convo: &mut Conversation) {
        self.refresh_in_place(convo).await;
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
}
