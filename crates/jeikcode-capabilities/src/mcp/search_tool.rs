//! Thin kernel-tool wrappers around MCP discovery and the existing registry call
//! path. External tool schemas are never mounted as standalone kernel tools.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

use jeikcode_kernel::tool::{RiskLevel, Tool, ToolContext, ToolResult};

use super::client::McpToolInfo;
use super::registry::McpRegistry;

const SEARCH_LIMIT: usize = 3;
const CANDIDATE_LIMIT: usize = 10;

#[derive(Clone, Default)]
struct DiscoveredSchemas {
    tools: std::collections::BTreeMap<String, McpToolInfo>,
}

#[derive(Clone)]
pub struct McpToolSearch {
    registries: Vec<Arc<McpRegistry>>,
    schemas: Arc<std::sync::RwLock<DiscoveredSchemas>>,
    project_dir: Option<std::path::PathBuf>,
}

impl McpToolSearch {
    pub fn new(registries: Vec<Arc<McpRegistry>>) -> Self {
        Self::with_project_dir(registries, None)
    }

    pub fn with_project_dir(
        registries: Vec<Arc<McpRegistry>>,
        project_dir: Option<std::path::PathBuf>,
    ) -> Self {
        Self {
            registries,
            schemas: Arc::new(std::sync::RwLock::new(DiscoveredSchemas::default())),
            project_dir,
        }
    }

    fn search(
        &self,
        tools: Vec<McpToolInfo>,
        query: &str,
        server: Option<&str>,
    ) -> (Vec<McpToolInfo>, Vec<String>) {
        let tools = tools
            .into_iter()
            .filter(|tool| server.is_none_or(|server| tool.server_name == server))
            .collect::<Vec<_>>();
        let hits = super::retrieval::ToolSearchIndex::build_for_project(
            tools,
            self.project_dir.as_deref(),
        )
        .search(query, SEARCH_LIMIT + CANDIDATE_LIMIT);
        let selected = hits.into_iter().map(|hit| hit.tool).collect::<Vec<_>>();
        let tools = selected
            .iter()
            .take(SEARCH_LIMIT)
            .cloned()
            .collect::<Vec<_>>();
        let matched = tools
            .iter()
            .map(|tool| super::tool::mcp_tool_full_name(&tool.server_name, &tool.tool_name))
            .collect::<std::collections::HashSet<_>>();
        let candidates = selected
            .iter()
            .skip(SEARCH_LIMIT)
            .map(|tool| super::tool::mcp_tool_full_name(&tool.server_name, &tool.tool_name))
            .filter(|alias| !matched.contains(alias))
            .collect();
        let mut schemas = self
            .schemas
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for tool in &tools {
            let alias = super::tool::mcp_tool_full_name(&tool.server_name, &tool.tool_name);
            schemas.tools.insert(alias, tool.clone());
        }
        schemas.tools.retain(|alias, _| {
            self.registries
                .iter()
                .any(|registry| registry.resolve_tool_alias(alias).is_some())
        });
        (tools, candidates)
    }
}

pub struct McpToolCall {
    registries: Vec<Arc<McpRegistry>>,
    schemas: Arc<std::sync::RwLock<DiscoveredSchemas>>,
}

impl McpToolCall {
    pub fn new(search: &McpToolSearch) -> Self {
        Self {
            registries: search.registries.clone(),
            schemas: Arc::clone(&search.schemas),
        }
    }

    fn resolve(&self, alias: &str) -> Result<(Arc<McpRegistry>, String, String, bool), String> {
        let matches = self
            .registries
            .iter()
            .filter_map(|registry| {
                registry
                    .resolve_tool_alias(alias)
                    .map(|(server, tool)| (registry, server, tool))
            })
            .collect::<Vec<_>>();
        if matches.len() != 1 {
            return Err(format!(
                "MCP tool '{alias}' is unknown or ambiguous. Use mcp_search to discover an exact tool name."
            ));
        }
        let Some((registry, server, tool)) = matches.into_iter().next() else {
            return Err(format!("MCP tool '{alias}' could not be resolved."));
        };
        let cached = self
            .schemas
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .tools
            .get(alias)
            .cloned()
            .ok_or_else(|| {
                format!("MCP tool '{alias}' has not been loaded. Use mcp_search first.")
            })?;
        if cached.server_name != server || cached.tool_name != tool {
            return Err(format!(
                "MCP tool '{alias}' changed after discovery. Search again."
            ));
        }
        let read_only = cached.read_only;
        Ok((Arc::clone(registry), server, tool, read_only))
    }
}

#[async_trait]
impl Tool for McpToolSearch {
    fn name(&self) -> &str {
        "mcp_search"
    }

    fn description(&self) -> &str {
        "Search MCP tools and return their complete schemas. Exact fully-qualified or bare tool names may omit server; fuzzy queries must specify the server from the system prompt."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "minLength": 1,
                    "pattern": "\\S",
                    "description": "Exact fully-qualified MCP tool name, bare tool name, or fuzzy keywords. Fuzzy queries require server."
                },
                "server": {
                    "type": "string",
                    "minLength": 1,
                    "pattern": "\\S",
                    "description": "MCP server name from the system prompt. Optional only for exact tool-name queries; required for fuzzy queries."
                }
            },
            "required": ["query"],
            "additionalProperties": false
        })
    }

    fn read_only_hint(&self) -> bool {
        true
    }

    async fn execute(&self, args: &str, _ctx: &ToolContext) -> ToolResult {
        let parsed: Value = match serde_json::from_str(args) {
            Ok(value) => value,
            Err(error) => return tool_error(format!("invalid mcp_search arguments: {error}")),
        };
        let query = match parsed.get("query").and_then(Value::as_str) {
            Some(query) if !query.trim().is_empty() => query.trim(),
            _ => return tool_error("mcp_search requires a non-empty query.".to_string()),
        };
        let server = match parsed.get("server") {
            None => None,
            Some(Value::String(server)) if !server.trim().is_empty() => Some(server.trim()),
            Some(_) => {
                return tool_error("mcp_search server must be a non-empty string.".to_string())
            }
        };
        let mut discovered = Vec::new();
        for registry in &self.registries {
            discovered.extend(registry.list_all_tools_cached().await);
        }
        if let Some(server) = server {
            if !discovered.iter().any(|tool| tool.server_name == server) {
                return tool_error(format!("MCP server '{server}' has no discovered tools."));
            }
            discovered.retain(|tool| tool.server_name == server);
        }
        let exact_matches = discovered
            .iter()
            .filter(|tool| {
                super::tool::mcp_tool_full_name(&tool.server_name, &tool.tool_name)
                    .eq_ignore_ascii_case(query)
                    || tool.tool_name.eq_ignore_ascii_case(query)
            })
            .count();
        if exact_matches == 0 && server.is_none() {
            return tool_error(
                "Fuzzy MCP queries require server. Pass an exact tool name or specify a server."
                    .to_string(),
            );
        }
        if exact_matches > 1 {
            return tool_error(format!(
                "MCP tool name '{query}' is ambiguous across servers. Specify server."
            ));
        }
        let (selected, candidates) = self.search(discovered, query, server);
        if selected.is_empty() {
            return tool_error(format!("No MCP tools matched '{query}'."));
        }
        let tools = selected
            .into_iter()
            .map(|tool| {
                json!({
                    "name": super::tool::mcp_tool_full_name(&tool.server_name, &tool.tool_name),
                    "description": tool.description,
                    "input_schema": tool.input_schema
                })
            })
            .collect::<Vec<_>>();
        ToolResult {
            call_id: String::new(),
            content: json!({ "tools": tools, "candidates": candidates }).to_string(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        }
    }
}

#[async_trait]
impl Tool for McpToolCall {
    fn name(&self) -> &str {
        "mcp_call"
    }

    fn description(&self) -> &str {
        "Call an MCP tool discovered by mcp_search using its exact full name and schema."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "tool": {
                    "type": "string",
                    "minLength": 1,
                    "pattern": "\\S",
                    "description": "Exact full MCP tool name returned by mcp_search."
                },
                "params": {
                    "type": "object",
                    "default": {},
                    "description": "Arguments matching the discovered tool's input_schema."
                }
            },
            "required": ["tool"],
            "additionalProperties": false
        })
    }

    fn risk(&self, args: &str) -> RiskLevel {
        let Ok(parsed) = serde_json::from_str::<Value>(args) else {
            return RiskLevel::Risky;
        };
        let Some(alias) = parsed.get("tool").and_then(Value::as_str) else {
            return RiskLevel::Risky;
        };
        let Ok((registry, _, _, _)) = self.resolve(alias) else {
            return RiskLevel::Risky;
        };
        let Some(cached) = self
            .schemas
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .tools
            .get(alias)
            .cloned()
        else {
            return RiskLevel::Risky;
        };
        if cached.read_only
            || registry.is_server_trusted(&cached.server_name)
            || registry.is_tool_auto_approved(alias)
        {
            RiskLevel::Safe
        } else {
            RiskLevel::Risky
        }
    }

    fn call_target_name(&self, args: &str) -> Option<String> {
        let parsed: Value = serde_json::from_str(args).ok()?;
        let alias = parsed.get("tool")?.as_str()?;
        self.resolve(alias)
            .ok()
            .map(|(_, _, _, _)| alias.to_string())
    }

    fn read_only_hint(&self) -> bool {
        false
    }

    fn read_only_call(&self, args: &str) -> Option<bool> {
        let parsed: Value = serde_json::from_str(args).ok()?;
        let alias = parsed.get("tool")?.as_str()?;
        let (_, _, _, read_only) = self.resolve(alias).ok()?;
        Some(read_only)
    }

    fn always_grant_scope(&self, args: &str) -> String {
        let Ok(parsed) = serde_json::from_str::<Value>(args) else {
            return args.to_string();
        };
        parsed
            .get("tool")
            .and_then(Value::as_str)
            .map(|tool| format!("tool:{tool}"))
            .unwrap_or_else(|| args.to_string())
    }

    async fn execute(&self, args: &str, ctx: &ToolContext) -> ToolResult {
        let parsed: Value = match serde_json::from_str(args) {
            Ok(value) => value,
            Err(error) => return tool_error(format!("invalid mcp_call arguments: {error}")),
        };
        let Some(alias) = parsed.get("tool").and_then(Value::as_str) else {
            return tool_error("mcp_call requires an exact tool name.".to_string());
        };
        let params = parsed.get("params").cloned().unwrap_or_else(|| json!({}));
        if !params.is_object() {
            return tool_error("mcp_call params must be an object.".to_string());
        }
        let Ok((registry, server, tool, _)) = self.resolve(alias) else {
            return tool_error(
                "MCP tool is unknown, ambiguous, or has not been loaded. Use mcp_search first."
                    .to_string(),
            );
        };
        let schema = self
            .schemas
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .tools
            .get(alias)
            .map(|info| info.input_schema.clone())
            .unwrap_or_else(|| json!({}));
        // Reuse the existing adapter unchanged so argument coercion, transport
        // options, result conversion and error formatting stay identical.
        let adapter = match super::tool::McpToolAdapter::new(
            registry,
            super::client::McpToolInfo {
                server_name: server,
                tool_name: tool,
                description: String::new(),
                input_schema: schema,
                read_only: self
                    .schemas
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .tools
                    .get(alias)
                    .is_some_and(|info| info.read_only),
            },
        ) {
            Ok(adapter) => adapter,
            Err(error) => return tool_error(error),
        };
        let call_id = ctx.progress.call_id().unwrap_or_default().to_string();
        let mut result = adapter.execute(&params.to_string(), ctx).await;
        result.call_id = call_id;
        result
    }
}

pub fn unwrap_mcp_call_event_for_display(
    event: jeikcode_kernel::event::AgentEvent,
) -> jeikcode_kernel::event::AgentEvent {
    use jeikcode_kernel::event::AgentEvent;
    match event {
        AgentEvent::ToolStarted { mut call } => {
            unwrap_mcp_call_for_display(&mut call);
            AgentEvent::ToolStarted { call }
        }
        AgentEvent::ToolBatchStarted {
            batch_id,
            mut calls,
        } => {
            for call in &mut calls {
                let arguments = unwrapped_mcp_call_arguments(&call.name, &call.arguments);
                call.name = unwrapped_mcp_call_name(&call.name, &call.arguments);
                call.arguments = arguments;
            }
            AgentEvent::ToolBatchStarted { batch_id, calls }
        }
        AgentEvent::ToolResult {
            mut result,
            mut call,
        } => {
            if let Some(original) = &mut call {
                unwrap_mcp_call_for_display(original);
            }
            if let Some(original) = &call {
                result.call_id = original.id.clone();
            }
            AgentEvent::ToolResult { result, call }
        }
        AgentEvent::ToolCallStreaming {
            index,
            id,
            name,
            arguments,
        } => AgentEvent::ToolCallStreaming {
            index,
            id,
            name: name.filter(|name| name != "mcp_call"),
            arguments,
        },
        other => other,
    }
}

fn unwrapped_mcp_call_name(name: &str, arguments: &str) -> String {
    if name != "mcp_call" {
        return name.to_string();
    }
    serde_json::from_str::<Value>(arguments)
        .ok()
        .and_then(|value| value.get("tool")?.as_str().map(str::to_string))
        .unwrap_or_else(|| name.to_string())
}

fn unwrapped_mcp_call_arguments(name: &str, arguments: &str) -> String {
    if name != "mcp_call" {
        return arguments.to_string();
    }
    serde_json::from_str::<Value>(arguments)
        .ok()
        .and_then(|value| value.get("params").cloned())
        .unwrap_or_else(|| json!({}))
        .to_string()
}

/// Unwrap a model-facing `mcp_call` for display only. Execution, approval,
/// persistence and model history keep the original wrapper call.
pub fn unwrap_mcp_call_for_display(call: &mut jeikcode_kernel::tool::ToolCall) {
    if call.name != "mcp_call" {
        return;
    }
    let Ok(parsed) = serde_json::from_str::<Value>(&call.arguments) else {
        return;
    };
    let Some(tool) = parsed.get("tool").and_then(Value::as_str) else {
        return;
    };
    if tool.is_empty() {
        return;
    }
    let arguments = unwrapped_mcp_call_arguments(&call.name, &call.arguments);
    call.name = tool.to_string();
    call.arguments = arguments;
}

/// Resolve the user-visible tool name and arguments for an approval without
/// changing the model-facing wrapper call or its execution payload.
pub fn approval_display_identity(tool: &str, args: &str) -> (String, String) {
    let mut call = jeikcode_kernel::tool::ToolCall {
        id: String::new(),
        name: tool.to_string(),
        arguments: args.to_string(),
    };
    unwrap_mcp_call_for_display(&mut call);
    (call.name, call.arguments)
}

/// The authoritative MCP identity to persist for an AllowAlways decision.
/// Derived from the approved payload, never from caller-supplied display metadata.
pub fn approval_persist_target(tool: &str, args: &str) -> Option<String> {
    if tool != "mcp_call" {
        return tool.starts_with("mcp__").then(|| tool.to_string());
    }
    let parsed: Value = serde_json::from_str(args).ok()?;
    let alias = parsed.get("tool")?.as_str()?;
    alias.starts_with("mcp__").then(|| alias.to_string())
}

fn tool_error(content: String) -> ToolResult {
    ToolResult {
        call_id: String::new(),
        content,
        is_error: true,
        images: vec![],
        exit_status: None,
        background_meta: None,
    }
}
