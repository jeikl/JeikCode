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

fn initial_connect_wait() -> std::time::Duration {
    let secs = jeikcode_config::config::McpClientConfig::load_effective()
        .session
        .initial_connect_wait_secs;
    std::time::Duration::from_secs(secs)
}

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

    fn resolve(&self, alias: &str) -> Result<(Arc<McpRegistry>, McpToolInfo, bool), String> {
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
        if let Some(cached) = self
            .schemas
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .tools
            .get(alias)
            .cloned()
        {
            if cached.server_name == server && cached.tool_name == tool {
                return Ok((Arc::clone(registry), cached, true));
            }
        }
        // 方案 A：当前进程尚未 mcp_search 时回落到注册表同步元数据，保证策略判定与恢复/压缩后直接调用可用。
        if let Some(info) = registry.resolve_discovered_tool(alias) {
            if info.server_name == server && info.tool_name == tool {
                return Ok((Arc::clone(registry), info, false));
            }
        }
        Err(format!(
            "MCP tool '{alias}' is unknown or has changed. Use mcp_search to discover an exact tool name."
        ))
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

    async fn execute(&self, args: &str, ctx: &ToolContext) -> ToolResult {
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
        // 慢启动 MCP 仍在后台 initialize() 时按需等待有界时间，避免首轮搜索误报无工具。
        let wait_budget = initial_connect_wait();
        for registry in &self.registries {
            let should_wait = !registry.initial_connections_complete()
                && (server.is_none()
                    || registry
                        .configured_server_names()
                        .iter()
                        .any(|configured| Some(configured.as_str()) == server));
            if should_wait {
                tokio::select! {
                    _ = ctx.cancel.cancelled() => return tool_error("mcp_search cancelled.".to_string()),
                    _ = registry.wait_for_initial_connections(wait_budget) => {}
                }
            }
        }
        let mut discovered = Vec::new();
        let mut configured_servers = Vec::new();
        for registry in &self.registries {
            configured_servers.extend(registry.configured_server_names());
            discovered.extend(registry.list_all_tools_cached().await);
        }
        let mut effective_server = server.map(str::to_string);
        if let Some(server_name) = effective_server.as_deref() {
            if !discovered
                .iter()
                .any(|tool| tool.server_name == server_name)
            {
                return tool_error(format!(
                    "MCP server '{server_name}' has no discovered tools."
                ));
            }
            discovered.retain(|tool| tool.server_name == server_name);
        }
        let exact_matches = discovered
            .iter()
            .filter(|tool| super::retrieval::matches_exact_tool_query(tool, query))
            .count();
        if exact_matches > 1 {
            return tool_error(format!(
                "MCP tool name '{query}' is ambiguous across servers. Specify server."
            ));
        }
        let mut search_query = query;
        if exact_matches == 0 {
            let candidate_servers = if let Some(server_name) = effective_server.as_ref() {
                vec![server_name.clone()]
            } else {
                let mut names = configured_servers;
                names.extend(discovered.iter().map(|tool| tool.server_name.clone()));
                names
            };
            if let Some((inferred_server, stripped)) =
                extract_prefixed_query(query, &candidate_servers)
            {
                if effective_server.is_none() {
                    if !discovered
                        .iter()
                        .any(|tool| tool.server_name == inferred_server)
                    {
                        return tool_error(format!(
                            "MCP server '{inferred_server}' has no discovered tools."
                        ));
                    }
                    discovered.retain(|tool| tool.server_name == inferred_server);
                    effective_server = Some(inferred_server);
                }
                search_query = stripped;
            }
        }
        if exact_matches == 0 && effective_server.is_none() {
            return tool_error(
                "Fuzzy MCP queries require server. Pass an exact tool name or specify a server."
                    .to_string(),
            );
        }
        let (selected, candidates) =
            self.search(discovered, search_query, effective_server.as_deref());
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
        let Ok((registry, info, _)) = self.resolve(alias) else {
            return RiskLevel::Risky;
        };
        if info.read_only
            || registry.is_server_trusted(&info.server_name)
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
        self.resolve(alias).ok().map(|_| alias.to_string())
    }

    fn read_only_hint(&self) -> bool {
        false
    }

    fn read_only_call(&self, args: &str) -> Option<bool> {
        let parsed: Value = serde_json::from_str(args).ok()?;
        let alias = parsed.get("tool")?.as_str()?;
        let (_, info, _) = self.resolve(alias).ok()?;
        Some(info.read_only)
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
        let params = match parsed.get("params") {
            None | Some(Value::Null) => json!({}),
            Some(value) => value.clone(),
        };
        if !params.is_object() {
            return tool_error("mcp_call params must be an object.".to_string());
        }
        let (registry, info, was_searched) = match self.resolve(alias) {
            Ok(resolved) => resolved,
            Err(error) => return tool_error(error),
        };
        // Reuse the existing adapter unchanged so argument coercion, transport
        // options, result conversion and error formatting stay identical.
        let adapter = match super::tool::McpToolAdapter::new(
            registry,
            super::client::McpToolInfo {
                description: String::new(),
                ..info
            },
        ) {
            Ok(adapter) => adapter,
            Err(error) => return tool_error(error),
        };
        let call_id = ctx.progress.call_id().unwrap_or_default().to_string();
        let mut result = adapter.execute(&params.to_string(), ctx).await;
        result.call_id = call_id;
        if result.is_error && !was_searched {
            result
                .content
                .push_str("\n\nHint: call mcp_search to inspect this tool's full input_schema.");
        }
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
                if let Some((name, arguments)) = unwrap_mcp_call_parts(&call.name, &call.arguments)
                {
                    call.name = name;
                    call.arguments = arguments;
                }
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

fn unwrap_mcp_call_parts(name: &str, arguments: &str) -> Option<(String, String)> {
    if name != "mcp_call" {
        return None;
    }
    let parsed: Value = serde_json::from_str(arguments).ok()?;
    let tool = parsed.get("tool")?.as_str()?;
    if tool.is_empty() {
        return None;
    }
    let params = match parsed.get("params") {
        None | Some(Value::Null) => json!({}),
        Some(value) => value.clone(),
    };
    Some((tool.to_string(), params.to_string()))
}

/// Unwrap a model-facing `mcp_call` for display only. Execution, approval,
/// persistence and model history keep the original wrapper call.
pub fn unwrap_mcp_call_for_display(call: &mut jeikcode_kernel::tool::ToolCall) {
    if let Some((name, arguments)) = unwrap_mcp_call_parts(&call.name, &call.arguments) {
        call.name = name;
        call.arguments = arguments;
    }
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

fn strip_ascii_prefix_ignore_case<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    let head = input.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &input[prefix.len()..])
}

/// Infer `(server_name, remainder)` when a fuzzy/miss query still carries a
/// `mcp__{server}__` or `{server}__` prefix (raw or sanitized).
fn extract_prefixed_query<'a>(
    query: &'a str,
    known_servers: &[String],
) -> Option<(String, &'a str)> {
    let mut servers = known_servers.to_vec();
    servers.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    servers.dedup();

    let match_prefix = |server: &str, prefix: &str| -> Option<(String, &'a str)> {
        let rest = strip_ascii_prefix_ignore_case(query, prefix)?.trim();
        (!rest.is_empty()).then(|| (server.to_string(), rest))
    };

    for server in &servers {
        let prefix = format!("mcp__{server}__");
        if let Some(hit) = match_prefix(server, &prefix) {
            return Some(hit);
        }
    }
    for server in &servers {
        let sanitized = super::tool::sanitize_name_segment(server);
        if sanitized == *server {
            continue;
        }
        let prefix = format!("mcp__{sanitized}__");
        if let Some(hit) = match_prefix(server, &prefix) {
            return Some(hit);
        }
    }
    for server in &servers {
        let prefix = format!("{server}__");
        if let Some(hit) = match_prefix(server, &prefix) {
            return Some(hit);
        }
    }
    for server in &servers {
        let sanitized = super::tool::sanitize_name_segment(server);
        if sanitized == *server {
            continue;
        }
        let prefix = format!("{sanitized}__");
        if let Some(hit) = match_prefix(server, &prefix) {
            return Some(hit);
        }
    }
    None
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
