//! WebUI Settings V2 HTTP handlers: MCP config, Skills packages & disable controls,
//! and Pure Markdown Prompt Blocks + active-tab stamp polling.

use crate::{
    build_global_mcp_status, build_mcp_status_for, expand_tilde_path, publish_global,
    reload_capabilities_and_live_runtime_status, resolve_capability_project,
    skills_project_scope_shared, AppState, GlobalWireEvent,
};
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use jeikcode_capabilities::mcp::{
    collect_merged_mcp_server_maps, global_mcp_path, resolve_project_mcp_path, strip_json_comments,
};
use jeikcode_capabilities::pathnorm::to_display;
use jeikcode_capabilities::skills::controls::{
    global_state_path_in, is_skill_disabled, load_global as load_global_disabled_skills,
    load_global_state_in as load_global_skill_state_in,
    load_project_state as load_project_skill_state, migrate_global_state_in, migrate_project_state,
    project_state_path, read_enabled_ids, skill_project_override, SkillScopeState,
};
use jeikcode_capabilities::skills::{collect_skill_md_entries, SkillRegistry};
use jeikcode_coding::custom_prompts::{
    compute_prompts_stamp_for_api, load_prompts_config_for_api, save_prompts_config_for_api,
    SavePromptsConfigRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn normalize_scope(raw: Option<&str>) -> &'static str {
    if raw.map(str::trim) == Some("workspace") {
        "workspace"
    } else {
        "global"
    }
}

fn validate_explicit_scope(raw: Option<&str>) -> Result<&'static str, String> {
    match raw.map(str::trim) {
        Some("global") => Ok("global"),
        Some("workspace") => Ok("workspace"),
        Some("") | None => {
            Err("Explicit 'scope' ('global' or 'workspace') is required".to_string())
        }
        Some(other) => Err(format!(
            "Invalid scope '{other}' (expected 'global' or 'workspace')"
        )),
    }
}

fn path_is_within(path: &Path, root: &Path) -> bool {
    let p_canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let r_canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    p_canon.starts_with(&r_canon)
}

fn canonicalize_with_nonexistent_tail(path: &Path) -> PathBuf {
    let mut cur = path.to_path_buf();
    let mut tail = Vec::new();
    while !cur.exists() {
        let Some(name) = cur.file_name().map(|s| s.to_os_string()) else {
            return path.to_path_buf();
        };
        tail.push(name);
        if !cur.pop() {
            return path.to_path_buf();
        }
    }
    let mut resolved = std::fs::canonicalize(&cur).unwrap_or(cur);
    for seg in tail.into_iter().rev() {
        resolved.push(seg);
    }
    resolved
}

fn bad_request(msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({ "ok": false, "error": msg.into() })),
    )
}

fn conflict(msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::CONFLICT,
        Json(serde_json::json!({ "ok": false, "error": msg.into() })),
    )
}

fn internal_error(msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(serde_json::json!({ "ok": false, "error": msg.into() })),
    )
}

fn write_text_creating_parents(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
        }
    }
    std::fs::write(path, content.as_bytes())
        .map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

fn hash_file_metadata(entries: &mut Vec<(String, u128, u64)>, label: String, path: &Path) {
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.is_file() {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            entries.push((label, mtime, meta.len()));
            return;
        }
    }
    entries.push((label, 0, 0));
}

fn finish_stamp_hash(mut entries: Vec<(String, u128, u64)>) -> String {
    use std::hash::{Hash, Hasher};
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    entries.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn compute_mcp_stamp(scope: &str, project_dir: Option<&Path>) -> String {
    let target = match (scope, project_dir) {
        ("workspace", Some(dir)) => resolve_project_mcp_path(dir),
        _ => global_mcp_path(),
    };
    let mut entries = Vec::new();
    hash_file_metadata(
        &mut entries,
        format!("mcp:{}", to_display(&target)),
        &target,
    );
    finish_stamp_hash(entries)
}

fn load_scoped_skill_registry(scope: &str, project_dir: Option<&Path>) -> SkillRegistry {
    let mut registry = SkillRegistry::new();
    match (scope, project_dir) {
        ("workspace", Some(dir)) => {
            jeikcode_capabilities::plugin::loader::reload_skill_registry(&mut registry, dir);
        }
        _ => {
            jeikcode_capabilities::plugin::loader::reload_global_skill_registry(&mut registry);
        }
    }
    registry
}

fn compute_skills_stamp(scope: &str, project_dir: Option<&Path>) -> String {
    let mut entries = Vec::new();
    let home = jeikcode_config::Config::config_dir();
    let global_state = global_state_path_in(&home);
    hash_file_metadata(
        &mut entries,
        format!("state:global:{}", to_display(&global_state)),
        &global_state,
    );
    let real_home = jeikcode_config::util::real_home_dir().unwrap_or_else(|| home.clone());
    let (mut skill_roots, (plugin_states, plugin_skill_roots)) = match (scope, project_dir) {
        ("workspace", Some(dir)) => {
            let p_state = project_state_path(dir);
            hash_file_metadata(
                &mut entries,
                format!("state:workspace:{}", to_display(&p_state)),
                &p_state,
            );
            (
                jeikcode_capabilities::skills::runtime_skill_dirs(&real_home, dir),
                jeikcode_capabilities::plugin::loader::installed_plugin_skill_watch_targets(Some(
                    dir,
                )),
            )
        }
        _ => (
            jeikcode_capabilities::skills::global_skill_dirs(&real_home),
            jeikcode_capabilities::plugin::loader::installed_plugin_skill_watch_targets(None),
        ),
    };
    for p_state in plugin_states {
        hash_file_metadata(
            &mut entries,
            format!("plugin-state:{}", to_display(&p_state)),
            &p_state,
        );
    }
    skill_roots.extend(plugin_skill_roots);

    let mut discovered = Vec::new();
    for root in skill_roots {
        collect_skill_md_entries(&root, &mut discovered);
    }
    for (_, skill_md) in discovered {
        hash_file_metadata(
            &mut entries,
            format!("skill:{}", to_display(&skill_md)),
            &skill_md,
        );
    }
    finish_stamp_hash(entries)
}

// ---------------------------------------------------------------------------
// MCP Config API (`GET/PUT /api/mcp/config`, `GET /api/mcp/stamp`)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(crate) struct ScopeQuery {
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    working_dir: Option<String>,
    /// 前端恢复默认传 `?defaults=1`，兼容 `true/false` 与 `0/1` 布尔写法。
    #[serde(default, deserialize_with = "crate::api_update::de_opt_bool")]
    defaults: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct McpServerConfigEntryDto {
    name: String,
    transport: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    args: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    env: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    headers: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    auth: Option<Value>,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    trust: bool,
    #[serde(
        rename = "autoApprove",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    auto_approve: Option<Vec<String>>,
    #[serde(
        rename = "maxConcurrentCalls",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    max_concurrent_calls: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(
        rename = "addedAt",
        alias = "added_at",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    added_at: Option<u64>,
    /// Preserves unrecognized JSON fields per server (e.g. `cwd`, custom metadata).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    extra: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct McpStatusEntryDto {
    status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct McpConfigResponseDto {
    scope: String,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    working_dir: Option<String>,
    stamp: String,
    exists: bool,
    raw_json: String,
    servers: Vec<McpServerConfigEntryDto>,
    statuses: BTreeMap<String, McpStatusEntryDto>,
    trusted: bool,
    blocked: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parse_error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SaveMcpConfigPayload {
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    working_dir: Option<String>,
    #[serde(default)]
    raw_json: Option<String>,
    #[serde(default)]
    servers: Option<Vec<McpServerConfigEntryDto>>,
}

fn parse_string_array(v: Option<&Value>) -> Option<Vec<String>> {
    let arr = v?.as_array()?;
    Some(
        arr.iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
    )
}

fn parse_string_map(v: Option<&Value>) -> Option<BTreeMap<String, String>> {
    let obj = v?.as_object()?;
    let mut out = BTreeMap::new();
    for (k, val) in obj {
        if let Some(s) = val.as_str() {
            out.insert(k.clone(), s.to_string());
        }
    }
    Some(out)
}

fn entry_value_to_dto(name: &str, entry: &Value) -> McpServerConfigEntryDto {
    let command = entry
        .get("command")
        .and_then(Value::as_str)
        .map(str::to_string);
    let url = entry.get("url").and_then(Value::as_str).map(str::to_string);
    let transport = if command.is_some() || url.is_none() {
        "stdio"
    } else {
        "http"
    }
    .to_string();
    let auto_approve = parse_string_array(
        entry
            .get("autoApprove")
            .or_else(|| entry.get("auto_approve")),
    );
    let max_concurrent_calls = entry
        .get("maxConcurrentCalls")
        .or_else(|| entry.get("max_concurrent_calls"))
        .and_then(Value::as_u64)
        .map(|n| n as usize);
    let scope = entry
        .get("scope")
        .and_then(Value::as_str)
        .map(str::to_string);
    let auth = entry.get("auth").cloned();
    let extra = entry.as_object().and_then(|obj| {
        const KNOWN_KEYS: &[&str] = &[
            "command",
            "args",
            "env",
            "url",
            "headers",
            "auth",
            "disabled",
            "trust",
            "autoApprove",
            "auto_approve",
            "maxConcurrentCalls",
            "max_concurrent_calls",
            "scope",
            "timeout_ms",
            "description",
            "addedAt",
            "added_at",
        ];
        let mut unknowns = Map::new();
        for (k, v) in obj {
            if !KNOWN_KEYS.contains(&k.as_str()) {
                unknowns.insert(k.clone(), v.clone());
            }
        }
        (!unknowns.is_empty()).then_some(unknowns)
    });
    McpServerConfigEntryDto {
        name: name.to_string(),
        transport,
        command,
        args: parse_string_array(entry.get("args")),
        env: parse_string_map(entry.get("env")),
        url,
        headers: parse_string_map(entry.get("headers")),
        auth,
        disabled: entry
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        trust: entry.get("trust").and_then(Value::as_bool).unwrap_or(false),
        auto_approve,
        max_concurrent_calls,
        scope,
        timeout_ms: entry.get("timeout_ms").and_then(Value::as_u64),
        description: entry
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string),
        added_at: jeikcode_capabilities::mcp::entry_timestamp_ms(entry),
        extra,
    }
}

fn dto_to_entry_value(
    entry: &McpServerConfigEntryDto,
    existing_raw: Option<&Value>,
) -> Result<Value, String> {
    let mut map = existing_raw
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for k in [
        "command",
        "args",
        "env",
        "url",
        "headers",
        "auth",
        "disabled",
        "trust",
        "autoApprove",
        "auto_approve",
        "maxConcurrentCalls",
        "max_concurrent_calls",
        "scope",
        "timeout_ms",
        "description",
        "addedAt",
        "added_at",
    ] {
        map.remove(k);
    }
    if let Some(extra) = &entry.extra {
        for (k, v) in extra {
            map.insert(k.clone(), v.clone());
        }
    }
    if entry.transport == "http" {
        let url = entry.url.as_deref().unwrap_or("").trim();
        if url.is_empty() {
            return Err(format!(
                "MCP server '{}' requires 'url' for http transport",
                entry.name
            ));
        }
        map.insert("url".to_string(), Value::String(url.to_string()));
        if let Some(headers) = &entry.headers {
            if !headers.is_empty() {
                map.insert(
                    "headers".to_string(),
                    serde_json::to_value(headers).unwrap_or(Value::Object(Map::new())),
                );
            }
        }
        if let Some(auth) = &entry.auth {
            if !auth.is_null() {
                map.insert("auth".to_string(), auth.clone());
            }
        }
    } else {
        let cmd = entry.command.as_deref().unwrap_or("").trim();
        if cmd.is_empty() && !entry.disabled {
            return Err(format!(
                "MCP server '{}' requires 'command' for stdio transport",
                entry.name
            ));
        }
        if !cmd.is_empty() {
            map.insert("command".to_string(), Value::String(cmd.to_string()));
        }
        if let Some(args) = &entry.args {
            if !args.is_empty() {
                map.insert(
                    "args".to_string(),
                    serde_json::to_value(args).unwrap_or(Value::Array(Vec::new())),
                );
            }
        }
        if let Some(env) = &entry.env {
            if !env.is_empty() {
                map.insert(
                    "env".to_string(),
                    serde_json::to_value(env).unwrap_or(Value::Object(Map::new())),
                );
            }
        }
    }
    let is_pure_disable_false_marker = !entry.disabled
        && entry.command.as_deref().unwrap_or("").trim().is_empty()
        && entry.url.as_deref().unwrap_or("").trim().is_empty()
        && existing_raw.is_some_and(|raw| {
            !jeikcode_capabilities::mcp::config::entry_has_transport(raw)
                && raw.get("disabled").and_then(Value::as_bool) == Some(false)
        });
    if entry.disabled {
        map.insert("disabled".to_string(), Value::Bool(true));
    } else if is_pure_disable_false_marker {
        map.insert("disabled".to_string(), Value::Bool(false));
    }
    if entry.trust {
        map.insert("trust".to_string(), Value::Bool(true));
    }
    if let Some(auto) = &entry.auto_approve {
        if !auto.is_empty() {
            map.insert(
                "autoApprove".to_string(),
                serde_json::to_value(auto).unwrap_or(Value::Array(Vec::new())),
            );
        }
    }
    if let Some(max_calls) = entry.max_concurrent_calls {
        if max_calls == 0 || max_calls > 64 {
            return Err(format!(
                "MCP server '{}' maxConcurrentCalls must be between 1 and 64 (got {max_calls})",
                entry.name
            ));
        }
        map.insert(
            "maxConcurrentCalls".to_string(),
            Value::Number(serde_json::Number::from(max_calls)),
        );
    }
    if let Some(scope) = &entry.scope {
        let trimmed = scope.trim();
        if !trimmed.is_empty() {
            if !matches!(trimmed, "global" | "project" | "session") {
                return Err(format!(
                    "MCP server '{}' has invalid scope '{trimmed}' (expected global, project, or session)",
                    entry.name
                ));
            }
            map.insert("scope".to_string(), Value::String(trimmed.to_string()));
        }
    }
    if let Some(timeout_ms) = entry.timeout_ms {
        if timeout_ms == 0 {
            return Err(format!(
                "MCP server '{}' timeout_ms must be > 0",
                entry.name
            ));
        }
        map.insert(
            "timeout_ms".to_string(),
            Value::Number(serde_json::Number::from(timeout_ms)),
        );
    }
    if let Some(desc) = entry
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("description".to_string(), Value::String(desc.to_string()));
    }
    if let Some(ts) = entry
        .added_at
        .filter(|ts| *ts > 0)
        .or_else(|| existing_raw.and_then(jeikcode_capabilities::mcp::entry_timestamp_ms))
    {
        map.insert("addedAt".to_string(), Value::Number(ts.into()));
    } else if existing_raw.is_none() {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        if now_ms > 0 {
            map.insert("addedAt".to_string(), Value::Number(now_ms.into()));
        }
    }
    Ok(Value::Object(map))
}

async fn build_mcp_config_response(
    state: &AppState,
    scope: &str,
    project_dir: Option<&Path>,
    defaults: bool,
) -> McpConfigResponseDto {
    let target_path = match (scope, project_dir) {
        ("workspace", Some(dir)) => resolve_project_mcp_path(dir),
        _ => global_mcp_path(),
    };
    let exists = target_path.is_file();
    let stamp = compute_mcp_stamp(scope, project_dir);
    let mut parse_error = None;
    let mut servers = Vec::new();
    let raw_json = if defaults {
        "{\n  \"mcpServers\": {}\n}\n".to_string()
    } else if exists {
        let text = std::fs::read_to_string(&target_path)
            .map(|s| s.strip_prefix('\u{feff}').unwrap_or(&s).to_string())
            .unwrap_or_else(|_| "{\n  \"mcpServers\": {}\n}\n".to_string());
        if !text.trim().is_empty() {
            let stripped = strip_json_comments(&text);
            match serde_json::from_str::<Value>(&stripped) {
                Ok(Value::Object(root)) => {
                    if let Some(bad_key) = ["mcpServers", "servers"]
                        .into_iter()
                        .find(|k| root.get(*k).is_some_and(|v| !v.is_object()))
                    {
                        parse_error = Some(format!("'{bad_key}' must be a JSON object"));
                    } else {
                        for (name, val) in collect_merged_mcp_server_maps(&root) {
                            servers.push(entry_value_to_dto(&name, &val));
                        }
                        servers.sort_by(|a, b| match (b.added_at, a.added_at) {
                            (Some(bt), Some(at)) if bt != at => bt.cmp(&at),
                            (Some(_), None) => std::cmp::Ordering::Greater,
                            (None, Some(_)) => std::cmp::Ordering::Less,
                            _ => a
                                .name
                                .to_lowercase()
                                .cmp(&b.name.to_lowercase())
                                .then_with(|| a.name.cmp(&b.name)),
                        });
                    }
                }
                Ok(_) => {
                    parse_error = Some("MCP config root must be a JSON object".to_string());
                }
                Err(e) => {
                    parse_error = Some(e.to_string());
                }
            }
        }
        text
    } else {
        "{\n  \"mcpServers\": {}\n}\n".to_string()
    };

    let status_resp = match (scope, project_dir) {
        ("workspace", Some(dir)) => build_mcp_status_for(state, dir.to_path_buf()).await,
        _ => build_global_mcp_status(state).await,
    };
    let mut statuses = BTreeMap::new();
    for row in status_resp.servers {
        statuses.insert(
            row.name,
            McpStatusEntryDto {
                status: row.status,
                tool_count: row.tool_count,
                error: row.error,
            },
        );
    }

    McpConfigResponseDto {
        scope: scope.to_string(),
        path: to_display(&target_path),
        working_dir: project_dir.filter(|_| scope == "workspace").map(to_display),
        stamp,
        exists,
        raw_json,
        servers,
        statuses,
        trusted: status_resp.trusted,
        blocked: status_resp.blocked,
        parse_error,
    }
}

pub(crate) async fn get_mcp_config(
    State(state): State<AppState>,
    Query(q): Query<ScopeQuery>,
) -> impl IntoResponse {
    let scope = normalize_scope(q.scope.as_deref());
    let defaults = q.defaults.unwrap_or(false);
    let project_dir = if scope == "workspace" {
        Some(resolve_capability_project(&state, q.working_dir.as_deref()).await)
    } else {
        None
    };
    Json(build_mcp_config_response(&state, scope, project_dir.as_deref(), defaults).await)
}

pub(crate) async fn get_mcp_stamp(
    State(state): State<AppState>,
    Query(q): Query<ScopeQuery>,
) -> impl IntoResponse {
    let scope = normalize_scope(q.scope.as_deref());
    let project_dir = if scope == "workspace" {
        Some(resolve_capability_project(&state, q.working_dir.as_deref()).await)
    } else {
        None
    };
    let stamp = compute_mcp_stamp(scope, project_dir.as_deref());
    Json(serde_json::json!({ "stamp": stamp }))
}

pub(crate) async fn put_mcp_config(
    State(state): State<AppState>,
    Json(body): Json<SaveMcpConfigPayload>,
) -> impl IntoResponse {
    let scope = normalize_scope(body.scope.as_deref());
    let project_dir = if scope == "workspace" {
        Some(resolve_capability_project(&state, body.working_dir.as_deref()).await)
    } else {
        None
    };
    let target_path = match &project_dir {
        Some(dir) if scope == "workspace" => resolve_project_mcp_path(dir),
        _ => global_mcp_path(),
    };

    let text_to_write = if let Some(raw_json) = body.raw_json {
        let raw_clean = raw_json.strip_prefix('\u{feff}').unwrap_or(&raw_json);
        let cleaned = strip_json_comments(raw_clean);
        let parsed = match serde_json::from_str::<Value>(&cleaned) {
            Ok(v) => v,
            Err(e) => return bad_request(format!("Invalid MCP JSON: {e}")).into_response(),
        };
        let Some(obj) = parsed.as_object() else {
            return bad_request("MCP config root must be a JSON object").into_response();
        };
        for key in ["mcpServers", "servers"] {
            if let Some(val) = obj.get(key) {
                if !val.is_object() {
                    return bad_request(format!("'{key}' must be a JSON object")).into_response();
                }
            }
        }
        if raw_clean.ends_with('\n') {
            raw_clean.to_string()
        } else {
            format!("{raw_clean}\n")
        }
    } else if let Some(servers) = body.servers {
        let existing_raw = std::fs::read_to_string(&target_path).ok();
        let mut root_obj = match existing_raw.as_deref() {
            Some(raw) if !raw.trim().is_empty() => {
                let no_bom = raw.strip_prefix('\u{feff}').unwrap_or(raw);
                let cleaned = strip_json_comments(no_bom);
                let parsed = match serde_json::from_str::<Value>(&cleaned) {
                    Ok(v) => v,
                    Err(e) => {
                        return bad_request(format!(
                            "Existing MCP JSON has syntax error ({e}); switch to Raw JSON mode to repair before saving"
                        ))
                        .into_response();
                    }
                };
                match parsed.as_object() {
                    Some(obj) => obj.clone(),
                    None => {
                        return bad_request(
                            "Existing MCP config root is not a JSON object; repair in Raw JSON mode",
                        )
                        .into_response();
                    }
                }
            }
            _ => Map::new(),
        };
        let existing_servers_map = collect_merged_mcp_server_maps(&root_obj);
        root_obj.remove("servers");
        let mut servers_map = Map::new();
        for entry in &servers {
            let clean_name = entry.name.trim();
            if clean_name.is_empty() {
                return bad_request("MCP server name cannot be empty").into_response();
            }
            if servers_map.contains_key(clean_name) {
                return bad_request(format!("Duplicate MCP server name '{clean_name}'"))
                    .into_response();
            }
            match dto_to_entry_value(entry, existing_servers_map.get(clean_name)) {
                Ok(v) => {
                    servers_map.insert(clean_name.to_string(), v);
                }
                Err(e) => return bad_request(e).into_response(),
            }
        }
        root_obj.insert("mcpServers".to_string(), Value::Object(servers_map));
        match serde_json::to_string_pretty(&Value::Object(root_obj)) {
            Ok(s) => format!("{s}\n"),
            Err(e) => {
                return internal_error(format!("Serialize MCP JSON failed: {e}")).into_response()
            }
        }
    } else {
        return bad_request("Either 'raw_json' or 'servers' is required").into_response();
    };

    if let Err(e) = write_text_creating_parents(&target_path, &text_to_write) {
        return internal_error(e).into_response();
    }

    let _ = crate::reconcile_mcp_change(&state, scope == "global", project_dir.clone(), None).await;
    publish_global(GlobalWireEvent::CapabilitiesChanged {
        working_dir: project_dir.as_deref().map(to_display),
    });

    let config = build_mcp_config_response(&state, scope, project_dir.as_deref(), false).await;
    Json(serde_json::json!({ "ok": true, "config": config })).into_response()
}

// ---------------------------------------------------------------------------
// Skills Config, Markdown Editor & Import APIs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SkillFileInfoDto {
    id: String,
    name: String,
    description: String,
    dir: String,
    skill_file: String,
    source_scope: &'static str,
    editable: bool,
    content: String,
    global_disabled: bool,
    project_disabled: bool,
    project_override: Option<bool>,
    effective_disabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    updated_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SkillsConfigResponseDto {
    scope: String,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    working_dir: Option<String>,
    stamp: String,
    project_scope_shared: bool,
    exists: bool,
    raw_json: String,
    disabled: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    enabled: Vec<String>,
    skills: Vec<SkillFileInfoDto>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SaveSkillsConfigPayload {
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    working_dir: Option<String>,
    #[serde(default)]
    raw_json: Option<String>,
    #[serde(default)]
    disabled: Option<Vec<String>>,
    #[serde(default)]
    enabled: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SaveSkillFilePayload {
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    id: Option<String>,
    name: String,
    content: String,
    #[serde(default)]
    working_dir: Option<String>,
    #[serde(default)]
    create: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ImportSkillPayload {
    source_dir: String,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    working_dir: Option<String>,
}

fn validate_skill_folder_name(raw: &str) -> Result<String, String> {
    if raw.is_empty() || raw.trim().is_empty() {
        return Err("Skill name cannot be empty".to_string());
    }
    if raw == "." || raw == ".." {
        return Err("Skill name cannot be '.' or '..'".to_string());
    }
    if raw.starts_with('.') || raw.starts_with('-') {
        return Err("Skill name cannot start with '.' or '-'".to_string());
    }
    if raw.starts_with(' ') || raw.ends_with(' ') || raw.ends_with('.') {
        return Err("Skill name cannot start/end with spaces or end with '.'".to_string());
    }
    if raw.chars().count() > 64 {
        return Err("Skill name exceeds 64 characters".to_string());
    }
    if raw.chars().any(|c| {
        matches!(
            c,
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'
        ) || c.is_control()
    }) {
        return Err("Skill name contains forbidden path characters".to_string());
    }
    let stem = raw.split('.').next().unwrap_or(raw).to_ascii_uppercase();
    const RESERVED_WIN: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED_WIN.contains(&stem.as_str()) {
        return Err(format!("Skill name '{raw}' uses a reserved system name"));
    }
    Ok(raw.to_string())
}

fn is_plugin_skill_name(name: &str) -> bool {
    match name.split_once(':') {
        Some((ns, _)) => ns != "skills",
        None => false,
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct DeleteSkillFilePayload {
    #[serde(default)]
    scope: Option<String>,
    id: String,
    #[serde(default)]
    working_dir: Option<String>,
}

pub(crate) fn skill_timestamp_ms(skill_dir: &Path, source_path: &Path) -> Option<u64> {
    let mut best: Option<u64> = None;
    let consider = |time: std::io::Result<std::time::SystemTime>, best: &mut Option<u64>| {
        if let Ok(t) = time {
            if let Ok(dur) = t.duration_since(std::time::UNIX_EPOCH) {
                let ms = dur.as_millis() as u64;
                if ms > 0 {
                    *best = Some(best.map_or(ms, |cur| cur.max(ms)));
                }
            }
        }
    };
    for path in [skill_dir, source_path] {
        if let Ok(meta) = std::fs::metadata(path) {
            consider(meta.created(), &mut best);
            consider(meta.modified(), &mut best);
        }
    }
    best
}

pub(crate) fn classify_skill_source_scope(
    skill_name: &str,
    source_path: &Path,
    home: &Path,
    project_dir: Option<&Path>,
    project_scope_shared: bool,
) -> &'static str {
    if is_plugin_skill_name(skill_name) {
        return "plugin";
    }
    if let Some(project_dir) = project_dir {
        if !project_scope_shared
            && (path_is_within(source_path, &project_dir.join(".jeikcode").join("skills"))
                || path_is_within(source_path, &project_dir.join(".skills"))
                || (!path_is_within(source_path, home) && path_is_within(source_path, project_dir)))
        {
            return "workspace";
        }
        let real_home =
            jeikcode_config::util::real_home_dir().unwrap_or_else(|| home.to_path_buf());
        if path_is_within(source_path, &home.join("skills"))
            || jeikcode_capabilities::skills::runtime_skill_dirs(&real_home, project_dir)
                .iter()
                .filter(|d| !path_is_within(d, project_dir) || project_scope_shared)
                .any(|d| path_is_within(source_path, d))
        {
            return "global";
        }
        return "plugin";
    }
    let real_home = jeikcode_config::util::real_home_dir().unwrap_or_else(|| home.to_path_buf());
    if path_is_within(source_path, &home.join("skills"))
        || jeikcode_capabilities::skills::global_skill_dirs(&real_home)
            .iter()
            .any(|d| path_is_within(source_path, d))
    {
        "global"
    } else {
        "plugin"
    }
}

fn find_skill_md_in_dir(dir: &Path) -> Option<PathBuf> {
    let exact = dir.join("SKILL.md");
    if exact.is_file() {
        return Some(exact);
    }
    std::fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        let path = entry.path();
        (path.is_file()
            && entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.eq_ignore_ascii_case("skill.md")))
        .then_some(path)
    })
}

fn resolve_skills_state_path(scope: &str, project_dir: Option<&Path>) -> PathBuf {
    let home = jeikcode_config::Config::config_dir();
    match (scope, project_dir) {
        ("workspace", Some(dir)) => {
            migrate_project_state(dir);
            project_state_path(dir)
        }
        _ => {
            migrate_global_state_in(&home);
            global_state_path_in(&home)
        }
    }
}

fn build_skills_config_response(
    scope: &str,
    project_dir: Option<&Path>,
    defaults: bool,
) -> SkillsConfigResponseDto {
    let home = jeikcode_config::Config::config_dir();
    let project_scope_shared = project_dir.is_some_and(skills_project_scope_shared);
    let state_path = resolve_skills_state_path(scope, project_dir);
    let exists = state_path.is_file();
    let stamp = compute_skills_stamp(scope, project_dir);

    let global_skill_state = load_global_skill_state_in(&home);
    let project_skill_state = project_dir
        .map(load_project_skill_state)
        .unwrap_or_default();
    let global_disabled_set = &global_skill_state.disabled;
    let project_disabled_set = &project_skill_state.disabled;
    let (raw_json, disabled, enabled) = if defaults {
        (
            "{\n  \"disabled\": []\n}\n".to_string(),
            Vec::new(),
            Vec::new(),
        )
    } else {
        let raw = if exists {
            std::fs::read_to_string(&state_path)
                .map(|s| s.strip_prefix('\u{feff}').unwrap_or(&s).to_string())
                .unwrap_or_else(|_| "{\n  \"disabled\": []\n}\n".to_string())
        } else {
            "{\n  \"disabled\": []\n}\n".to_string()
        };
        let active_state = if scope == "workspace" {
            &project_skill_state
        } else {
            &global_skill_state
        };
        (
            raw,
            active_state.disabled.iter().cloned().collect(),
            active_state.enabled.iter().cloned().collect(),
        )
    };

    let registry = load_scoped_skill_registry(scope, project_dir);

    let mut skills: Vec<SkillFileInfoDto> = registry
        .all()
        .map(|s| {
            let source_scope = classify_skill_source_scope(
                &s.name,
                &s.source_path,
                &home,
                project_dir,
                project_scope_shared,
            );
            // 仅允许编辑属于当前视图作用域的自建技能（共享家目录场景下的全局技能在工作区视图也可编辑）
            let editable = source_scope != "plugin"
                && (source_scope == scope
                    || (scope == "workspace" && project_scope_shared && source_scope == "global"));
            let bare_name = s
                .name
                .split_once(':')
                .map(|(_, bare)| bare.to_string())
                .unwrap_or_else(|| s.name.clone());
            let raw_content =
                std::fs::read_to_string(&s.source_path).unwrap_or_else(|_| s.content.clone());
            let g_dis = is_skill_disabled(global_disabled_set, &s.name);
            let p_override = project_dir
                .is_some()
                .then(|| skill_project_override(&project_skill_state, &s.name))
                .flatten();
            let p_dis = p_override.unwrap_or(false);
            let eff_dis = p_override.unwrap_or(g_dis);
            SkillFileInfoDto {
                id: s.name.clone(),
                name: bare_name,
                description: s.description.clone(),
                dir: to_display(&s.skill_dir),
                skill_file: to_display(&s.source_path),
                source_scope,
                editable,
                content: raw_content,
                global_disabled: g_dis,
                project_disabled: p_dis,
                project_override: p_override,
                effective_disabled: eff_dis,
                updated_at: skill_timestamp_ms(&s.skill_dir, &s.source_path),
            }
        })
        .collect();
    skills.sort_by(|a, b| match (b.updated_at, a.updated_at) {
        (Some(bt), Some(at)) if bt != at => bt.cmp(&at),
        (Some(_), None) => std::cmp::Ordering::Greater,
        (None, Some(_)) => std::cmp::Ordering::Less,
        _ => a
            .name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.to_lowercase().cmp(&b.id.to_lowercase())),
    });

    SkillsConfigResponseDto {
        scope: scope.to_string(),
        path: to_display(&state_path),
        working_dir: project_dir.filter(|_| scope == "workspace").map(to_display),
        stamp,
        project_scope_shared,
        exists,
        raw_json,
        disabled,
        enabled,
        skills,
    }
}

pub(crate) async fn get_skills_config(
    State(state): State<AppState>,
    Query(q): Query<ScopeQuery>,
) -> impl IntoResponse {
    let scope = normalize_scope(q.scope.as_deref());
    let defaults = q.defaults.unwrap_or(false);
    let project_dir = if scope == "workspace" {
        Some(resolve_capability_project(&state, q.working_dir.as_deref()).await)
    } else {
        None
    };
    Json(build_skills_config_response(
        scope,
        project_dir.as_deref(),
        defaults,
    ))
}

pub(crate) async fn get_skills_stamp(
    State(state): State<AppState>,
    Query(q): Query<ScopeQuery>,
) -> impl IntoResponse {
    let scope = normalize_scope(q.scope.as_deref());
    let project_dir = if scope == "workspace" {
        Some(resolve_capability_project(&state, q.working_dir.as_deref()).await)
    } else {
        None
    };
    let stamp = compute_skills_stamp(scope, project_dir.as_deref());
    Json(serde_json::json!({ "stamp": stamp }))
}

pub(crate) async fn put_skills_config(
    State(state): State<AppState>,
    Json(body): Json<SaveSkillsConfigPayload>,
) -> impl IntoResponse {
    let scope = normalize_scope(body.scope.as_deref());
    let project_dir = if scope == "workspace" {
        Some(resolve_capability_project(&state, body.working_dir.as_deref()).await)
    } else {
        None
    };
    let state_path = resolve_skills_state_path(scope, project_dir.as_deref());

    let text_to_write = if let Some(raw_json) = body.raw_json {
        let raw_clean = raw_json.strip_prefix('\u{feff}').unwrap_or(&raw_json);
        let stripped = strip_json_comments(raw_clean);
        let parsed: Value = match serde_json::from_str(&stripped) {
            Ok(v) => v,
            Err(e) => return bad_request(format!("Invalid skills JSON: {e}")).into_response(),
        };
        let Some(obj) = parsed.as_object() else {
            return bad_request("Skills config root must be a JSON object").into_response();
        };
        if let Some(arr) = obj.get("disabled") {
            if !arr
                .as_array()
                .map(|items| items.iter().all(|v| v.is_string()))
                .unwrap_or(false)
            {
                return bad_request("'disabled' must be an array of skill ids").into_response();
            }
        }
        if raw_clean.ends_with('\n') {
            raw_clean.to_string()
        } else {
            format!("{raw_clean}\n")
        }
    } else if let Some(disabled) = body.disabled {
        let clean: BTreeSet<String> = disabled
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let mut enabled: BTreeSet<String> = match body.enabled {
            Some(list) => list
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            None => read_enabled_ids(&state_path),
        };
        enabled.retain(|id| !is_skill_disabled(&clean, id));
        let payload = SkillScopeState {
            disabled: clean,
            enabled,
        };
        match serde_json::to_string_pretty(&payload) {
            Ok(s) => format!("{s}\n"),
            Err(e) => {
                return internal_error(format!("Serialize skills JSON failed: {e}")).into_response()
            }
        }
    } else {
        return bad_request("Either 'raw_json' or 'disabled' is required").into_response();
    };

    if let Err(e) = write_text_creating_parents(&state_path, &text_to_write) {
        return internal_error(e).into_response();
    }

    let _ = reload_capabilities_and_live_runtime_status(
        &state,
        false,
        scope == "global",
        project_dir.clone(),
    )
    .await;
    publish_global(GlobalWireEvent::CapabilitiesChanged {
        working_dir: project_dir.as_deref().map(to_display),
    });

    let config = build_skills_config_response(scope, project_dir.as_deref(), false);
    Json(serde_json::json!({ "ok": true, "config": config })).into_response()
}

async fn save_skill_file_inner(
    state: AppState,
    body: SaveSkillFilePayload,
    force_create: bool,
) -> (StatusCode, Json<Value>) {
    let is_create = force_create || body.create.unwrap_or(false);
    let scope = if is_create {
        match body.scope.as_deref() {
            Some(raw) => match validate_explicit_scope(Some(raw)) {
                Ok(s) => s,
                Err(e) => return bad_request(e),
            },
            None => "global",
        }
    } else {
        match validate_explicit_scope(body.scope.as_deref()) {
            Ok(s) => s,
            Err(e) => return bad_request(e),
        }
    };
    let project_dir = if scope == "workspace" {
        Some(resolve_capability_project(&state, body.working_dir.as_deref()).await)
    } else {
        None
    };
    let home = jeikcode_config::Config::config_dir();
    let project_scope_shared = project_dir
        .as_deref()
        .is_some_and(skills_project_scope_shared);

    if is_create {
        let folder = match validate_skill_folder_name(&body.name) {
            Ok(n) => n,
            Err(e) => return bad_request(e),
        };
        let skills_root = match (scope, &project_dir) {
            ("workspace", Some(dir)) if !project_scope_shared => {
                dir.join(".jeikcode").join("skills")
            }
            _ => home.join("skills"),
        };
        let skill_dir = skills_root.join(&folder);
        if skill_dir.exists() {
            return conflict(format!("Skill '{folder}' already exists in this scope"));
        }
        let target_file = skill_dir.join("SKILL.md");
        if let Err(e) = write_text_creating_parents(&target_file, &body.content) {
            return internal_error(e);
        }
    } else {
        let lookup = body.id.as_deref().unwrap_or(&body.name).trim();
        let fallback_name = body.name.trim();
        let registry = load_scoped_skill_registry(scope, project_dir.as_deref());
        let Some(existing) = registry
            .get(lookup)
            .or_else(|| registry.get(fallback_name))
            .or_else(|| registry.get(&format!("skills:{fallback_name}")))
        else {
            return bad_request(format!("Skill '{lookup}' not found"));
        };
        let existing_scope = classify_skill_source_scope(
            &existing.name,
            &existing.source_path,
            &home,
            project_dir.as_deref(),
            project_scope_shared,
        );
        if existing_scope == "plugin" {
            return bad_request("Installed plugin skills are read-only");
        }
        let target_path = if existing_scope == scope
            || (scope == "workspace" && project_scope_shared && existing_scope == "global")
        {
            existing.source_path.clone()
        } else {
            return bad_request(format!(
                "Skill '{}' belongs to '{existing_scope}' scope, not '{scope}'",
                existing.name
            ));
        };
        if let Err(e) = write_text_creating_parents(&target_path, &body.content) {
            return internal_error(e);
        }
    }

    let _ = reload_capabilities_and_live_runtime_status(
        &state,
        false,
        scope == "global",
        project_dir.clone(),
    )
    .await;
    publish_global(GlobalWireEvent::CapabilitiesChanged {
        working_dir: project_dir.as_deref().map(to_display),
    });

    let config = build_skills_config_response(scope, project_dir.as_deref(), false);
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "config": config })),
    )
}

pub(crate) async fn post_skill_file(
    State(state): State<AppState>,
    Json(body): Json<SaveSkillFilePayload>,
) -> impl IntoResponse {
    save_skill_file_inner(state, body, true).await
}

pub(crate) async fn put_skill_file(
    State(state): State<AppState>,
    Json(body): Json<SaveSkillFilePayload>,
) -> impl IntoResponse {
    save_skill_file_inner(state, body, false).await
}

pub(crate) async fn delete_skill_file(
    State(state): State<AppState>,
    Json(body): Json<DeleteSkillFilePayload>,
) -> impl IntoResponse {
    let scope = match validate_explicit_scope(body.scope.as_deref()) {
        Ok(s) => s,
        Err(e) => return bad_request(e).into_response(),
    };
    let lookup = body.id.trim();
    if lookup.is_empty() {
        return bad_request("Skill 'id' is required").into_response();
    }
    let project_dir = if scope == "workspace" {
        Some(resolve_capability_project(&state, body.working_dir.as_deref()).await)
    } else {
        None
    };
    let home = jeikcode_config::Config::config_dir();
    let project_scope_shared = project_dir
        .as_deref()
        .is_some_and(skills_project_scope_shared);
    let registry = load_scoped_skill_registry(scope, project_dir.as_deref());
    let Some(existing) = registry.get(lookup) else {
        return bad_request(format!("Skill '{lookup}' not found")).into_response();
    };
    let existing_scope = classify_skill_source_scope(
        &existing.name,
        &existing.source_path,
        &home,
        project_dir.as_deref(),
        project_scope_shared,
    );
    if existing_scope == "plugin" {
        return bad_request("Installed plugin skills cannot be deleted here").into_response();
    }
    let allowed_scope = existing_scope == scope
        || (scope == "workspace" && project_scope_shared && existing_scope == "global");
    if !allowed_scope {
        return bad_request(format!(
            "Skill '{}' belongs to '{existing_scope}' scope, not '{scope}'",
            existing.name
        ))
        .into_response();
    }

    let skill_dir = &existing.skill_dir;
    let real_home = jeikcode_config::util::real_home_dir().unwrap_or_else(|| home.clone());
    let allowed_roots: Vec<PathBuf> = match (scope, project_dir.as_deref()) {
        ("workspace", Some(dir)) => {
            jeikcode_capabilities::skills::runtime_skill_dirs(&real_home, dir)
                .into_iter()
                .filter(|root| path_is_within(root, dir) || project_scope_shared)
                .collect()
        }
        _ => jeikcode_capabilities::skills::global_skill_dirs(&real_home),
    };
    let skill_canon = std::fs::canonicalize(skill_dir).unwrap_or_else(|_| skill_dir.clone());
    let is_inside_root = allowed_roots.iter().any(|root| {
        let root_canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        skill_canon != root_canon && skill_canon.starts_with(&root_canon)
    });
    if !is_inside_root {
        return bad_request("Refusing to delete skill outside managed skills roots")
            .into_response();
    }
    if let Err(e) = std::fs::remove_dir_all(skill_dir) {
        return internal_error(format!("Failed to delete {}: {e}", skill_dir.display()))
            .into_response();
    }
    jeikcode_capabilities::skills::controls::remove_skill_references_in(
        &home,
        project_dir.as_deref(),
        &existing.name,
    );

    let _ = reload_capabilities_and_live_runtime_status(
        &state,
        false,
        scope == "global",
        project_dir.clone(),
    )
    .await;
    publish_global(GlobalWireEvent::CapabilitiesChanged {
        working_dir: project_dir.as_deref().map(to_display),
    });

    let config = build_skills_config_response(scope, project_dir.as_deref(), false);
    Json(serde_json::json!({ "ok": true, "config": config })).into_response()
}

fn copy_dir_safe(src: &Path, dst: &Path, depth: usize) -> Result<(), String> {
    if depth > 16 {
        return Err("Skill package directory nesting exceeds limit".to_string());
    }
    std::fs::create_dir_all(dst).map_err(|e| format!("Failed to create {}: {e}", dst.display()))?;
    let entries =
        std::fs::read_dir(src).map_err(|e| format!("Failed to read {}: {e}", src.display()))?;
    for entry in entries.flatten() {
        let src_path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&src_path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let dst_path = dst.join(entry.file_name());
        if meta.is_dir() {
            copy_dir_safe(&src_path, &dst_path, depth + 1)?;
        } else if meta.is_file() {
            std::fs::copy(&src_path, &dst_path)
                .map_err(|e| format!("Failed to copy {}: {e}", src_path.display()))?;
        }
    }
    Ok(())
}

pub(crate) async fn post_skill_import(
    State(state): State<AppState>,
    Json(body): Json<ImportSkillPayload>,
) -> impl IntoResponse {
    let raw_src = body.source_dir.trim();
    if raw_src.is_empty() {
        return bad_request("source_dir is required").into_response();
    }
    let scope = match body.scope.as_deref() {
        Some(raw) => match validate_explicit_scope(Some(raw)) {
            Ok(s) => s,
            Err(e) => return bad_request(e).into_response(),
        },
        None => "global",
    };
    let src_dir = expand_tilde_path(raw_src);
    if !src_dir.is_dir() {
        return bad_request(format!(
            "Source directory does not exist: {}",
            to_display(&src_dir)
        ))
        .into_response();
    }

    if find_skill_md_in_dir(&src_dir).is_none() {
        return bad_request("Source directory must directly contain SKILL.md").into_response();
    }

    let raw_name = src_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("imported-skill");
    let imported_name = match validate_skill_folder_name(raw_name) {
        Ok(n) => n,
        Err(e) => return bad_request(e).into_response(),
    };

    let project_dir = if scope == "workspace" {
        Some(resolve_capability_project(&state, body.working_dir.as_deref()).await)
    } else {
        None
    };
    let project_scope_shared = project_dir
        .as_deref()
        .is_some_and(skills_project_scope_shared);
    let target_root = match (scope, &project_dir) {
        ("workspace", Some(dir)) if !project_scope_shared => dir.join(".jeikcode").join("skills"),
        _ => jeikcode_config::Config::config_dir().join("skills"),
    };
    let dst_dir = target_root.join(&imported_name);

    let src_canon = std::fs::canonicalize(&src_dir).unwrap_or_else(|_| src_dir.clone());
    let root_canon = canonicalize_with_nonexistent_tail(&target_root);
    let dst_canon = canonicalize_with_nonexistent_tail(&dst_dir);
    if src_canon == dst_canon {
        return bad_request("Source directory is already the installed skill location")
            .into_response();
    }
    if dst_canon.starts_with(&src_canon)
        || root_canon.starts_with(&src_canon)
        || (dst_dir.exists() && src_canon.starts_with(&dst_canon))
    {
        return bad_request(
            "Source directory overlaps target skills directory (ancestor/self loop)",
        )
        .into_response();
    }
    if dst_dir.exists() {
        return conflict(format!(
            "Skill '{imported_name}' already exists in this scope"
        ))
        .into_response();
    }

    if let Err(e) = std::fs::create_dir_all(&target_root) {
        return internal_error(format!("Failed to create {}: {e}", target_root.display()))
            .into_response();
    }
    struct ImportStagingDir(PathBuf);
    impl Drop for ImportStagingDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    static STAGE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = STAGE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let staging_root = target_root.join(format!(
        ".jeikcode-import-staging-{}-{}",
        std::process::id(),
        seq
    ));
    if let Err(e) = std::fs::create_dir(&staging_root) {
        return internal_error(format!(
            "Failed to create staging directory in {}: {e}",
            target_root.display()
        ))
        .into_response();
    }
    let staging = ImportStagingDir(staging_root);
    let staged_pkg = staging.0.join(&imported_name);
    if let Err(e) = copy_dir_safe(&src_dir, &staged_pkg, 0) {
        return internal_error(e).into_response();
    }
    if dst_dir.exists() {
        return conflict(format!(
            "Skill '{imported_name}' already exists in this scope"
        ))
        .into_response();
    }
    if let Err(e) = std::fs::rename(&staged_pkg, &dst_dir) {
        return internal_error(format!(
            "Failed to install skill to {}: {e}",
            dst_dir.display()
        ))
        .into_response();
    }

    let _ = reload_capabilities_and_live_runtime_status(
        &state,
        false,
        scope == "global",
        project_dir.clone(),
    )
    .await;
    publish_global(GlobalWireEvent::CapabilitiesChanged {
        working_dir: project_dir.as_deref().map(to_display),
    });

    let config = build_skills_config_response(scope, project_dir.as_deref(), false);
    Json(serde_json::json!({
        "ok": true,
        "imported_name": imported_name,
        "config": config
    }))
    .into_response()
}

// ---------------------------------------------------------------------------
// Prompts Config & Active-Tab Stamp APIs (`GET/PUT /api/prompts/config`, `GET /api/prompts/stamp`)
// ---------------------------------------------------------------------------

pub(crate) async fn get_prompts_config(
    State(state): State<AppState>,
    Query(q): Query<ScopeQuery>,
) -> impl IntoResponse {
    let scope = normalize_scope(q.scope.as_deref()).to_string();
    let defaults = q.defaults.unwrap_or(false);
    let working_dir = if scope == "workspace" {
        Some(resolve_capability_project(&state, q.working_dir.as_deref()).await)
    } else {
        None
    };

    match tokio::task::spawn_blocking(move || {
        load_prompts_config_for_api(&scope, working_dir.as_deref(), defaults)
    })
    .await
    {
        Ok(Ok(resp)) => Json(resp).into_response(),
        Ok(Err(err)) => bad_request(err).into_response(),
        Err(join_err) => internal_error(join_err.to_string()).into_response(),
    }
}

pub(crate) async fn put_prompts_config(
    State(state): State<AppState>,
    Json(mut req): Json<SavePromptsConfigRequest>,
) -> impl IntoResponse {
    let scope = normalize_scope(Some(&req.scope)).to_string();
    req.scope = scope.clone();
    let resolved_working_dir = if scope == "workspace" {
        let dir = resolve_capability_project(&state, req.working_dir.as_deref()).await;
        req.working_dir = Some(to_display(&dir));
        Some(dir)
    } else {
        req.working_dir = None;
        None
    };
    let event_working_dir = resolved_working_dir.as_ref().map(|p| to_display(p));

    match tokio::task::spawn_blocking(move || save_prompts_config_for_api(req)).await {
        Ok(Ok(config)) => {
            publish_global(GlobalWireEvent::PromptsChanged {
                scope,
                working_dir: event_working_dir,
            });
            Json(serde_json::json!({ "ok": true, "config": config })).into_response()
        }
        Ok(Err(err)) => bad_request(err).into_response(),
        Err(join_err) => internal_error(join_err.to_string()).into_response(),
    }
}

pub(crate) async fn get_prompts_stamp(
    State(state): State<AppState>,
    Query(q): Query<ScopeQuery>,
) -> impl IntoResponse {
    let scope = normalize_scope(q.scope.as_deref()).to_string();
    let working_dir = if scope == "workspace" {
        Some(resolve_capability_project(&state, q.working_dir.as_deref()).await)
    } else {
        None
    };

    match tokio::task::spawn_blocking(move || {
        compute_prompts_stamp_for_api(&scope, working_dir.as_deref())
    })
    .await
    {
        Ok(stamp) => Json(serde_json::json!({ "stamp": stamp })).into_response(),
        Err(join_err) => internal_error(join_err.to_string()).into_response(),
    }
}

pub(crate) fn register_settings_routes(router: Router<AppState>) -> Router<AppState> {
    router
        .route("/api/mcp/config", get(get_mcp_config).put(put_mcp_config))
        .route("/api/mcp/stamp", get(get_mcp_stamp))
        .route(
            "/api/skills/config",
            get(get_skills_config).put(put_skills_config),
        )
        .route("/api/skills/stamp", get(get_skills_stamp))
        .route(
            "/api/skills/file",
            post(post_skill_file)
                .put(put_skill_file)
                .delete(delete_skill_file),
        )
        .route("/api/skills/import", post(post_skill_import))
        .route(
            "/api/prompts/config",
            get(get_prompts_config).put(put_prompts_config),
        )
        .route("/api/prompts/stamp", get(get_prompts_stamp))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{chat_test_state, ScopedChatHome};
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    fn test_router(state: AppState) -> Router {
        register_settings_routes(Router::new()).with_state(state)
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn prompts_config_and_stamp_roundtrip() {
        let home = ScopedChatHome::new();
        let state = chat_test_state(&home);
        let app = test_router(state);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/prompts/config?scope=global")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let mut cfg: Value = serde_json::from_slice(&bytes).unwrap();
        let stamp_before = cfg["stamp"].as_str().unwrap().to_string();
        assert!(!stamp_before.is_empty());

        // Built-in Environment has no file_path and no Git branch
        let sys0 = &cfg["system_blocks"][0];
        assert_eq!(sys0["label"], "Environment");
        assert!(sys0.get("file_path").is_none() || sys0["file_path"].is_null());
        assert!(!sys0["content"].as_str().unwrap().contains("Git branch:"));

        // Reject illegal filename on PUT
        let mut bad_cfg = cfg.clone();
        bad_cfg["user_blocks"] = serde_json::json!([
            {
                "id": "bad",
                "label": "bad/name",
                "role": "user",
                "kind": "custom",
                "source": "global",
                "readonly": false,
                "deletable": true,
                "enabled": true,
                "content": "hello"
            }
        ]);
        let bad_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/prompts/config")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&bad_cfg).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        // Save valid custom block & verify stamp endpoint advances
        cfg["user_blocks"] = serde_json::json!([
            {
                "id": "team_style",
                "label": "Team Style",
                "role": "user",
                "kind": "custom",
                "source": "global",
                "readonly": false,
                "deletable": true,
                "enabled": true,
                "content": "Always check edge cases."
            }
        ]);
        let put_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/prompts/config")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&cfg).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_resp.status(), StatusCode::OK);

        let stamp_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/prompts/stamp?scope=global")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stamp_resp.status(), StatusCode::OK);
        let stamp_json: Value = serde_json::from_slice(
            &axum::body::to_bytes(stamp_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_ne!(stamp_json["stamp"].as_str().unwrap(), stamp_before);

        // `?defaults=1`（前端“恢复默认”使用数字布尔参数）必须返回 200 及出厂默认配置，不能报错 400
        let defaults_resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/prompts/config?scope=global&defaults=1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(defaults_resp.status(), StatusCode::OK);
        let defaults_json: Value = serde_json::from_slice(
            &axum::body::to_bytes(defaults_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        // 恢复默认必须带回随包内置的用户区资产（Toolcall Batch），而不是空列表。
        // 见 `custom_prompts::embedded_default_prompts_dir`；用户自定义块不在默认集内。
        let default_user_blocks = defaults_json["user_blocks"].as_array().unwrap();
        assert_eq!(default_user_blocks.len(), 1);
        assert_eq!(default_user_blocks[0]["label"], "Toolcall Batch");
        assert_eq!(default_user_blocks[0]["role"], "user");
        assert_eq!(default_user_blocks[0]["kind"], "core_editable");
        assert_eq!(default_user_blocks[0]["enabled"], true);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn skills_config_and_import_and_mcp_config_roundtrip() {
        let home = ScopedChatHome::new();
        let state = chat_test_state(&home);
        let app = test_router(state);

        // Prepare external skill package
        let src_pkg = tempfile::tempdir().unwrap();
        let pkg_dir = src_pkg.path().join("my-custom-skill");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join("SKILL.md"),
            "---\nname: my-custom-skill\ndescription: Imported test skill\n---\nBody text\n",
        )
        .unwrap();

        let import_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/skills/import")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "source_dir": pkg_dir.to_string_lossy(),
                            "scope": "global"
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(import_resp.status(), StatusCode::OK);

        // Save skills disabled list -> writes to skills/disabled.json
        let put_skills = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/skills/config")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "scope": "global",
                            "disabled": ["my-custom-skill"]
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_skills.status(), StatusCode::OK);
        let skills_body: Value = serde_json::from_slice(
            &axum::body::to_bytes(put_skills.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let skills_path = skills_body["config"]["path"].as_str().unwrap();
        assert!(skills_path
            .replace('\\', "/")
            .ends_with("skills/disabled.json"));
        assert!(PathBuf::from(skills_path).is_file());
        assert_eq!(
            expand_tilde_path("~/.jeikcode/preferences/memory.md"),
            jeikcode_config::Config::config_dir()
                .join("preferences")
                .join("memory.md")
        );

        // Save global MCP config & verify GET reads it back
        let put_mcp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/mcp/config")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "scope": "global",
                            "servers": [{
                                "name": "echo",
                                "transport": "stdio",
                                "command": "node",
                                "args": ["-v"],
                                "disabled": false
                            }]
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_mcp.status(), StatusCode::OK);

        let get_mcp = app
            .oneshot(
                Request::builder()
                    .uri("/api/mcp/config?scope=global")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_mcp.status(), StatusCode::OK);
        let mcp_json: Value = serde_json::from_slice(
            &axum::body::to_bytes(get_mcp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(mcp_json["servers"][0]["name"], "echo");
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn skills_local_namespace_editability_and_scope_enforcement() {
        assert!(is_plugin_skill_name("myplugin:helper"));
        assert!(!is_plugin_skill_name("skills:local-edit"));
        assert!(!is_plugin_skill_name("local-edit"));

        let home = ScopedChatHome::new();
        let state = chat_test_state(&home);
        let app = test_router(state);

        // Create a global skill via POST /api/skills/file
        let create_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/skills/file")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "scope": "global",
                            "name": "local-edit",
                            "content": "---\nname: local-edit\ndescription: Local test\n---\nInitial body\n"
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_resp.status(), StatusCode::OK);

        // Verify local skill (including `skills:` prefix if assigned) is editable in global scope
        let get_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/skills/config?scope=global")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_resp.status(), StatusCode::OK);
        let cfg: Value = serde_json::from_slice(
            &axum::body::to_bytes(get_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let skill_entry = cfg["skills"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "local-edit")
            .expect("created skill should be listed");
        assert_eq!(skill_entry["source_scope"], "global");
        assert_eq!(skill_entry["editable"], true);
        let skill_id = skill_entry["id"].as_str().unwrap().to_string();
        let skill_file = PathBuf::from(skill_entry["skill_file"].as_str().unwrap());

        // Reject PUT without explicit valid scope or with mismatched workspace scope
        for bad_payload in [
            serde_json::json!({ "id": skill_id, "name": "local-edit", "content": "hijack" }),
            serde_json::json!({ "scope": "invalid", "id": skill_id, "name": "local-edit", "content": "hijack" }),
            serde_json::json!({ "scope": "workspace", "id": skill_id, "name": "local-edit", "content": "hijack" }),
        ] {
            let bad_put = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("PUT")
                        .uri("/api/skills/file")
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&bad_payload).unwrap()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(bad_put.status(), StatusCode::BAD_REQUEST);
        }
        assert!(std::fs::read_to_string(&skill_file)
            .unwrap()
            .contains("Initial body"));

        // Accept PUT with matching explicit global scope
        let ok_put = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/skills/file")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "scope": "global",
                            "id": skill_id,
                            "name": "local-edit",
                            "content": "---\nname: local-edit\ndescription: Local test\n---\nUpdated body\n"
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_put.status(), StatusCode::OK);
        assert!(std::fs::read_to_string(&skill_file)
            .unwrap()
            .contains("Updated body"));

        // Reject invalid skill folder names
        let long_name = "a".repeat(65);
        for bad_name in [
            ".", "..", ".hidden", "-dash", "trail.", "trail ", " lead", "CON", "com1.txt", "a/b",
            &long_name,
        ] {
            let bad_create = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/skills/file")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            serde_json::to_vec(&serde_json::json!({
                                "scope": "global",
                                "name": bad_name,
                                "content": "x"
                            }))
                            .unwrap(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                bad_create.status(),
                StatusCode::BAD_REQUEST,
                "expected 400 for skill folder name {bad_name:?}"
            );
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn skills_import_conflict_and_loop_protection() {
        let home = ScopedChatHome::new();
        let state = chat_test_state(&home);
        let app = test_router(state);

        let src_parent = tempfile::tempdir().unwrap();
        let pkg_dir = src_parent.path().join("loop-safe-skill");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join("SKILL.md"),
            "---\nname: loop-safe-skill\ndescription: Import test\n---\nHello\n",
        )
        .unwrap();

        let first = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/skills/import")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "source_dir": pkg_dir.to_string_lossy(),
                            "scope": "global"
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::OK);

        // Distinct directory targeting already installed name -> 409 CONFLICT
        let dup_parent = tempfile::tempdir().unwrap();
        let dup_dir = dup_parent.path().join("loop-safe-skill");
        std::fs::create_dir_all(&dup_dir).unwrap();
        std::fs::write(dup_dir.join("SKILL.md"), "duplicate").unwrap();
        let second = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/skills/import")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "source_dir": dup_dir.to_string_lossy(),
                            "scope": "global"
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(second.status(), StatusCode::CONFLICT);

        // Self/ancestor directory with SKILL.md -> 400 BAD_REQUEST
        let skills_root = jeikcode_config::Config::config_dir().join("skills");
        std::fs::write(skills_root.join("SKILL.md"), "ancestor").unwrap();
        let ancestor_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/skills/import")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "source_dir": skills_root.to_string_lossy(),
                            "scope": "global"
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ancestor_resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn mcp_config_preserves_auth_extra_validates_bounds_and_strips_bom() {
        let home = ScopedChatHome::new();
        let state = chat_test_state(&home);
        let app = test_router(state);

        let mcp_path = global_mcp_path();
        std::fs::create_dir_all(mcp_path.parent().unwrap()).unwrap();
        std::fs::write(
            &mcp_path,
            "\u{feff}// comment header\n{\n  \"mcpServers\": {\n    \"remote\": {\n      \"url\": \"https://mcp.example.com/sse\",\n      \"headers\": { \"Authorization\": \"Bearer tok\" },\n      \"auth\": { \"type\": \"oauth\", \"clientId\": \"cid\" },\n      \"maxConcurrentCalls\": 16,\n      \"scope\": \"global\",\n      \"timeout_ms\": 5000,\n      \"cwd\": \"/tmp/custom\"\n    }\n  }\n}\n",
        )
        .unwrap();

        let get_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/mcp/config?scope=global")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_resp.status(), StatusCode::OK);
        let cfg: Value = serde_json::from_slice(
            &axum::body::to_bytes(get_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(cfg.get("parse_error").is_none() || cfg["parse_error"].is_null());
        assert!(!cfg["raw_json"].as_str().unwrap().starts_with('\u{feff}'));
        let srv = &cfg["servers"][0];
        assert_eq!(srv["auth"]["type"], "oauth");
        assert_eq!(srv["extra"]["cwd"], "/tmp/custom");
        assert_eq!(srv["maxConcurrentCalls"], 16);
        assert_eq!(srv["scope"], "global");
        assert_eq!(srv["timeout_ms"], 5000);

        // Structured PUT roundtrip preserves auth & extra
        let put_ok = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/mcp/config")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "scope": "global",
                            "servers": [srv]
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_ok.status(), StatusCode::OK);
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&mcp_path).unwrap()).unwrap();
        assert_eq!(saved["mcpServers"]["remote"]["auth"]["clientId"], "cid");
        assert_eq!(saved["mcpServers"]["remote"]["cwd"], "/tmp/custom");
        assert_eq!(saved["mcpServers"]["remote"]["maxConcurrentCalls"], 16);

        // Out-of-bounds validation checks
        for (field, val) in [
            ("maxConcurrentCalls", serde_json::json!(0)),
            ("maxConcurrentCalls", serde_json::json!(65)),
            ("timeout_ms", serde_json::json!(0)),
            ("scope", serde_json::json!("invalid_scope")),
        ] {
            let mut bad_srv = srv.clone();
            bad_srv[field] = val;
            let bad_put = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("PUT")
                        .uri("/api/mcp/config")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            serde_json::to_vec(&serde_json::json!({
                                "scope": "global",
                                "servers": [bad_srv]
                            }))
                            .unwrap(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                bad_put.status(),
                StatusCode::BAD_REQUEST,
                "expected 400 for {field}"
            );
        }

        // BOM stripped on raw_json save
        let put_bom = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/mcp/config")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "scope": "global",
                            "raw_json": "\u{feff}{\n  \"mcpServers\": {}\n}"
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_bom.status(), StatusCode::OK);
        assert!(!std::fs::read_to_string(&mcp_path)
            .unwrap()
            .starts_with('\u{feff}'));

        // Corrupt existing mcp.json prevents silent clobber on structured PUT
        std::fs::write(&mcp_path, "{ broken json").unwrap();
        let bad_overwrite = app
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/mcp/config")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "scope": "global",
                            "servers": [{
                                "name": "echo",
                                "transport": "stdio",
                                "command": "node"
                            }]
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_overwrite.status(), StatusCode::BAD_REQUEST);
        assert_eq!(std::fs::read_to_string(&mcp_path).unwrap(), "{ broken json");
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn global_mcp_config_and_status_ignore_workspace_disabled_and_overrides() {
        let home = ScopedChatHome::new();
        let workspace = tempfile::tempdir().unwrap();
        let state = chat_test_state(&home);
        state.project.write().await.working_dir = workspace.path().to_path_buf();
        let app = register_settings_routes(Router::new())
            .route("/api/mcp/status", get(crate::mcp_status))
            .with_state(state);

        let global_path = global_mcp_path();
        std::fs::create_dir_all(global_path.parent().unwrap()).unwrap();
        std::fs::write(
            &global_path,
            serde_json::to_string_pretty(&serde_json::json!({
                "mcpServers": {
                    "ddg-search": {
                        "url": "http://127.0.0.1:9/ddg",
                        "scope": "global",
                        "timeout_ms": 100
                    },
                    "remote-global": {
                        "url": "http://127.0.0.1:9/remote",
                        "timeout_ms": 100
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        // Untrusted workspace disables ddg-search, overrides remote-global, and defines ws-only.
        std::fs::write(
            workspace.path().join(".mcp.json"),
            serde_json::to_string_pretty(&serde_json::json!({
                "mcpServers": {
                    "ddg-search": { "disabled": true },
                    "remote-global": { "url": "http://127.0.0.1:9/ws-override" },
                    "ws-only": { "url": "http://127.0.0.1:9/ws" }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let global_cfg_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/mcp/config?scope=global")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(global_cfg_resp.status(), StatusCode::OK);
        let global_cfg: Value = serde_json::from_slice(
            &axum::body::to_bytes(global_cfg_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(global_cfg["working_dir"].is_null());
        assert!(
            global_cfg["statuses"].get("ddg-search").is_some(),
            "global MCP status must include ddg-search even when workspace disables it: {:?}",
            global_cfg["statuses"]
        );
        assert!(
            global_cfg["statuses"].get("remote-global").is_some(),
            "global MCP status must not be blocked by untrusted workspace override: {:?}",
            global_cfg["statuses"]
        );
        assert!(global_cfg["statuses"].get("ws-only").is_none());

        let global_status_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/mcp/status?scope=global")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(global_status_resp.status(), StatusCode::OK);
        let global_status: Value = serde_json::from_slice(
            &axum::body::to_bytes(global_status_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(global_status["trusted"], true);
        assert_eq!(global_status["blocked"].as_array().unwrap().len(), 0);
        let global_names: Vec<&str> = global_status["servers"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row["name"].as_str())
            .collect();
        assert!(global_names.contains(&"ddg-search"));
        assert!(global_names.contains(&"remote-global"));
        assert!(!global_names.contains(&"ws-only"));

        // Workspace status (defaulting to state.project) still respects workspace disabled & trust gate.
        let ws_status_resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/mcp/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ws_status_resp.status(), StatusCode::OK);
        let ws_status: Value = serde_json::from_slice(
            &axum::body::to_bytes(ws_status_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let ws_names: Vec<&str> = ws_status["servers"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row["name"].as_str())
            .collect();
        assert!(
            !ws_names.contains(&"ddg-search"),
            "workspace view must still honor workspace disabled marker"
        );
        let blocked_names: Vec<&str> = ws_status["blocked"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(blocked_names.contains(&"remote-global"));
        assert!(blocked_names.contains(&"ws-only"));
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn skills_scope_isolation_stamp_defaults_jsonc_and_delete() {
        let home = ScopedChatHome::new();
        let workspace = tempfile::tempdir().unwrap();
        let state = chat_test_state(&home);
        state.project.write().await.working_dir = workspace.path().to_path_buf();
        let app = register_settings_routes(Router::new()).with_state(state);

        // Create one global skill and one workspace skill
        let global_skill_dir = home.path().join("skills").join("g-skill");
        std::fs::create_dir_all(&global_skill_dir).unwrap();
        std::fs::write(
            global_skill_dir.join("SKILL.md"),
            "---\nname: g-skill\ndescription: Global skill\n---\n# G\n",
        )
        .unwrap();
        let ws_skill_dir = workspace
            .path()
            .join(".jeikcode")
            .join("skills")
            .join("w-skill");
        std::fs::create_dir_all(&ws_skill_dir).unwrap();
        std::fs::write(
            ws_skill_dir.join("SKILL.md"),
            "---\nname: w-skill\ndescription: Workspace skill\n---\n# W\n",
        )
        .unwrap();

        // Global view must NOT expose workspace skills even though state.project == workspace
        let g_cfg_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/skills/config?scope=global")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(g_cfg_resp.status(), StatusCode::OK);
        let g_cfg: Value = serde_json::from_slice(
            &axum::body::to_bytes(g_cfg_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let g_skills = g_cfg["skills"].as_array().unwrap();
        assert!(g_skills
            .iter()
            .any(|s| s["name"] == "g-skill" && s["editable"] == true));
        assert!(!g_skills.iter().any(|s| s["name"] == "w-skill"));
        assert!(!g_cfg["stamp"].as_str().unwrap().is_empty());

        // Workspace view sees both, but ONLY workspace skill is editable
        let ws_cfg_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/skills/config?scope=workspace")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ws_cfg_resp.status(), StatusCode::OK);
        let ws_cfg: Value = serde_json::from_slice(
            &axum::body::to_bytes(ws_cfg_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let ws_skills = ws_cfg["skills"].as_array().unwrap();
        assert!(ws_skills
            .iter()
            .any(|s| s["name"] == "w-skill" && s["editable"] == true));
        assert!(ws_skills
            .iter()
            .any(|s| s["name"] == "g-skill" && s["editable"] == false));

        // JSONC + BOM accepted by PUT /api/skills/config
        let put_skills = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/skills/config")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "scope": "global",
                            "raw_json": "\u{feff}// comment\n{\n  \"disabled\": [\"skills:g-skill\"]\n}"
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_skills.status(), StatusCode::OK);

        // ?defaults=1 returns empty disabled without overwriting disk
        let defaults_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/skills/config?scope=global&defaults=1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(defaults_resp.status(), StatusCode::OK);
        let def_cfg: Value = serde_json::from_slice(
            &axum::body::to_bytes(defaults_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(def_cfg["disabled"].as_array().unwrap().len(), 0);
        assert!(load_global_disabled_skills().contains("skills:g-skill"));

        // DELETE /api/skills/file removes workspace skill cleanly and bumps workspace skills stamp
        let stamp_before = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/skills/stamp?scope=workspace")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let stamp_before_val: Value = serde_json::from_slice(
            &axum::body::to_bytes(stamp_before.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();

        let del_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/skills/file")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "scope": "workspace",
                            "id": "skills:w-skill"
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_resp.status(), StatusCode::OK);
        assert!(!ws_skill_dir.exists());

        let stamp_after = app
            .oneshot(
                Request::builder()
                    .uri("/api/skills/stamp?scope=workspace")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let stamp_after_val: Value = serde_json::from_slice(
            &axum::body::to_bytes(stamp_after.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_ne!(stamp_before_val["stamp"], stamp_after_val["stamp"]);
    }

    #[test]
    fn mcp_entry_dto_round_trips_description_outside_extra() {
        let raw = serde_json::json!({
            "command": "npx",
            "args": ["-y", "example-mcp"],
            "description": "Reverse engineering tools"
        });
        let dto = entry_value_to_dto("rea", &raw);
        assert_eq!(
            dto.description.as_deref(),
            Some("Reverse engineering tools")
        );
        assert!(
            dto.extra
                .as_ref()
                .is_none_or(|extra| !extra.contains_key("description")),
            "description must be a first-class field, not extra"
        );
        let written = dto_to_entry_value(&dto, Some(&raw)).unwrap();
        assert_eq!(written["description"], "Reverse engineering tools");

        let mut blank = dto.clone();
        blank.description = Some("   ".to_string());
        let cleaned = dto_to_entry_value(&blank, Some(&raw)).unwrap();
        assert!(
            cleaned.get("description").is_none(),
            "blank description should be omitted"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn global_mcp_config_reuses_matching_project_slot_status() {
        let home = ScopedChatHome::new();
        let workspace = tempfile::tempdir().unwrap();
        let state = chat_test_state(&home);
        state.project.write().await.working_dir = workspace.path().to_path_buf();
        let app = register_settings_routes(Router::new()).with_state(state.clone());

        let global_path = global_mcp_path();
        std::fs::create_dir_all(global_path.parent().unwrap()).unwrap();
        std::fs::write(
            &global_path,
            serde_json::json!({
                "mcpServers": {
                    "reuse-me": {
                        "url": "http://127.0.0.1:9/reuse",
                        "scope": "project",
                        "timeout_ms": 100
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        // 预先把同一配置塞进当前工作区槽位，验证 global 配置接口直接复用且不另起重复连接。
        let global_cfg = jeikcode_capabilities::mcp::load_global_mcp_config()
            .unwrap()
            .into_iter()
            .find(|cfg| cfg.name == "reuse-me")
            .unwrap();
        let proj_reg = std::sync::Arc::new(jeikcode_capabilities::mcp::McpRegistry::new());
        let _ = proj_reg.add_server(global_cfg).await;
        state.mcp_pool.replace(workspace.path(), proj_reg).await;

        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/mcp/config?scope=global")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = serde_json::from_slice(
            &axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(body["statuses"].get("reuse-me").is_some());
    }
}
