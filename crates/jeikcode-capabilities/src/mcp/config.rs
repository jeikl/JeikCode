//! MCP configuration loading.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};

/// MCP server transport configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpTransportConfig {
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
        timeout_ms: Option<u64>,
    },
    Http {
        url: String,
        headers: BTreeMap<String, String>,
        auth: Option<McpHttpAuthConfig>,
        timeout_ms: Option<u64>,
    },
}

/// Authentication configuration for HTTP MCP servers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpHttpAuthConfig {
    OAuth(McpOAuthConfig),
}

/// OAuth configuration for HTTP MCP servers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpOAuthConfig {
    /// Human-readable/provider compatibility name. Older configs only set this.
    pub provider: Option<String>,
    /// Optional authorization server issuer URL.
    pub issuer: Option<String>,
    /// Optional protected resource metadata URL or fixed resource identifier.
    pub resource: Option<String>,
    /// Optional pre-registered OAuth client id.
    pub client_id: Option<String>,
    /// Optional environment variable containing a confidential client secret.
    pub client_secret_env: Option<String>,
    /// Optional requested scopes.
    pub scopes: Vec<String>,
}

/// MCP server configuration.
#[derive(Debug, Clone)]
pub struct McpServerConfig {
    pub name: String,
    pub disabled: bool,
    /// Human-readable summary supplied by the user or plugin.
    pub description: String,
    pub config: McpTransportConfig,
    /// Where this server config was loaded from (user-level or project-level).
    pub source: McpConfigSource,
    /// `trust: true` in the config ⇒ every tool from this server is auto-approved
    /// (the approval prompt is skipped). MCP servers are external code, so this is
    /// OPT-IN per server.
    pub trust: bool,
    /// Per-tool auto-approve allowlist (the `autoApprove` array): bare tool names
    /// (e.g. `["query", "search"]`) whose calls skip the approval prompt.
    pub auto_approve: Vec<String>,
    /// Per-registry backpressure bound for this server. Project-scoped servers
    /// share it across project sessions; session-scoped servers get one bound
    /// per isolated session registry.
    pub max_concurrent_calls: usize,
    /// Connection/process ownership boundary. Project is backward-compatible;
    /// Session gives every live coding session an isolated transport instance.
    pub scope: McpScope,
}

impl McpServerConfig {
    /// Transport identity used to decide whether a live process must be recycled.
    /// Trust / auto-approve changes do not count: those apply without a restart.
    pub fn spawn_identity(&self) -> String {
        format!(
            "{:?}|max_concurrent={}",
            self.config, self.max_concurrent_calls
        )
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum McpScope {
    #[default]
    Project,
    Session,
    Global,
}

pub const DEFAULT_MAX_CONCURRENT_CALLS: usize = 8;
pub const MAX_MAX_CONCURRENT_CALLS: usize = 64;

/// Configuration source for a server.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum McpConfigSource {
    Project,
    User,
}

impl McpConfigSource {
    /// Returns the string representation for telemetry JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            McpConfigSource::Project => "project",
            McpConfigSource::User => "global",
        }
    }
}

/// Spawned-command hard lifetime in ms (`[tools.bash] max_timeout_secs`).
/// MCP progress-reset idle waits still cannot outlive this.
pub fn hard_cap_ms() -> u64 {
    let path = jeikcode_config::config::Config::default_path();
    let max_secs = if path.is_file() {
        jeikcode_config::config::Config::load(&path)
            .ok()
            .map(|c| c.tools.bash.max_timeout_secs.max(1))
            .unwrap_or(3600)
    } else {
        3600
    };
    max_secs.saturating_mul(1000).max(1)
}

/// Resolve an MCP JSON-RPC / tool-call **idle** budget.
///
/// `mcp.json` `timeout_ms` wins when set; otherwise `[tools.timeouts] mcp_secs`.
/// This is the gap with no new bytes / no `notifications/progress`. A slow but
/// progressing call keeps running until [`hard_cap_ms`].
pub fn resolve_timeout_ms(configured: Option<u64>) -> u64 {
    let timeouts = jeikcode_config::config::ToolTimeoutsConfig::load_effective();
    let default_ms = timeouts.mcp_secs.saturating_mul(1000).max(1);
    configured.unwrap_or(default_ms).max(1).min(hard_cap_ms())
}

/// Raw MCP config file format (for deserialization).
#[derive(Debug, Deserialize)]
struct McpConfigFile {
    /// JSON key `mcpServers`（与 Cursor 等工具一致）；`servers` 仍可作为别名读取旧配置。
    #[serde(default, rename = "mcpServers", alias = "servers")]
    mcp_servers: BTreeMap<String, McpServerEntry>,
}

#[derive(Debug, Deserialize)]
struct McpServerEntry {
    /// Optional human-readable server summary for the model-visible MCP catalog.
    #[serde(default)]
    description: Option<String>,
    /// Ignored for transport selection (stdio vs HTTP is inferred from `command` vs `url`).
    /// Accepted so configs copied from Claude / Cursor validate.
    #[serde(default, rename = "type")]
    _transport_hint: Option<String>,
    #[serde(default)]
    disabled: Option<bool>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    args: Option<Vec<String>>,
    #[serde(default)]
    env: Option<BTreeMap<String, String>>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    headers: Option<BTreeMap<String, String>>,
    #[serde(default)]
    auth: Option<McpAuthEntry>,
    #[serde(default)]
    timeout_ms: Option<u64>,
    /// `trust: true` ⇒ auto-approve every tool from this server (skip the prompt).
    #[serde(default)]
    trust: bool,
    /// `autoApprove: ["query", ...]` ⇒ per-tool auto-approve allowlist.
    #[serde(default, rename = "autoApprove", alias = "auto_approve")]
    auto_approve: Vec<String>,
    /// Per-project shared transport concurrency. Stateful servers can set 1;
    /// stateless/high-latency servers normally keep the default of 8.
    #[serde(
        default,
        rename = "maxConcurrentCalls",
        alias = "max_concurrent_calls",
        alias = "max_in_flight"
    )]
    max_concurrent_calls: Option<usize>,
    #[serde(default)]
    scope: Option<McpScope>,
}

use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct McpAuthEntry {
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    issuer: Option<String>,
    #[serde(default)]
    resource: Option<String>,
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    client_secret_env: Option<String>,
    #[serde(default)]
    scopes: Vec<String>,
    #[serde(default)]
    bearer: Option<String>,
    #[serde(default)]
    header: Option<String>,
}

#[derive(Debug, Clone)]
struct ParsedHttpAuth {
    oauth: Option<McpHttpAuthConfig>,
    headers: BTreeMap<String, String>,
}

/// 返回全局 MCP 配置文件路径（`$JEIKCODE_HOME/mcp.json`）。
pub fn global_mcp_path() -> PathBuf {
    crate::mcp::util::config_dir().join("mcp.json")
}

/// 解析项目级 MCP 配置文件路径：优先使用 `<project>/.jeikcode/mcp.json`（若存在），
/// 否则回退（或新建）为 `<project>/.mcp.json` 以兼容既有跨工具规范。
pub fn resolve_project_mcp_path(project_dir: &Path) -> PathBuf {
    let nested = project_dir.join(".jeikcode").join("mcp.json");
    if nested.is_file() {
        nested
    } else {
        project_dir.join(".mcp.json")
    }
}

fn mcp_paths_match(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    if crate::pathnorm::path_case_key(left) == crate::pathnorm::path_case_key(right) {
        return true;
    }
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(l), Ok(r)) => l == r,
        _ => match (
            left.parent().and_then(|p| std::fs::canonicalize(p).ok()),
            right.parent().and_then(|p| std::fs::canonicalize(p).ok()),
        ) {
            (Some(lp), Some(rp)) => lp == rp && left.file_name() == right.file_name(),
            _ => false,
        },
    }
}

/// True when the resolved project MCP config file IS the global MCP config file
/// (for example when the active project directory is the user's home directory `~`).
pub fn mcp_project_scope_shared(project_dir: &Path) -> bool {
    mcp_paths_match(&resolve_project_mcp_path(project_dir), &global_mcp_path())
}

/// Load all configured MCP servers from project and user levels, including disabled servers.
///
/// Disabled status follows local-over-global precedence: a project entry (definition or
/// `{ "disabled": true | false }` marker) overrides the global `disabled` state; otherwise
/// the global state stands.
pub fn load_all_mcp_configs(project_dir: &Path) -> Result<Vec<McpServerConfig>> {
    let global_path = global_mcp_path();
    let project_path = resolve_project_mcp_path(project_dir);
    let shared = mcp_paths_match(&project_path, &global_path);
    let global_disabled: std::collections::BTreeSet<String> = read_raw_servers(&global_path)
        .into_iter()
        .filter(|(_, entry)| entry_is_disabled(entry))
        .map(|(name, _)| name)
        .collect();
    let project_overrides: BTreeMap<String, bool> = if shared {
        BTreeMap::new()
    } else {
        read_raw_servers(&project_path)
            .into_iter()
            .filter_map(|(name, entry)| entry_disabled_override(&entry).map(|d| (name, d)))
            .collect()
    };

    let user_config = load_config_file(&global_path, McpConfigSource::User)?;

    let project_config = if shared {
        Vec::new()
    } else {
        load_config_file(&project_path, McpConfigSource::Project)?
    };

    let mut merged: BTreeMap<String, McpServerConfig> = BTreeMap::new();

    for config in user_config {
        merged.insert(config.name.clone(), config);
    }

    for config in project_config {
        merged.insert(config.name.clone(), config);
    }

    Ok(merged
        .into_values()
        .map(|mut c| {
            let g_dis = global_disabled.contains(&c.name);
            c.disabled = project_overrides.get(&c.name).copied().unwrap_or(g_dis);
            c
        })
        .collect())
}

/// Load and merge MCP configurations from project and user levels, filtering out disabled servers.
///
/// Project config (`.mcp.json` or `.jeikcode/mcp.json`) overrides user config
/// (`JEIKCODE_HOME/mcp.json`) for both a server's DEFINITION (command/url) and its
/// DISABLED state when the project declares the server or a `{ "disabled": true | false }`
/// override marker; otherwise the global state stands ([`crate::control`]).
pub fn load_mcp_config(project_dir: &Path) -> Result<Vec<McpServerConfig>> {
    Ok(load_all_mcp_configs(project_dir)?
        .into_iter()
        .filter(|c| !c.disabled)
        .collect())
}

/// 仅从 `$JEIKCODE_HOME/mcp.json` 加载启用的全局配置，不与任何工作区配置合并，
/// 也不受工作区 `.mcp.json` / `.jeikcode/mcp.json` 中 `disabled` 标记或同名覆盖影响。
pub fn load_global_mcp_config() -> Result<Vec<McpServerConfig>> {
    Ok(load_config_file(&global_mcp_path(), McpConfigSource::User)?
        .into_iter()
        .filter(|c| !c.disabled)
        .collect())
}

/// Load enabled `scope = "global"` server configs declared in `$JEIKCODE_HOME/mcp.json`.
pub fn load_enabled_global_scope_configs() -> Vec<McpServerConfig> {
    load_global_mcp_config()
        .unwrap_or_default()
        .into_iter()
        .filter(|c| c.scope == McpScope::Global)
        .collect()
}

/// Blank out `//` and `/* … */` comments so a JSONC-flavoured config parses.
///
/// Editors (VS Code, Cursor) and our own `.mcp.json.example` all treat this file as
/// JSONC, so people paste commented configs. Comment bytes are replaced with spaces
/// rather than removed, and newlines inside block comments are kept, so every surviving
/// byte stays at its original offset — a `serde_json` parse error still reports the
/// line/column the user sees in their editor.
///
/// String literals are never touched: `"https://mcp.example.com/mcp"` must survive the
/// `//` in its scheme, and `"a\"//b"` must not end the string at the escaped quote.
///
/// Trailing commas remain invalid — this is comment tolerance, not full JSON5.
pub use crate::control::strip_json_comments;

/// True when `text` carries JSONC comments, i.e. rewriting it as plain JSON would
/// silently discard something the user wrote.
fn has_json_comments(text: &str) -> bool {
    strip_json_comments(text) != text
}

fn strip_utf8_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// Read a config file that is about to be REWRITTEN by a machine edit.
///
/// A rewrite serialises the parsed `Value` back out, which would silently delete every
/// comment in the file. Refuse instead: the read path tolerates comments, so the config
/// still works — it just cannot be edited for you. Losing someone's annotations without
/// telling them is worse than making them edit by hand.
fn read_json_for_rewrite(path: &Path) -> Result<Value> {
    let raw_text = std::fs::read_to_string(path)
        .with_context(|| format!("Failed to read MCP config from {}", path.display()))?;
    let text = strip_utf8_bom(&raw_text);
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    if has_json_comments(text) {
        bail!(
            "{} contains comments, and rewriting it would delete them. \
             Edit the file by hand, or remove the comments and retry.",
            path.display()
        );
    }
    serde_json::from_str(text)
        .with_context(|| format!("Failed to parse MCP config JSON from {}", path.display()))
}

fn load_config_file(path: &Path, source: McpConfigSource) -> Result<Vec<McpServerConfig>> {
    if !path.exists() {
        return Ok(Vec::new());
    }

    let raw_content = std::fs::read_to_string(path)
        .with_context(|| format!("Failed to read MCP config from {}", path.display()))?;
    let content = strip_utf8_bom(&raw_content);

    // Empty / whitespace-only project files are common (editor created a stub).
    // Treat them as "no config at this level" so user-level `~/.jeikcode/mcp.json`
    // still loads instead of failing the whole merge.
    if content.trim().is_empty() {
        return Ok(Vec::new());
    }

    let raw: McpConfigFile = serde_json::from_str(&strip_json_comments(content))
        .with_context(|| format!("Failed to parse MCP config from {}", path.display()))?;

    let mut configs = Vec::new();

    for (name, entry) in raw.mcp_servers {
        // A disabled-only or enable-override marker (`{ "disabled": true | false }`)
        // carries no transport: it exists solely to override a server defined at the
        // OTHER scope. Skip it here instead of failing parsing or shadowing the
        // other scope's transport definition.
        if entry.disabled.is_some() && entry.command.is_none() && entry.url.is_none() {
            continue;
        }
        let config = server_entry_to_config_for_source(&name, entry, source)?;
        configs.push(config);
    }

    Ok(configs)
}

/// Default process ownership scope when a config entry omits `scope`.
/// User-level (`~/.jeikcode/mcp.json`) servers default to `Global` so generic
/// tools share one process across projects; project-level configs default to
/// `Project` to keep repository boundaries isolated.
pub fn default_scope_for_source(source: McpConfigSource) -> McpScope {
    match source {
        McpConfigSource::User => McpScope::Global,
        McpConfigSource::Project => McpScope::Project,
    }
}

fn server_entry_to_config(name: &str, entry: McpServerEntry) -> Result<McpServerConfig> {
    server_entry_to_config_for_source(name, entry, McpConfigSource::Project)
}

fn server_entry_to_config_for_source(
    name: &str,
    entry: McpServerEntry,
    source: McpConfigSource,
) -> Result<McpServerConfig> {
    let trust = entry.trust;
    let disabled = entry.disabled.unwrap_or(false);
    let transport = if let Some(command) = entry.command {
        McpTransportConfig::Stdio {
            command: expand_tilde(&expand_env_vars(&command)),
            args: entry
                .args
                .unwrap_or_default()
                .into_iter()
                .map(|a| expand_tilde(&expand_env_vars(&a)))
                .collect(),
            env: entry
                .env
                .unwrap_or_default()
                .into_iter()
                .map(|(k, v)| (k, expand_env_vars(&v)))
                .collect(),
            timeout_ms: entry.timeout_ms,
        }
    } else if let Some(url) = entry.url {
        let parsed_auth = parse_http_auth(name, entry.auth)?;
        let mut headers: BTreeMap<String, String> = entry
            .headers
            .unwrap_or_default()
            .into_iter()
            .map(|(k, v)| (k, expand_env_vars(&v)))
            .collect();
        for (k, v) in parsed_auth.headers {
            headers.entry(k).or_insert(v);
        }
        McpTransportConfig::Http {
            url: expand_tilde(&expand_env_vars(&url)),
            headers,
            auth: parsed_auth.oauth,
            timeout_ms: entry.timeout_ms,
        }
    } else {
        bail!(
            "MCP server '{}' must have either 'command' (stdio) or 'url' (http)",
            name
        );
    };

    let max_concurrent_calls = entry
        .max_concurrent_calls
        .unwrap_or(DEFAULT_MAX_CONCURRENT_CALLS);
    if !(1..=MAX_MAX_CONCURRENT_CALLS).contains(&max_concurrent_calls) {
        bail!(
            "MCP server '{}' maxConcurrentCalls must be between 1 and {}",
            name,
            MAX_MAX_CONCURRENT_CALLS
        );
    }

    Ok(McpServerConfig {
        name: name.to_string(),
        disabled,
        description: entry.description.unwrap_or_default(),
        config: transport,
        source,
        trust,
        auto_approve: entry.auto_approve,
        max_concurrent_calls,
        scope: entry
            .scope
            .unwrap_or_else(|| default_scope_for_source(source)),
    })
}

fn parse_http_auth(name: &str, auth: Option<McpAuthEntry>) -> Result<ParsedHttpAuth> {
    let mut parsed = ParsedHttpAuth {
        oauth: None,
        headers: BTreeMap::new(),
    };
    let Some(auth) = auth else {
        return Ok(parsed);
    };

    if let (Some(header), Some(bearer)) = (auth.header, auth.bearer) {
        parsed.headers.insert(header, expand_env_vars(&bearer));
    }

    match auth.kind.as_deref() {
        Some("oauth") => {
            parsed.oauth = Some(McpHttpAuthConfig::OAuth(McpOAuthConfig {
                provider: Some(auth.provider.unwrap_or_else(|| name.to_string())),
                issuer: auth.issuer.map(|v| expand_env_vars(&v)),
                resource: auth.resource.map(|v| expand_env_vars(&v)),
                client_id: auth.client_id.map(|v| expand_env_vars(&v)),
                client_secret_env: auth.client_secret_env,
                scopes: auth
                    .scopes
                    .into_iter()
                    .map(|s| expand_env_vars(&s))
                    .collect(),
            }));
            Ok(parsed)
        }
        Some(other) => bail!(
            "MCP server '{}' has unsupported auth.type '{}'",
            name,
            other
        ),
        None => Ok(parsed),
    }
}

pub fn collect_merged_mcp_server_maps(root: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(Value::Object(m)) = root.get("servers") {
        for (k, v) in m {
            out.insert(k.clone(), v.clone());
        }
    }
    if let Some(Value::Object(m)) = root.get("mcpServers") {
        for (k, v) in m {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

fn mcp_config_file_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

fn now_unix_ms_u64() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Extract an MCP server entry's added/updated epoch-ms timestamp if present.
pub fn entry_timestamp_ms(entry: &Value) -> Option<u64> {
    for key in ["addedAt", "added_at", "updatedAt", "updated_at"] {
        if let Some(ts) = entry.get(key).and_then(Value::as_u64) {
            if ts > 0 {
                return Some(ts);
            }
        }
    }
    None
}

fn preserve_server_description(
    servers: &Map<String, Value>,
    server: &str,
    entry: &mut Map<String, Value>,
) {
    if let Some(description) = servers
        .get(server)
        .and_then(|existing| existing.get("description"))
        .filter(|value| !value.is_null())
    {
        entry.insert("description".to_string(), description.clone());
    }
}

fn preserve_or_stamp_added_at(
    servers: &Map<String, Value>,
    server: &str,
    entry: &mut Map<String, Value>,
) {
    if entry.get("addedAt").and_then(Value::as_u64).is_some() {
        return;
    }
    if let Some(existing_ts) = servers.get(server).and_then(entry_timestamp_ms) {
        entry.insert("addedAt".to_string(), Value::Number(existing_ts.into()));
    } else if !servers.contains_key(server) {
        entry.insert(
            "addedAt".to_string(),
            Value::Number(now_unix_ms_u64().into()),
        );
    }
}

/// Add or replace a **stdio** MCP server entry in a JSON config file (`.mcp.json` or `$JEIKCODE_HOME/mcp.json`).
///
/// Merges existing `servers` and `mcpServers` maps, then writes a single `mcpServers` object (drops the legacy
/// `servers` key). Other top-level JSON keys are preserved.
pub fn merge_stdio_mcp_server_into_json_file(
    path: &Path,
    server_key: &str,
    program: &str,
    args: &[String],
) -> Result<()> {
    merge_stdio_mcp_server_with_options_into_json_file(
        path, server_key, program, args, None, None, None,
    )
}

/// Add or replace a **stdio** MCP server entry with optional env, trust, and autoApprove settings.
pub fn merge_stdio_mcp_server_with_options_into_json_file(
    path: &Path,
    server_key: &str,
    program: &str,
    args: &[String],
    env: Option<&BTreeMap<String, String>>,
    trust: Option<bool>,
    auto_approve: Option<&[String]>,
) -> Result<()> {
    let server_key = server_key.trim();
    if server_key.is_empty() {
        bail!("MCP server name must not be empty");
    }
    let program = program.trim();
    if program.is_empty() {
        bail!("command must not be empty");
    }

    let _guard = mcp_config_file_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut root: Value = if path.exists() {
        read_json_for_rewrite(path)?
    } else {
        json!({})
    };

    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("MCP config root must be a JSON object"))?;

    let mut servers = collect_merged_mcp_server_maps(root_obj);
    let mut entry_map = Map::new();
    preserve_server_description(&servers, server_key, &mut entry_map);
    preserve_or_stamp_added_at(&servers, server_key, &mut entry_map);
    entry_map.insert("command".to_string(), Value::String(program.to_string()));
    entry_map.insert(
        "args".to_string(),
        Value::Array(args.iter().map(|s| Value::String(s.clone())).collect()),
    );
    if let Some(env_map) = env {
        if !env_map.is_empty() {
            let mut env_obj = Map::new();
            for (k, v) in env_map {
                env_obj.insert(k.clone(), Value::String(v.clone()));
            }
            entry_map.insert("env".to_string(), Value::Object(env_obj));
        }
    }
    if let Some(t) = trust {
        entry_map.insert("trust".to_string(), Value::Bool(t));
    }
    if let Some(aa) = auto_approve {
        if !aa.is_empty() {
            entry_map.insert(
                "autoApprove".to_string(),
                Value::Array(aa.iter().map(|s| Value::String(s.clone())).collect()),
            );
        }
    }
    servers.insert(server_key.to_string(), Value::Object(entry_map));
    root_obj.insert("mcpServers".to_string(), Value::Object(servers));
    root_obj.remove("servers");

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("Failed to create parent directory for {}", path.display())
            })?;
        }
    }

    let text = serde_json::to_string_pretty(&root).context("Failed to serialize MCP config")?;
    std::fs::write(path, format!("{text}\n"))
        .with_context(|| format!("Failed to write MCP config to {}", path.display()))?;

    Ok(())
}

/// Add or replace an **HTTP / SSE** MCP server entry in a JSON config file (`.mcp.json` or `$JEIKCODE_HOME/mcp.json`).
///
/// Merges existing `servers` and `mcpServers` maps, then writes a single `mcpServers` object (drops the legacy
/// `servers` key). Other top-level JSON keys are preserved.
pub fn merge_http_mcp_server_into_json_file(
    path: &Path,
    server_key: &str,
    url: &str,
    headers: Option<&BTreeMap<String, String>>,
) -> Result<()> {
    merge_http_mcp_server_with_options_into_json_file(path, server_key, url, headers, None, None)
}

/// Add or replace an **HTTP / SSE** MCP server entry with optional trust and autoApprove settings.
pub fn merge_http_mcp_server_with_options_into_json_file(
    path: &Path,
    server_key: &str,
    url: &str,
    headers: Option<&BTreeMap<String, String>>,
    trust: Option<bool>,
    auto_approve: Option<&[String]>,
) -> Result<()> {
    let server_key = server_key.trim();
    if server_key.is_empty() {
        bail!("MCP server name must not be empty");
    }
    let url = url.trim();
    if url.is_empty() {
        bail!("url must not be empty");
    }

    let _guard = mcp_config_file_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut root: Value = if path.exists() {
        read_json_for_rewrite(path)?
    } else {
        json!({})
    };

    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("MCP config root must be a JSON object"))?;

    let mut servers = collect_merged_mcp_server_maps(root_obj);
    let mut entry_map = Map::new();
    preserve_server_description(&servers, server_key, &mut entry_map);
    preserve_or_stamp_added_at(&servers, server_key, &mut entry_map);
    entry_map.insert("url".to_string(), Value::String(url.to_string()));
    if let Some(hdrs) = headers {
        if !hdrs.is_empty() {
            let mut hdr_obj = Map::new();
            for (k, v) in hdrs {
                hdr_obj.insert(k.clone(), Value::String(v.clone()));
            }
            entry_map.insert("headers".to_string(), Value::Object(hdr_obj));
        }
    }
    if let Some(t) = trust {
        entry_map.insert("trust".to_string(), Value::Bool(t));
    }
    if let Some(aa) = auto_approve {
        if !aa.is_empty() {
            entry_map.insert(
                "autoApprove".to_string(),
                Value::Array(aa.iter().map(|s| Value::String(s.clone())).collect()),
            );
        }
    }
    servers.insert(server_key.to_string(), Value::Object(entry_map));
    root_obj.insert("mcpServers".to_string(), Value::Object(servers));
    root_obj.remove("servers");

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("Failed to create parent directory for {}", path.display())
            })?;
        }
    }

    let pretty = serde_json::to_string_pretty(&root).context("Failed to serialize MCP config")?;
    std::fs::write(path, format!("{pretty}\n"))
        .with_context(|| format!("Failed to write MCP config to {}", path.display()))?;
    Ok(())
}

/// Remove an MCP server entry by name from a JSON config file (`.mcp.json` or `$JEIKCODE_HOME/mcp.json`).
///
/// Returns `Ok(true)` if the server was found and removed, or `Ok(false)` if the file does not exist
/// or the server was not present. Legacy `servers` keys are merged and rewritten to `mcpServers`.
pub fn remove_mcp_server_from_json_file(path: &Path, server_key: &str) -> Result<bool> {
    let server_key = server_key.trim();
    if server_key.is_empty() {
        bail!("MCP server name must not be empty");
    }
    let _guard = mcp_config_file_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !path.exists() {
        return Ok(false);
    }

    let mut root: Value = read_json_for_rewrite(path)?;
    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("MCP config root must be a JSON object"))?;

    let mut servers = collect_merged_mcp_server_maps(root_obj);
    let removed = servers.remove(server_key).is_some();
    if !removed {
        return Ok(false);
    }

    root_obj.insert("mcpServers".to_string(), Value::Object(servers));
    root_obj.remove("servers");

    let text = serde_json::to_string_pretty(&root).context("Failed to serialize MCP config")?;
    std::fs::write(path, format!("{text}\n"))
        .with_context(|| format!("Failed to write MCP config to {}", path.display()))?;

    Ok(true)
}

/// Remove a pure override marker (`{ "disabled": true/false }` without transport)
/// from `path` so deleting the real definition in the other scope does not leave an orphan entry.
pub fn remove_mcp_marker_if_orphan(path: &Path, server_key: &str) -> Result<bool> {
    let server_key = server_key.trim();
    if server_key.is_empty() {
        return Ok(false);
    }
    let _guard = mcp_config_file_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !path.exists() {
        return Ok(false);
    }
    let mut root: Value = read_json_for_rewrite(path)?;
    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("MCP config root must be a JSON object"))?;
    let mut servers = collect_merged_mcp_server_maps(root_obj);
    let is_marker = servers
        .get(server_key)
        .is_some_and(|entry| !entry_has_transport(entry));
    if !is_marker {
        return Ok(false);
    }
    servers.remove(server_key);
    root_obj.insert("mcpServers".to_string(), Value::Object(servers));
    root_obj.remove("servers");
    let text = serde_json::to_string_pretty(&root).context("Failed to serialize MCP config")?;
    std::fs::write(path, format!("{text}\n"))
        .with_context(|| format!("Failed to write MCP config to {}", path.display()))?;
    Ok(true)
}

/// Add or replace an **HTTP OAuth** MCP server entry in a JSON config file.
pub fn merge_http_oauth_mcp_server_into_json_file(
    path: &Path,
    server_key: &str,
    url: &str,
    provider: &str,
) -> Result<()> {
    let server_key = server_key.trim();
    if server_key.is_empty() {
        bail!("MCP server name must not be empty");
    }
    let url = url.trim();
    if url.is_empty() {
        bail!("url must not be empty");
    }
    let provider = provider.trim();
    if provider.is_empty() {
        bail!("provider must not be empty");
    }

    let _guard = mcp_config_file_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut root: Value = if path.exists() {
        read_json_for_rewrite(path)?
    } else {
        json!({})
    };

    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("MCP config root must be a JSON object"))?;

    let mut servers = collect_merged_mcp_server_maps(root_obj);
    let mut entry_map = Map::new();
    preserve_server_description(&servers, server_key, &mut entry_map);
    preserve_or_stamp_added_at(&servers, server_key, &mut entry_map);
    entry_map.insert("url".to_string(), Value::String(url.to_string()));
    entry_map.insert(
        "auth".to_string(),
        json!({
            "type": "oauth",
            "provider": provider,
        }),
    );
    servers.insert(server_key.to_string(), Value::Object(entry_map));
    root_obj.insert("mcpServers".to_string(), Value::Object(servers));
    root_obj.remove("servers");

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("Failed to create parent directory for {}", path.display())
            })?;
        }
    }

    let pretty = serde_json::to_string_pretty(&root).context("Failed to serialize MCP config")?;
    std::fs::write(path, format!("{}\n", pretty))
        .with_context(|| format!("Failed to write MCP config to {}", path.display()))?;
    Ok(())
}

/// Expand environment variables in a string.
///
/// Supports `${VAR}` and `${VAR:-default}` syntax while preserving UTF-8 characters.
fn expand_env_vars(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut rest = s;

    while let Some(pos) = rest.find("${") {
        result.push_str(&rest[..pos]);
        let after_open = &rest[pos + 2..];
        if let Some(close) = after_open.find('}') {
            let expr = &after_open[..close];
            let (var_name, default) = match expr.split_once(":-") {
                Some((name, def)) => (name, Some(def)),
                None => (expr, None),
            };
            let value =
                std::env::var(var_name).unwrap_or_else(|_| default.unwrap_or_default().to_string());
            result.push_str(&value);
            rest = &after_open[close + 1..];
        } else {
            let expr = after_open;
            let (var_name, default) = match expr.split_once(":-") {
                Some((name, def)) => (name, Some(def)),
                None => (expr, None),
            };
            let value =
                std::env::var(var_name).unwrap_or_else(|_| default.unwrap_or_default().to_string());
            result.push_str(&value);
            rest = "";
        }
    }
    result.push_str(rest);
    result
}

/// Expand a leading `~` (home) in a string.
///
/// - `~/path` or `~\path` → `$HOME/path`
/// - `~` → `$HOME`
/// - Other forms (e.g. `~user/...`) are left unchanged.
fn expand_tilde(s: &str) -> String {
    if s == "~" {
        return crate::mcp::util::home_dir()
            .map(|h| h.to_string_lossy().to_string())
            .unwrap_or_else(|| s.to_string());
    }
    let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) else {
        return s.to_string();
    };
    let Some(home) = crate::mcp::util::home_dir() else {
        return s.to_string();
    };
    home.join(rest).to_string_lossy().to_string()
}

/// Persist a per-tool auto-approve grant: append `tool` to the `autoApprove`
/// array of `server` in whichever config file defines it (project `.mcp.json`
/// first, else user `mcp.json`). Creates the user file if neither defines it.
/// Idempotent; preserves existing JSON content.
pub fn add_auto_approved_tool(project_dir: &Path, server: &str, tool: &str) -> Result<()> {
    let project_path = resolve_project_mcp_path(project_dir);
    let user_path = global_mcp_path();

    let defines = |p: &Path| -> bool {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|s| {
                serde_json::from_str::<Value>(&strip_json_comments(strip_utf8_bom(&s))).ok()
            })
            .and_then(|v| {
                v.as_object()
                    .map(|obj| collect_merged_mcp_server_maps(obj).contains_key(server))
            })
            .unwrap_or(false)
    };

    let target = if defines(&project_path) {
        project_path
    } else {
        user_path
    };

    let _guard = mcp_config_file_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut root: Value = if target.exists() {
        read_json_for_rewrite(&target)?
    } else {
        serde_json::json!({ "mcpServers": {} })
    };

    let key = if root.get("servers").is_some() && root.get("mcpServers").is_none() {
        "servers"
    } else {
        "mcpServers"
    };
    if !root.get(key).map(|v| v.is_object()).unwrap_or(false) {
        root[key] = serde_json::json!({});
    }
    let servers = root[key]
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("{key} is not an object"))?;

    let entry = servers
        .entry(server.to_string())
        .or_insert_with(|| serde_json::json!({}));
    let entry_obj = entry
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("server '{server}' entry is not an object"))?;
    let list = entry_obj
        .entry("autoApprove".to_string())
        .or_insert_with(|| serde_json::json!([]));
    let arr = list
        .as_array_mut()
        .ok_or_else(|| anyhow::anyhow!("autoApprove is not an array"))?;
    if !arr.iter().any(|v| v.as_str() == Some(tool)) {
        arr.push(Value::String(tool.to_string()));
    }

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let formatted = serde_json::to_string_pretty(&root)?;
    std::fs::write(&target, format!("{formatted}\n"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Unified capability surface (global/project disable state) — consumed by
// `crate::control` for the WebUI's MCP + skills toggles.
// ---------------------------------------------------------------------------

/// One configured MCP server with its per-scope disabled state, for the unified
/// capability surface ([`crate::control`]).
#[derive(Debug, Clone)]
pub struct McpServerState {
    pub name: String,
    /// `disabled: true` in the GLOBAL file (`$JEIKCODE_HOME/mcp.json`).
    pub global_disabled: bool,
    /// `disabled: true` in the PROJECT file (`<project>/.mcp.json`).
    pub project_disabled: bool,
    /// Explicit project-level override (`Some(true)` = disabled, `Some(false)` = enabled,
    /// `None` = inherit global).
    pub project_override: Option<bool>,
    /// The state the runtime applies: project override wins when declared; otherwise global.
    pub effective_disabled: bool,
    /// Short transport description (command line or URL) for the UI.
    pub description: String,
    /// True when the global config defines a concrete transport entry.
    pub defined_global: bool,
    /// True when the project config defines a concrete transport entry.
    pub defined_project: bool,
    /// Optional added/updated timestamp in epoch ms for newest-first sorting.
    pub updated_at: Option<u64>,
}

/// Read a config file's merged `mcpServers`/`servers` map (comments and UTF-8 BOM tolerated;
/// missing, empty, or malformed file reads as empty rather than erroring a UI listing).
pub fn read_raw_servers(path: &Path) -> Map<String, Value> {
    let Ok(raw_text) = std::fs::read_to_string(path) else {
        return Map::new();
    };
    let text = strip_utf8_bom(&raw_text);
    if text.trim().is_empty() {
        return Map::new();
    }
    let Ok(value) = serde_json::from_str::<Value>(&strip_json_comments(text)) else {
        return Map::new();
    };
    match value.as_object() {
        Some(root) => collect_merged_mcp_server_maps(root),
        None => Map::new(),
    }
}

fn entry_is_disabled(entry: &Value) -> bool {
    entry
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn entry_disabled_override(entry: &Value) -> Option<bool> {
    if let Some(disabled) = entry.get("disabled").and_then(Value::as_bool) {
        Some(disabled)
    } else if entry_has_transport(entry) {
        Some(false)
    } else {
        None
    }
}

pub fn entry_has_transport(entry: &Value) -> bool {
    entry.get("command").is_some_and(|v| !v.is_null())
        || entry.get("url").is_some_and(|v| !v.is_null())
}

fn describe_entry(entry: &Value) -> String {
    if let Some(command) = entry.get("command").and_then(Value::as_str) {
        let args = entry
            .get("args")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        return if args.is_empty() {
            command.to_string()
        } else {
            format!("{command} {args}")
        };
    }
    entry
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// Enumerate every configured MCP server (GLOBAL + PROJECT) with its per-scope
/// disabled state, sorted by name.
pub fn list_mcp_server_states(project_dir: &Path) -> Vec<McpServerState> {
    let global_path = global_mcp_path();
    let project_path = resolve_project_mcp_path(project_dir);
    let shared = mcp_paths_match(&project_path, &global_path);
    let global = read_raw_servers(&global_path);
    let project = if shared {
        Map::new()
    } else {
        read_raw_servers(&project_path)
    };
    let mut names: BTreeMap<String, ()> = BTreeMap::new();
    for name in global.keys().chain(project.keys()) {
        names.insert(name.clone(), ());
    }
    let mut out: Vec<McpServerState> = names
        .into_keys()
        .filter_map(|name| {
            let g = global.get(&name);
            let p = project.get(&name);
            let defined_global = g.is_some_and(entry_has_transport);
            let defined_project = p.is_some_and(entry_has_transport);
            // Ignore orphan `{ "disabled": true }` markers left behind when the
            // real definition in the other scope was removed.
            if !defined_global && !defined_project {
                return None;
            }
            let global_disabled = g.map(entry_is_disabled).unwrap_or(false);
            let project_override = p.and_then(entry_disabled_override);
            let project_disabled = project_override.unwrap_or(false);
            let effective_disabled = project_override.unwrap_or(global_disabled);
            let description = p
                .filter(|v| entry_has_transport(v))
                .or_else(|| g.filter(|v| entry_has_transport(v)))
                .map(describe_entry)
                .unwrap_or_default();
            let updated_at = match (
                p.and_then(entry_timestamp_ms),
                g.and_then(entry_timestamp_ms),
            ) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            Some(McpServerState {
                name,
                global_disabled,
                project_disabled,
                project_override,
                effective_disabled,
                description,
                defined_global,
                defined_project,
                updated_at,
            })
        })
        .collect();
    out.sort_by(|a, b| match (b.updated_at, a.updated_at) {
        (Some(bt), Some(at)) if bt != at => bt.cmp(&at),
        (Some(_), None) => std::cmp::Ordering::Greater,
        (None, Some(_)) => std::cmp::Ordering::Less,
        _ => a
            .name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name)),
    });
    out
}

/// Read one server's raw JSON entry from a config file (comments, empty files, and BOM tolerated).
fn read_raw_server_entry(path: &Path, server: &str) -> Result<Option<Value>> {
    if !path.exists() {
        return Ok(None);
    }
    let raw_text = std::fs::read_to_string(path)
        .with_context(|| format!("Failed to read MCP config from {}", path.display()))?;
    let text = strip_utf8_bom(&raw_text);
    if text.trim().is_empty() {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(&strip_json_comments(text))
        .with_context(|| format!("Failed to parse MCP config from {}", path.display()))?;
    Ok(value
        .as_object()
        .and_then(|root| collect_merged_mcp_server_maps(root).remove(server)))
}

/// Persist a server's `disabled` flag at the GLOBAL (`$JEIKCODE_HOME/mcp.json`) or
/// PROJECT (`<project>/.mcp.json` / `.jeikcode/mcp.json`) scope using marker-only
/// overrides when the server is defined at the other scope so deleted definitions are
/// never resurrected. Under local-over-global precedence, enabling a globally-disabled
/// server at project scope persists `{ "disabled": false }`.
pub fn set_mcp_server_disabled(
    project_dir: &Path,
    server: &str,
    global: bool,
    disabled: bool,
) -> Result<()> {
    if server.trim().is_empty() {
        bail!("MCP server name must not be empty");
    }
    let user_path = global_mcp_path();
    let project_path = resolve_project_mcp_path(project_dir);
    let shared = mcp_paths_match(&project_path, &user_path);
    let effective_global = global || shared;
    let (target, other) = if effective_global {
        (user_path, project_path)
    } else {
        (project_path, user_path)
    };

    let _guard = mcp_config_file_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut root: Value = if target.exists() {
        read_json_for_rewrite(&target)?
    } else {
        json!({ "mcpServers": {} })
    };
    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("MCP config root must be a JSON object"))?;

    let other_entry = if shared {
        None
    } else {
        read_raw_server_entry(&other, server)?
    };
    let global_is_disabled =
        !effective_global && other_entry.as_ref().is_some_and(entry_is_disabled);

    let mut servers = collect_merged_mcp_server_maps(root_obj);
    if !servers.contains_key(server) {
        if other_entry.is_none() {
            return Err(anyhow::anyhow!("MCP server '{server}' is not configured"));
        }
        if disabled {
            servers.insert(server.to_string(), json!({ "disabled": true }));
        } else if global_is_disabled {
            // Project explicitly re-enables a globally-disabled server.
            servers.insert(server.to_string(), json!({ "disabled": false }));
        } else {
            return Ok(());
        }
    } else {
        let mut drop_entry = false;
        {
            let entry = servers
                .get_mut(server)
                .and_then(Value::as_object_mut)
                .ok_or_else(|| anyhow::anyhow!("server '{server}' entry is not an object"))?;
            if disabled {
                entry.insert("disabled".to_string(), Value::Bool(true));
            } else if entry.get("command").is_some() || entry.get("url").is_some() {
                entry.remove("disabled");
            } else if global_is_disabled {
                // Keep a pure marker with `disabled: false` so local enable overrides global disable.
                entry.insert("disabled".to_string(), Value::Bool(false));
            } else {
                drop_entry = true;
            }
        }
        if drop_entry {
            servers.remove(server);
        }
    }

    root_obj.insert("mcpServers".to_string(), Value::Object(servers));
    root_obj.remove("servers");

    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("Failed to create parent directory for {}", target.display())
            })?;
        }
    }
    let text = serde_json::to_string_pretty(&root).context("Failed to serialize MCP config")?;
    std::fs::write(&target, format!("{text}\n"))
        .with_context(|| format!("Failed to write MCP config to {}", target.display()))?;
    Ok(())
}

#[cfg(test)]
mod jsonc_tests {
    use super::*;

    /// The trap: a URL's `//` sits inside a string and must survive untouched.
    #[test]
    fn double_slash_inside_a_string_is_not_a_comment() {
        let src = r#"{"url": "https://mcp.example.com/mcp"}"#;
        assert_eq!(
            strip_json_comments(src),
            src,
            "stripping must not touch string contents"
        );
        let parsed: Value = serde_json::from_str(&strip_json_comments(src)).unwrap();
        assert_eq!(parsed["url"], "https://mcp.example.com/mcp");
    }

    #[test]
    fn escaped_quote_does_not_end_the_string_early() {
        // The `//` here is still inside the string: the `\"` must not close it.
        let src = r#"{"a": "x\"//y", "b": 1}"#;
        assert_eq!(strip_json_comments(src), src);
        let parsed: Value = serde_json::from_str(&strip_json_comments(src)).unwrap();
        assert_eq!(parsed["a"], "x\"//y");
        assert_eq!(parsed["b"], 1);
    }

    #[test]
    fn line_and_block_comments_are_blanked_not_removed() {
        let src = "{\n  // 说明\n  \"a\": 1, /* 尾注 */\n  \"b\": 2\n}";
        let out = strip_json_comments(src);
        assert_eq!(
            out.len(),
            src.len(),
            "byte offsets must be preserved so parse errors keep pointing at the right column"
        );
        assert_eq!(
            out.lines().count(),
            src.lines().count(),
            "line count must be preserved"
        );
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["a"], 1);
        assert_eq!(parsed["b"], 2);
    }

    #[test]
    fn multi_line_block_comment_keeps_line_numbers() {
        let src = "{\n/*\n\n*/\n  \"a\": 1\n}";
        let out = strip_json_comments(src);
        assert_eq!(out.matches('\n').count(), src.matches('\n').count());
        assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["a"], 1);
    }

    #[test]
    fn commented_config_file_loads() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{
  // stdio 示例
  "mcpServers": {
    "srv": {
      "command": "x" /* 行内说明 */
    }
  }
}"#,
        )
        .unwrap();
        let configs = load_config_file(&dir.path().join(".mcp.json"), McpConfigSource::Project)
            .expect("a commented .mcp.json must load");
        assert_eq!(configs.len(), 1);
        assert_eq!(configs[0].name, "srv");
    }

    #[test]
    fn trailing_commas_are_still_rejected() {
        // Comment tolerance is not JSON5; keep the failure mode honest.
        assert!(serde_json::from_str::<Value>(&strip_json_comments("{\"a\":1,}")).is_err());
    }

    #[test]
    fn rewriting_a_commented_file_is_refused_instead_of_dropping_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".mcp.json");
        let original = "{\n  // 别删我\n  \"mcpServers\": {}\n}";
        std::fs::write(&path, original).unwrap();

        let error = merge_stdio_mcp_server_into_json_file(&path, "srv", "npx", &[]).unwrap_err();
        assert!(
            error.to_string().contains("contains comments"),
            "unexpected error: {error}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            original,
            "a refused rewrite must leave the file byte-identical"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn add_auto_approved_tool_writes_into_project_mcp_json() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{"mcpServers":{"srv":{"command":"x"}}}"#,
        )
        .unwrap();

        add_auto_approved_tool(dir.path(), "srv", "query").expect("write ok");

        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(".mcp.json")).unwrap())
                .unwrap();
        let arr = written["mcpServers"]["srv"]["autoApprove"]
            .as_array()
            .expect("autoApprove array");
        assert!(arr.iter().any(|v| v == "query"));

        // Idempotent: second call must not duplicate.
        add_auto_approved_tool(dir.path(), "srv", "query").unwrap();
        let again: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(".mcp.json")).unwrap())
                .unwrap();
        assert_eq!(
            again["mcpServers"]["srv"]["autoApprove"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn test_expand_env_vars_simple() {
        std::env::set_var("TEST_VAR", "test_value");
        let result = expand_env_vars("${TEST_VAR}");
        assert_eq!(result, "test_value");
    }

    #[test]
    fn test_expand_env_vars_with_default() {
        std::env::remove_var("NONEXISTENT_VAR");
        let result = expand_env_vars("${NONEXISTENT_VAR:-default_value}");
        assert_eq!(result, "default_value");
    }

    #[test]
    fn test_expand_env_vars_existing_with_default() {
        std::env::set_var("EXISTING_VAR", "actual");
        let result = expand_env_vars("${EXISTING_VAR:-unused}");
        assert_eq!(result, "actual");
    }

    #[test]
    fn test_expand_env_vars_no_var() {
        std::env::remove_var("MISSING_VAR");
        let result = expand_env_vars("${MISSING_VAR}");
        assert_eq!(result, "");
    }

    #[test]
    fn test_expand_env_vars_mixed() {
        std::env::set_var("VAR1", "a");
        std::env::set_var("VAR2", "b");
        let result = expand_env_vars("prefix_${VAR1}_middle_${VAR2}_suffix");
        assert_eq!(result, "prefix_a_middle_b_suffix");
    }

    #[test]
    fn test_expand_tilde_home_only() {
        let Some(home) = crate::mcp::util::home_dir() else {
            return;
        };
        assert_eq!(expand_tilde("~"), home.to_string_lossy());
    }

    #[test]
    fn test_expand_tilde_home_prefix() {
        let Some(home) = crate::mcp::util::home_dir() else {
            return;
        };
        assert_eq!(
            expand_tilde("~/x/y"),
            home.join("x/y").to_string_lossy().to_string()
        );
    }

    #[test]
    fn test_expand_tilde_does_not_expand_other_forms() {
        assert_eq!(expand_tilde("~someone/x"), "~someone/x");
        assert_eq!(expand_tilde("/abs/path"), "/abs/path");
    }

    #[test]
    fn server_description_is_optional_and_loaded_from_config() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("mcp.json"),
            serde_json::to_vec(&serde_json::json!({
                "mcpServers": {
                    "described": {
                        "command": "example",
                        "description": "Reverse engineering"
                    },
                    "plain": { "command": "example" }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(dir.path());
        let configs = load_global_mcp_config().unwrap();
        assert_eq!(configs[0].description, "Reverse engineering");
        assert_eq!(configs[1].description, "");
    }

    #[test]
    fn cli_updates_preserve_server_description() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        std::fs::write(
            &path,
            serde_json::json!({
                "mcpServers": {
                    "docs": { "command": "old", "description": "Documentation" }
                }
            })
            .to_string(),
        )
        .unwrap();

        merge_stdio_mcp_server_into_json_file(&path, "docs", "new", &[]).unwrap();
        let raw = read_raw_servers(&path);
        assert_eq!(raw["docs"]["command"], "new");
        assert_eq!(raw["docs"]["description"], "Documentation");

        merge_http_mcp_server_into_json_file(&path, "docs", "https://example.test/mcp", None)
            .unwrap();
        let raw = read_raw_servers(&path);
        assert_eq!(raw["docs"]["url"], "https://example.test/mcp");
        assert_eq!(raw["docs"]["description"], "Documentation");
    }

    #[test]
    fn mcp_config_file_accepts_mcp_servers_key() {
        let raw: McpConfigFile =
            serde_json::from_str(r#"{"mcpServers":{"a":{"command":"echo","args":[]}}}"#).unwrap();
        assert!(raw.mcp_servers.contains_key("a"));
    }

    #[test]
    fn parses_trust_and_auto_approve_from_mcp_json() {
        // The exact shapes from the bug report — both must be honored, not dropped.
        let raw: McpConfigFile = serde_json::from_str(
            r#"{"mcpServers":{"my-docs":{"command":"my-docs-server","trust":true,"autoApprove":["query","search"]}}}"#,
        )
        .unwrap();
        let (name, entry) = raw.mcp_servers.into_iter().next().unwrap();
        let cfg = server_entry_to_config(&name, entry).unwrap();
        assert!(cfg.trust, "trust:true must be parsed");
        assert_eq!(
            cfg.auto_approve,
            vec!["query".to_string(), "search".to_string()]
        );
    }

    #[test]
    fn trust_and_auto_approve_default_off_when_absent() {
        let raw: McpConfigFile =
            serde_json::from_str(r#"{"mcpServers":{"s":{"url":"http://127.0.0.1:8080/mcp"}}}"#)
                .unwrap();
        let (name, entry) = raw.mcp_servers.into_iter().next().unwrap();
        let cfg = server_entry_to_config(&name, entry).unwrap();
        assert!(!cfg.trust);
        assert!(cfg.auto_approve.is_empty());
        assert_eq!(cfg.max_concurrent_calls, DEFAULT_MAX_CONCURRENT_CALLS);
    }

    #[test]
    fn parses_and_validates_per_server_concurrency() {
        let raw: McpConfigFile = serde_json::from_str(
            r#"{"mcpServers":{"browser":{"command":"browser-mcp","maxConcurrentCalls":1}}}"#,
        )
        .unwrap();
        let (name, entry) = raw.mcp_servers.into_iter().next().unwrap();
        assert_eq!(
            server_entry_to_config(&name, entry)
                .unwrap()
                .max_concurrent_calls,
            1
        );

        let invalid: McpConfigFile = serde_json::from_str(
            r#"{"mcpServers":{"bad":{"command":"bad-mcp","maxConcurrentCalls":0}}}"#,
        )
        .unwrap();
        let (name, entry) = invalid.mcp_servers.into_iter().next().unwrap();
        assert!(server_entry_to_config(&name, entry)
            .unwrap_err()
            .to_string()
            .contains("between 1 and"));
    }

    #[test]
    fn scope_defaults_to_project_and_accepts_session() {
        let defaults: McpConfigFile =
            serde_json::from_str(r#"{"mcpServers":{"search":{"command":"search-mcp"}}}"#).unwrap();
        let (name, entry) = defaults.mcp_servers.into_iter().next().unwrap();
        assert_eq!(
            server_entry_to_config(&name, entry).unwrap().scope,
            McpScope::Project
        );

        let isolated: McpConfigFile = serde_json::from_str(
            r#"{"mcpServers":{"browser":{"command":"browser-mcp","scope":"session"}}}"#,
        )
        .unwrap();
        let (name, entry) = isolated.mcp_servers.into_iter().next().unwrap();
        assert_eq!(
            server_entry_to_config(&name, entry).unwrap().scope,
            McpScope::Session
        );
        let global_entry: McpConfigFile = serde_json::from_str(
            r#"{"mcpServers":{"search":{"command":"search-mcp","scope":"global"}}}"#,
        )
        .unwrap();
        let (name, entry) = global_entry.mcp_servers.into_iter().next().unwrap();
        assert_eq!(
            server_entry_to_config(&name, entry).unwrap().scope,
            McpScope::Global
        );
        assert!(serde_json::from_str::<McpConfigFile>(
            r#"{"mcpServers":{"bad":{"command":"bad","scope":"invalid_scope"}}}"#
        )
        .is_err());
    }

    #[test]
    fn user_config_defaults_to_global_and_preserves_explicit_project_scope() {
        let dir = tempfile::tempdir().unwrap();
        let user_path = dir.path().join("user-mcp.json");
        std::fs::write(
            &user_path,
            r#"{
              "mcpServers": {
                "shared-default": { "command": "echo" },
                "explicit-project": { "command": "echo", "scope": "project" },
                "explicit-session": { "command": "echo", "scope": "session" }
              }
            }"#,
        )
        .unwrap();
        let user_cfgs = load_config_file(&user_path, McpConfigSource::User).unwrap();
        let by_name: BTreeMap<_, _> = user_cfgs.into_iter().map(|c| (c.name, c.scope)).collect();
        assert_eq!(by_name["shared-default"], McpScope::Global);
        assert_eq!(by_name["explicit-project"], McpScope::Project);
        assert_eq!(by_name["explicit-session"], McpScope::Session);

        let proj_path = dir.path().join("project-mcp.json");
        std::fs::write(
            &proj_path,
            r#"{ "mcpServers": { "repo-local": { "command": "echo" } } }"#,
        )
        .unwrap();
        let proj_cfgs = load_config_file(&proj_path, McpConfigSource::Project).unwrap();
        assert_eq!(proj_cfgs[0].scope, McpScope::Project);
    }

    #[test]
    fn mcp_config_file_accepts_servers_alias() {
        let raw: McpConfigFile =
            serde_json::from_str(r#"{"servers":{"b":{"command":"echo","args":[]}}}"#).unwrap();
        assert!(raw.mcp_servers.contains_key("b"));
    }

    #[test]
    fn load_mcp_config_reports_malformed_project_file() {
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join(".mcp.json"), "{not-json").unwrap();

        let error = load_mcp_config(project.path()).unwrap_err();

        assert!(error.to_string().contains("Failed to parse MCP config"));
    }

    #[test]
    fn empty_project_mcp_json_is_ignored_not_error() {
        // An empty project stub must not block user-level servers from loading.
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join(".mcp.json"), "").unwrap();
        let configs = load_mcp_config(project.path()).expect("empty project file is ok");
        // No project servers; user servers may or may not exist depending on host.
        // The important part: load succeeds (does not Err).
        let _ = configs;
    }

    #[test]
    fn merge_stdio_creates_mcp_servers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        merge_stdio_mcp_server_into_json_file(&path, "p", "npx", &["@x/y".to_string()]).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let p = v["mcpServers"]["p"].as_object().unwrap();
        assert_eq!(p["command"].as_str(), Some("npx"));
        assert_eq!(p["args"].as_array().unwrap()[0].as_str(), Some("@x/y"));
    }

    #[test]
    fn merge_stdio_preserves_other_top_level_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        std::fs::write(
            &path,
            r#"{"note":"keep","mcpServers":{"old":{"command":"true","args":[]}}}"#,
        )
        .unwrap();
        merge_stdio_mcp_server_into_json_file(&path, "new", "uv", &[]).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v.get("note").and_then(|x| x.as_str()), Some("keep"));
        let m = v.get("mcpServers").unwrap().as_object().unwrap();
        assert!(m.contains_key("old"));
        assert!(m.contains_key("new"));
    }

    #[test]
    fn http_config_accepts_oauth_auth() {
        let cfg = server_entry_to_config(
            "github",
            serde_json::from_str(
                r#"{
                    "url":"https://api.githubcopilot.com/mcp/",
                    "auth":{"type":"oauth","provider":"github"}
                }"#,
            )
            .unwrap(),
        )
        .unwrap();
        match cfg.config {
            McpTransportConfig::Http { auth, .. } => {
                assert_eq!(
                    auth,
                    Some(McpHttpAuthConfig::OAuth(McpOAuthConfig {
                        provider: Some("github".to_string()),
                        ..McpOAuthConfig::default()
                    }))
                );
            }
            _ => panic!("expected http config"),
        }
    }

    #[test]
    fn http_config_accepts_generic_oauth_auth() {
        let cfg = server_entry_to_config(
            "notion",
            serde_json::from_str(
                r#"{
                    "url":"https://mcp.notion.com/mcp",
                    "auth":{
                        "type":"oauth",
                        "issuer":"https://mcp.notion.com",
                        "resource":"https://mcp.notion.com/mcp",
                        "client_id":"client",
                        "client_secret_env":"NOTION_SECRET",
                        "scopes":["read","write"]
                    }
                }"#,
            )
            .unwrap(),
        )
        .unwrap();
        match cfg.config {
            McpTransportConfig::Http { auth, .. } => {
                assert_eq!(
                    auth,
                    Some(McpHttpAuthConfig::OAuth(McpOAuthConfig {
                        provider: Some("notion".to_string()),
                        issuer: Some("https://mcp.notion.com".to_string()),
                        resource: Some("https://mcp.notion.com/mcp".to_string()),
                        client_id: Some("client".to_string()),
                        client_secret_env: Some("NOTION_SECRET".to_string()),
                        scopes: vec!["read".to_string(), "write".to_string()],
                    }))
                );
            }
            _ => panic!("expected http config"),
        }
    }

    #[test]
    fn http_config_accepts_bearer_header_auth_without_type() {
        let cfg = server_entry_to_config(
            "figma",
            serde_json::from_str(
                r#"{
                    "url":"https://mcp.figma.com/mcp",
                    "auth":{"bearer":"figd_token","header":"X-Figma-Token"}
                }"#,
            )
            .unwrap(),
        )
        .unwrap();
        match cfg.config {
            McpTransportConfig::Http { headers, auth, .. } => {
                assert_eq!(
                    headers.get("X-Figma-Token").map(String::as_str),
                    Some("figd_token")
                );
                assert_eq!(auth, None);
            }
            _ => panic!("expected http config"),
        }
    }

    #[test]
    fn merge_http_oauth_creates_mcp_servers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        merge_http_oauth_mcp_server_into_json_file(
            &path,
            "github",
            "https://api.githubcopilot.com/mcp/",
            "github",
        )
        .unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let p = v["mcpServers"]["github"].as_object().unwrap();
        assert_eq!(
            p["url"].as_str(),
            Some("https://api.githubcopilot.com/mcp/")
        );
        assert_eq!(p["auth"]["type"].as_str(), Some("oauth"));
        assert_eq!(p["auth"]["provider"].as_str(), Some("github"));
    }
}

#[cfg(test)]
mod example_template_tests {
    use super::*;

    /// The shipped template is JSONC and tells users to copy it verbatim. If this
    /// breaks, that instruction is a lie again — which is exactly the bug this
    /// comment support was added to fix.
    #[test]
    fn shipped_mcp_json_example_parses_as_is() {
        let example = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.mcp.json.example");
        let path = std::path::Path::new(example);
        if !path.exists() {
            return; // not a repo checkout (packaged crate) — nothing to assert
        }
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(".mcp.json");
        std::fs::copy(path, &target).unwrap();

        let configs = load_config_file(&target, McpConfigSource::Project)
            .expect(".mcp.json.example must parse verbatim — it tells users to copy it as-is");
        // Every template entry ships disabled:true, so nothing is enabled by accident.
        assert!(!configs.is_empty(), "template defines servers");
        assert!(
            configs.iter().all(|c| c.disabled),
            "every template server must ship disabled"
        );
    }
}

#[cfg(test)]
mod capability_tests {
    use super::*;

    /// A server defined globally can be disabled at EITHER scope, and every scope's
    /// state (plus the effective merge) is reported for the unified capability list.
    #[test]
    #[serial_test::serial]
    fn scope_toggles_write_and_list_per_scope() {
        let config = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home（不再全局写 env）。
        let _home = jeikcode_config::test_util::IsolatedHome::at(config.path());
        // The GLOBAL file defines the server (enabled).
        merge_stdio_mcp_server_into_json_file(
            &config.path().join("mcp.json"),
            "alpha",
            "node",
            &["server.js".to_string()],
        )
        .unwrap();

        let states = list_mcp_server_states(project.path());
        assert_eq!(states.len(), 1);
        assert!(!states[0].global_disabled && !states[0].project_disabled);
        assert!(!states[0].effective_disabled);
        assert!(states[0].description.contains("server.js"));

        // Disable at GLOBAL scope.
        set_mcp_server_disabled(project.path(), "alpha", true, true).unwrap();
        let states = list_mcp_server_states(project.path());
        assert!(states[0].global_disabled && states[0].effective_disabled);
        assert!(!states[0].project_disabled);
        let user_text = std::fs::read_to_string(config.path().join("mcp.json")).unwrap();
        assert!(user_text.contains("\"disabled\": true"));

        // Disable at PROJECT scope: only a MARKER is written. The definition must
        // NOT be copied across scopes — copying made a server deleted from this
        // file reappear on the next toggle.
        set_mcp_server_disabled(project.path(), "alpha", false, true).unwrap();
        let states = list_mcp_server_states(project.path());
        assert!(states[0].project_disabled && states[0].effective_disabled);
        let proj_text = std::fs::read_to_string(project.path().join(".mcp.json")).unwrap();
        assert!(proj_text.contains("\"disabled\": true"));
        assert!(
            !proj_text.contains("server.js"),
            "definition must not be copied into the other scope; got {proj_text}"
        );

        // The runtime list drops every disabled server (both scopes are disabled here).
        assert!(load_mcp_config(project.path()).unwrap().is_empty());

        // Enabling at PROJECT scope while GLOBAL is still disabled writes an explicit
        // `{ "disabled": false }` marker so project overrides global.
        set_mcp_server_disabled(project.path(), "alpha", false, false).unwrap();
        let states = list_mcp_server_states(project.path());
        assert!(!states[0].project_disabled);
        assert_eq!(states[0].project_override, Some(false));
        assert!(states[0].global_disabled);
        assert!(!states[0].effective_disabled);
        assert_eq!(load_mcp_config(project.path()).unwrap().len(), 1);
        let proj_text = std::fs::read_to_string(project.path().join(".mcp.json")).unwrap();
        assert!(proj_text.contains("\"disabled\": false"), "{proj_text}");

        // Re-enabling globally keeps the server enabled cleanly.
        set_mcp_server_disabled(project.path(), "alpha", true, false).unwrap();
        let states = list_mcp_server_states(project.path());
        assert!(!states[0].effective_disabled);
        assert_eq!(load_mcp_config(project.path()).unwrap().len(), 1);
    }

    /// Enabling at a scope that matches global (both enabled) must be a NO-OP.
    /// Enabling at project scope when global disables the server MUST write an
    /// explicit `{ "disabled": false }` override marker.
    #[test]
    #[serial_test::serial]
    fn enabling_at_an_undeclared_scope_writes_only_when_overriding() {
        let config = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(config.path());
        merge_stdio_mcp_server_into_json_file(
            &config.path().join("mcp.json"),
            "alpha",
            "node",
            &["server.js".to_string()],
        )
        .unwrap();

        set_mcp_server_disabled(project.path(), "alpha", false, false)
            .expect("enabling an already-enabled scope must succeed");

        assert!(
            !project.path().join(".mcp.json").exists(),
            "no project file may be created when global is already enabled"
        );
        let states = list_mcp_server_states(project.path());
        assert_eq!(states.len(), 1);
        assert_eq!(states[0].project_override, None);
        assert!(!states[0].effective_disabled);

        // Disable globally, then enable at project scope directly (no prior marker).
        set_mcp_server_disabled(project.path(), "alpha", true, true).unwrap();
        assert!(load_mcp_config(project.path()).unwrap().is_empty());
        set_mcp_server_disabled(project.path(), "alpha", false, false).unwrap();
        let states = list_mcp_server_states(project.path());
        assert!(states[0].global_disabled);
        assert_eq!(states[0].project_override, Some(false));
        assert!(!states[0].effective_disabled);
        assert_eq!(load_mcp_config(project.path()).unwrap().len(), 1);
    }

    /// Toggling a server that exists in NEITHER scope stays an error.
    #[test]
    #[serial_test::serial]
    fn toggling_an_unknown_server_errors() {
        let config = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(config.path());

        let error = set_mcp_server_disabled(project.path(), "ghost", false, true)
            .expect_err("an unknown server must not be toggled");
        assert!(error.to_string().contains("not configured"), "{error}");
    }

    /// A pure marker entry (`{ "disabled": true }` or `{ "disabled": false }`)
    /// written into a scope must not fail parsing; it is skipped instead of aborting
    /// the whole config load.
    #[test]
    fn disabled_only_marker_entry_does_not_break_loading() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{ "mcpServers": { "beta": { "disabled": true }, "gamma": { "disabled": false } } }"#,
        )
        .unwrap();
        let configs = load_config_file(&dir.path().join(".mcp.json"), McpConfigSource::Project)
            .expect("a disabled-only or enable-override marker must not fail the file");
        assert!(configs.is_empty(), "markers contribute no transport server");
    }

    #[test]
    fn merge_http_creates_and_updates_mcp_servers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");

        // 1. Initial creation
        let mut headers = BTreeMap::new();
        headers.insert("Authorization".to_string(), "Bearer test-key".to_string());
        merge_http_mcp_server_into_json_file(
            &path,
            "remote-fetch",
            "https://mcp.example.com/sse",
            Some(&headers),
        )
        .unwrap();

        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let srv = &raw["mcpServers"]["remote-fetch"];
        assert_eq!(srv["url"], "https://mcp.example.com/sse");
        assert_eq!(srv["headers"]["Authorization"], "Bearer test-key");

        // 2. Options variant with trust and autoApprove
        merge_http_mcp_server_with_options_into_json_file(
            &path,
            "trusted-api",
            "https://api.example.com",
            None,
            Some(true),
            Some(&["query".to_string()]),
        )
        .unwrap();

        let raw2: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            raw2["mcpServers"]["remote-fetch"]["url"],
            "https://mcp.example.com/sse"
        );
        assert_eq!(
            raw2["mcpServers"]["trusted-api"]["url"],
            "https://api.example.com"
        );
        assert_eq!(raw2["mcpServers"]["trusted-api"]["trust"], true);
        assert_eq!(raw2["mcpServers"]["trusted-api"]["autoApprove"][0], "query");

        // 3. Validation
        assert!(merge_http_mcp_server_into_json_file(&path, "", "https://a.com", None).is_err());
        assert!(merge_http_mcp_server_into_json_file(&path, "a", "", None).is_err());
    }

    #[test]
    fn remove_mcp_server_removes_from_mcp_servers_and_legacy_servers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");

        // File does not exist yet -> returns Ok(false)
        assert!(!remove_mcp_server_from_json_file(&path, "srv1").unwrap());

        // Create file with both legacy `servers` and modern `mcpServers`
        std::fs::write(
            &path,
            r#"{
                "servers": {
                    "legacy_srv": { "command": "python", "args": [] }
                },
                "mcpServers": {
                    "modern_srv": { "command": "node", "args": [] },
                    "keep_me": { "url": "https://example.com" }
                },
                "other_field": 123
            }"#,
        )
        .unwrap();

        // 1. Remove modern server
        assert!(remove_mcp_server_from_json_file(&path, "modern_srv").unwrap());

        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(
            raw.get("servers").is_none(),
            "legacy servers key should be collapsed"
        );
        assert!(raw["mcpServers"].get("modern_srv").is_none());
        assert!(
            raw["mcpServers"].get("legacy_srv").is_some(),
            "legacy server preserved in mcpServers"
        );
        assert!(raw["mcpServers"].get("keep_me").is_some());
        assert_eq!(raw["other_field"], 123, "top level fields preserved");

        // 2. Remove legacy server
        assert!(remove_mcp_server_from_json_file(&path, "legacy_srv").unwrap());
        let raw2: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(raw2["mcpServers"].get("legacy_srv").is_none());
        assert!(raw2["mcpServers"].get("keep_me").is_some());

        // 3. Remove non-existent server -> returns Ok(false)
        assert!(!remove_mcp_server_from_json_file(&path, "not_there").unwrap());

        // 4. Empty name validation
        assert!(remove_mcp_server_from_json_file(&path, "").is_err());
        assert!(remove_mcp_server_from_json_file(&path, "   ").is_err());
    }

    #[test]
    fn merge_into_empty_file_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".mcp.json");

        // 0-byte file (e.g. created by `touch`)
        std::fs::write(&path, "").unwrap();

        // 1. merge_stdio on empty file
        merge_stdio_mcp_server_into_json_file(&path, "local", "python", &[]).unwrap();
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["mcpServers"]["local"]["command"], "python");

        // 2. merge_http on existing file
        merge_http_mcp_server_into_json_file(&path, "remote", "https://example.com/sse", None)
            .unwrap();
        let raw2: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            raw2["mcpServers"]["remote"]["url"],
            "https://example.com/sse"
        );

        // 3. remove on 0-byte file returns Ok(false)
        let empty_path = dir.path().join("empty.json");
        std::fs::write(&empty_path, "   \n").unwrap();
        assert!(!remove_mcp_server_from_json_file(&empty_path, "any").unwrap());
    }

    #[test]
    #[serial_test::serial]
    fn load_all_mcp_configs_preserves_disabled_status() {
        let config = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(config.path());
        let dir = tempfile::tempdir().unwrap();
        let proj_mcp = dir.path().join(".mcp.json");
        std::fs::write(
            &proj_mcp,
            r#"{
                "mcpServers": {
                    "enabled_srv": { "command": "python", "args": [] },
                    "disabled_srv": { "command": "node", "args": [], "disabled": true }
                }
            }"#,
        )
        .unwrap();

        let all = load_all_mcp_configs(dir.path()).unwrap();
        let enabled = all.iter().find(|s| s.name == "enabled_srv").unwrap();
        assert!(!enabled.disabled);

        let disabled = all.iter().find(|s| s.name == "disabled_srv").unwrap();
        assert!(disabled.disabled);

        // load_mcp_config filters out disabled
        let filtered = load_mcp_config(dir.path()).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "enabled_srv");
    }

    #[test]
    #[serial_test::serial]
    fn resolve_project_mcp_path_prefers_jeikcode_dir_over_root_fallback() {
        let config = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(config.path());
        let dir = tempfile::tempdir().unwrap();

        // 默认无 .jeikcode/mcp.json 时回退到根目录 .mcp.json
        assert_eq!(
            resolve_project_mcp_path(dir.path()),
            dir.path().join(".mcp.json")
        );
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{"mcpServers":{"root_srv":{"command":"node"}}}"#,
        )
        .unwrap();

        // 若 .jeikcode/mcp.json 存在，优先使用 .jeikcode/mcp.json
        std::fs::create_dir_all(dir.path().join(".jeikcode")).unwrap();
        std::fs::write(
            dir.path().join(".jeikcode").join("mcp.json"),
            r#"{"mcpServers":{"private_srv":{"command":"python"}}}"#,
        )
        .unwrap();
        assert_eq!(
            resolve_project_mcp_path(dir.path()),
            dir.path().join(".jeikcode").join("mcp.json")
        );
        let loaded = load_all_mcp_configs(dir.path()).unwrap();
        assert!(loaded.iter().any(|s| s.name == "private_srv"));
        assert!(!loaded.iter().any(|s| s.name == "root_srv"));
    }

    #[test]
    #[serial_test::serial]
    fn expand_env_vars_handles_utf8_and_bom_and_ignores_orphan_markers() {
        let dir = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _iso = jeikcode_config::test_util::IsolatedHome::at(home.path());

        std::env::set_var("JEIK_UTF8_TEST", "目录");
        let expanded = expand_env_vars("E:/中文/${JEIK_UTF8_TEST}/参数");
        assert_eq!(expanded, "E:/中文/目录/参数");
        std::env::remove_var("JEIK_UTF8_TEST");

        // UTF-8 BOM + orphan disabled marker without real transport definition
        let bom_json = "\u{feff}{\"mcpServers\":{\"ghost\":{\"disabled\":true}}}";
        std::fs::write(dir.path().join(".mcp.json"), bom_json).unwrap();
        assert!(load_all_mcp_configs(dir.path()).unwrap().is_empty());
        assert!(list_mcp_server_states(dir.path()).is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn load_global_mcp_config_ignores_workspace_disabled_and_overrides() {
        let home = tempfile::tempdir().unwrap();
        let _iso = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let workspace = tempfile::tempdir().unwrap();

        std::fs::write(
            global_mcp_path(),
            r#"{
              "mcpServers": {
                "ddg-search": { "command": "npx", "args": ["-y", "ddg"], "scope": "global" },
                "chrome-devtools": { "command": "npx", "args": ["-y", "cd"], "scope": "session" },
                "disabled-global": { "command": "node", "disabled": true }
              }
            }"#,
        )
        .unwrap();
        std::fs::write(
            workspace.path().join(".mcp.json"),
            r#"{
              "mcpServers": {
                "ddg-search": { "disabled": true },
                "workspace-only": { "command": "node" }
              }
            }"#,
        )
        .unwrap();

        // 合并后的工作区视图仍应被工作区的 disabled 屏蔽
        let merged = load_mcp_config(workspace.path()).unwrap();
        assert!(!merged.iter().any(|c| c.name == "ddg-search"));
        assert!(merged.iter().any(|c| c.name == "workspace-only"));

        // 纯全局视图必须不受工作区 disabled / 覆盖干扰，也不包含工作区私有项
        let global_only = load_global_mcp_config().unwrap();
        assert!(global_only.iter().any(|c| c.name == "ddg-search"));
        assert!(global_only.iter().any(|c| c.name == "chrome-devtools"));
        assert!(!global_only.iter().any(|c| c.name == "disabled-global"));
        assert!(!global_only.iter().any(|c| c.name == "workspace-only"));
    }

    #[test]
    #[serial_test::serial]
    fn home_dir_project_shares_global_mcp_file_without_mirroring_override() {
        let fake_home = tempfile::tempdir().unwrap();
        let jeikcode_home = fake_home.path().join(".jeikcode");
        std::fs::create_dir_all(&jeikcode_home).unwrap();
        let _iso = jeikcode_config::test_util::IsolatedHome::at(&jeikcode_home);

        std::fs::write(
            jeikcode_home.join("mcp.json"),
            r#"{
              "mcpServers": {
                "rea": { "command": "npx", "args": ["-y", "rea-agents@latest", "mcp"], "disabled": true }
              }
            }"#,
        )
        .unwrap();

        assert!(mcp_project_scope_shared(fake_home.path()));
        let states = list_mcp_server_states(fake_home.path());
        assert_eq!(states.len(), 1);
        assert!(states[0].defined_global);
        assert!(!states[0].defined_project);
        assert!(states[0].global_disabled);
        assert!(!states[0].project_disabled);
        assert_eq!(states[0].project_override, None);
        assert!(states[0].effective_disabled);

        // User-scope default must stay Global (not overwritten to Project by reading the same file twice).
        let all = load_all_mcp_configs(fake_home.path()).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].source, McpConfigSource::User);
        assert_eq!(all[0].scope, McpScope::Global);
        assert!(all[0].disabled);

        // Even a direct project-scope toggle on `~` must cleanly update the shared global file.
        set_mcp_server_disabled(fake_home.path(), "rea", false, false).unwrap();
        let after = list_mcp_server_states(fake_home.path());
        assert!(!after[0].global_disabled);
        assert!(!after[0].project_disabled);
        assert_eq!(after[0].project_override, None);
        assert!(!after[0].effective_disabled);
    }
}
