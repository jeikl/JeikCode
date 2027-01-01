//! Shared read-only schema cache for `scope=session` MCP servers.
//!
//! A short-lived probe process runs `initialize` + `tools/list`, publishes the
//! snapshot, then shuts down. Every session reads that snapshot so WebUI/TUI
//! can show Connected and the agent can discover tools without spawning a
//! per-session process until the first `call_tool`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use tokio::sync::{Mutex, RwLock};

use super::client::McpToolInfo;
use super::config::{load_global_mcp_config, load_mcp_config, McpScope, McpServerConfig};
use super::registry::McpRegistry;
use super::types::ServerStatus;
use super::CONNECT_TIMEOUT;

#[derive(Clone, Debug, Default)]
pub struct SessionMcpSchemaSnapshot {
    pub tools: Vec<McpToolInfo>,
    pub instructions: std::collections::BTreeMap<String, String>,
    pub descriptions: std::collections::BTreeMap<String, String>,
    pub statuses: Vec<(String, ServerStatus)>,
    /// Allowed `scope=session` configs captured with this probe. Live
    /// registries diff against this to recycle only servers whose transport
    /// identity changed.
    pub configs: Vec<McpServerConfig>,
}

#[derive(Clone, Debug)]
struct CachedServerProbe {
    tools: Vec<McpToolInfo>,
    instructions: Option<String>,
    status: ServerStatus,
}

struct SchemaCacheState {
    by_project: RwLock<HashMap<PathBuf, SessionMcpSchemaSnapshot>>,
    probe_locks: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
    global_session: RwLock<Option<SessionMcpSchemaSnapshot>>,
    global_probe_lock: Mutex<()>,
    /// 按 `(server_name, spawn_identity)` 共享已成功探测的元数据，跨项目与全局设置页直接 0ms 复用。
    by_identity: RwLock<HashMap<(String, String), CachedServerProbe>>,
    identity_locks: Mutex<HashMap<(String, String), Arc<Mutex<()>>>>,
}

static CACHE: OnceLock<SchemaCacheState> = OnceLock::new();

fn cache() -> &'static SchemaCacheState {
    CACHE.get_or_init(|| SchemaCacheState {
        by_project: RwLock::new(HashMap::new()),
        probe_locks: Mutex::new(HashMap::new()),
        global_session: RwLock::new(None),
        global_probe_lock: Mutex::new(()),
        by_identity: RwLock::new(HashMap::new()),
        identity_locks: Mutex::new(HashMap::new()),
    })
}

fn project_key(project_dir: &Path) -> PathBuf {
    let path = crate::pathnorm::canonicalize(project_dir)
        .unwrap_or_else(|_| crate::pathnorm::strip_verbatim_path(project_dir));
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    }
    #[cfg(not(target_os = "windows"))]
    {
        path
    }
}

pub async fn cached_session_mcp_schema(project_dir: &Path) -> Option<SessionMcpSchemaSnapshot> {
    let key = project_key(project_dir);
    cache().by_project.read().await.get(&key).cloned()
}

pub async fn cached_global_session_mcp_schema() -> Option<SessionMcpSchemaSnapshot> {
    let (snapshot, complete) = cached_global_session_mcp_schema_status().await;
    complete.then_some(snapshot)
}

/// Zero-spawn read-only lookup of cached discovered tool aliases for one
/// `(name, spawn_identity)` server entry.
pub async fn cached_probe_tool_aliases(name: &str, spawn_identity: &str) -> Vec<String> {
    let key = (name.to_string(), spawn_identity.to_string());
    let mut aliases: Vec<String> = cache()
        .by_identity
        .read()
        .await
        .get(&key)
        .map(|entry| {
            entry
                .tools
                .iter()
                .map(|tool| super::tool::mcp_tool_full_name(&tool.server_name, &tool.tool_name))
                .collect()
        })
        .unwrap_or_default();
    aliases.sort();
    aliases.dedup();
    aliases
}

/// Split non-session (`project` / `global`) configs into a synchronously hydrated
/// snapshot for every `(name, spawn_identity)` hit in `by_identity`, plus the
/// remaining configs that still need background probing.
pub async fn split_cached_non_session_schema(
    configs: Vec<McpServerConfig>,
) -> (SessionMcpSchemaSnapshot, Vec<McpServerConfig>) {
    let by_identity = cache().by_identity.read().await;
    let mut hits = Vec::new();
    let mut missing = Vec::new();
    for config in configs {
        let id_key = (config.name.clone(), config.spawn_identity());
        if let Some(entry) = by_identity.get(&id_key) {
            hits.push((config, entry.clone()));
        } else {
            missing.push(config);
        }
    }
    drop(by_identity);
    (assemble_session_snapshot(hits), missing)
}

fn prev_failed_status_for_config(
    prev: Option<&SessionMcpSchemaSnapshot>,
    config: &McpServerConfig,
) -> Option<ServerStatus> {
    let snapshot = prev?;
    let expected_id = config.spawn_identity();
    let matches_identity = snapshot
        .configs
        .iter()
        .any(|prev_cfg| prev_cfg.name == config.name && prev_cfg.spawn_identity() == expected_id);
    if !matches_identity {
        return None;
    }
    snapshot
        .statuses
        .iter()
        .find(|(name, _)| name == &config.name)
        .and_then(|(_, status)| match status {
            ServerStatus::Failed(_) => Some(status.clone()),
            _ => None,
        })
}

/// 返回项目 `scope = "session"` 当前可复用的快照以及是否已覆盖全部允许的会话服务。
/// 命中的 `(name, spawn_identity)` 直接 0ms 拼装；未完成（仍含 `Connecting` 占位）时
/// 绝不写入 `by_project`，避免后续 `ensure_session_mcp_schema` 被占位快照短路导致永远卡黄。
pub async fn cached_session_mcp_schema_status(
    project_dir: &Path,
) -> (SessionMcpSchemaSnapshot, bool) {
    let key = project_key(project_dir);
    let configs = match load_mcp_config(project_dir) {
        Ok(_) => allowed_session_configs(project_dir),
        Err(_) => {
            if let Some(snapshot) = cache().by_project.read().await.get(&key).cloned() {
                return (snapshot, true);
            }
            return (SessionMcpSchemaSnapshot::default(), true);
        }
    };
    if configs.is_empty() {
        let snapshot = SessionMcpSchemaSnapshot::default();
        cache()
            .by_project
            .write()
            .await
            .insert(key.clone(), snapshot.clone());
        super::session_pool::SessionMcpPool::global()
            .hydrate_project(&key, &snapshot)
            .await;
        return (snapshot, true);
    }
    let prev_snapshot = cache().by_project.read().await.get(&key).cloned();
    let by_identity = cache().by_identity.read().await;
    let mut entries = Vec::with_capacity(configs.len());
    let mut missing = 0usize;
    for config in &configs {
        let id_key = (config.name.clone(), config.spawn_identity());
        if let Some(entry) = by_identity.get(&id_key) {
            entries.push((config.clone(), entry.clone()));
        } else if let Some(failed_status) =
            prev_failed_status_for_config(prev_snapshot.as_ref(), config)
        {
            // Keep terminal failures for the same spawn identity so polling never
            // resets a broken server back to yellow `connecting` or respawns endlessly.
            entries.push((
                config.clone(),
                CachedServerProbe {
                    tools: Vec::new(),
                    instructions: None,
                    status: failed_status,
                },
            ));
        } else {
            missing += 1;
            entries.push((
                config.clone(),
                CachedServerProbe {
                    tools: Vec::new(),
                    instructions: None,
                    status: ServerStatus::Connecting,
                },
            ));
        }
    }
    drop(by_identity);
    let complete = missing == 0;
    let snapshot = assemble_session_snapshot(entries);
    if complete {
        cache()
            .by_project
            .write()
            .await
            .insert(key.clone(), snapshot.clone());
    }
    super::session_pool::SessionMcpPool::global()
        .hydrate_project(&key, &snapshot)
        .await;
    (snapshot, complete)
}

/// Non-blocking project `scope=session` reconciliation: immediately projects all
/// `by_identity` cache hits and spawns background probing only when servers are missing
/// (or when `retry_failed` is requested).
pub async fn reconcile_session_mcp_schema_nonblocking(project_dir: &Path, retry_failed: bool) {
    let (_snapshot, complete) = cached_session_mcp_schema_status(project_dir).await;
    if !complete || retry_failed {
        let dir = project_dir.to_path_buf();
        tokio::spawn(async move {
            let _ = reconcile_session_mcp_schema(&dir).await;
        });
    }
}

/// Non-blocking global `scope=session` reconciliation: immediately updates `global_session`
/// from `by_identity` hits and probes missing entries in the background.
pub async fn reconcile_global_session_mcp_schema_nonblocking() {
    let (_snapshot, complete) = cached_global_session_mcp_schema_status().await;
    if !complete {
        tokio::spawn(async {
            let _ = reconcile_global_session_mcp_schema().await;
        });
    }
}

/// 返回纯全局 `scope = "session"` 当前可复用的快照以及是否已覆盖全部已配置服务。
/// 未命中 `global_session` 时按 `(name, spawn_identity)` 从 `by_identity` 零进程开销拼装。
pub async fn cached_global_session_mcp_schema_status() -> (SessionMcpSchemaSnapshot, bool) {
    if let Some(snapshot) = cache().global_session.read().await.clone() {
        return (snapshot, true);
    }
    let configs: Vec<McpServerConfig> = load_global_mcp_config()
        .unwrap_or_default()
        .into_iter()
        .filter(|config| config.scope == McpScope::Session)
        .collect();
    if configs.is_empty() {
        return (SessionMcpSchemaSnapshot::default(), true);
    }
    let by_identity = cache().by_identity.read().await;
    let mut hits = Vec::with_capacity(configs.len());
    for config in &configs {
        let key = (config.name.clone(), config.spawn_identity());
        if let Some(entry) = by_identity.get(&key) {
            hits.push((config.clone(), entry.clone()));
        }
    }
    drop(by_identity);
    let complete = hits.len() == configs.len();
    let snapshot = assemble_session_snapshot(hits);
    if complete {
        *cache().global_session.write().await = Some(snapshot.clone());
    }
    (snapshot, complete)
}

pub async fn invalidate_global_session_mcp_schema() {
    *cache().global_session.write().await = None;
    cache().by_identity.write().await.clear();
}

/// Drop cached probe metadata only for `server_name`, keeping every other
/// healthy server's `by_identity` snapshot intact.
pub async fn invalidate_server_probe_cache(server_name: &str) {
    *cache().global_session.write().await = None;
    cache()
        .by_identity
        .write()
        .await
        .retain(|(name, _), _| name != server_name);
    let mut by_project = cache().by_project.write().await;
    for snapshot in by_project.values_mut() {
        snapshot.statuses.retain(|(name, _)| name != server_name);
        snapshot.configs.retain(|cfg| cfg.name != server_name);
        snapshot
            .tools
            .retain(|tool| tool.server_name != server_name);
        snapshot.instructions.remove(server_name);
        snapshot.descriptions.remove(server_name);
    }
}

async fn identity_probe_lock(name: &str, spawn_identity: &str) -> Arc<Mutex<()>> {
    let key = (name.to_string(), spawn_identity.to_string());
    let mut locks = cache().identity_locks.lock().await;
    locks
        .entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

fn assemble_session_snapshot(
    entries: Vec<(McpServerConfig, CachedServerProbe)>,
) -> SessionMcpSchemaSnapshot {
    let mut tools = Vec::new();
    let mut instructions = std::collections::BTreeMap::new();
    let mut descriptions = std::collections::BTreeMap::new();
    let mut statuses = Vec::with_capacity(entries.len());
    let mut configs = Vec::with_capacity(entries.len());
    for (config, entry) in entries {
        let desc = config.description.trim();
        if !desc.is_empty() {
            descriptions.insert(config.name.clone(), desc.to_string());
        }
        if let Some(instruction) = entry.instructions.filter(|text| !text.trim().is_empty()) {
            instructions.insert(config.name.clone(), instruction);
        }
        tools.extend(entry.tools);
        statuses.push((config.name.clone(), entry.status));
        configs.push(config);
    }
    tools.sort_by(|left, right| {
        (&left.server_name, &left.tool_name).cmp(&(&right.server_name, &right.tool_name))
    });
    statuses.sort_by(|left, right| left.0.cmp(&right.0));
    SessionMcpSchemaSnapshot {
        tools,
        instructions,
        descriptions,
        statuses,
        configs,
    }
}

async fn probe_or_reuse_session_configs(
    configs: Vec<McpServerConfig>,
    force_refresh: bool,
) -> SessionMcpSchemaSnapshot {
    probe_or_reuse_configs(configs, force_refresh, true).await
}

async fn probe_or_reuse_configs(
    configs: Vec<McpServerConfig>,
    force_refresh: bool,
    session_scope: bool,
) -> SessionMcpSchemaSnapshot {
    let futs = configs.into_iter().map(|config| async move {
        let id_key = (config.name.clone(), config.spawn_identity());
        let lock = identity_probe_lock(&id_key.0, &id_key.1).await;
        let _guard = lock.lock().await;
        if !force_refresh {
            if let Some(hit) = cache().by_identity.read().await.get(&id_key).cloned() {
                return (config, hit);
            }
        }
        let probe = if session_scope {
            McpRegistry::from_session_configs_background(vec![config.clone()])
        } else {
            // Probe `global` servers in isolated project mode so `probe.shutdown()`
            // actually tears down the short-lived child instead of leaving a
            // persistent singleton inside `GlobalMcpPool`.
            let mut isolated = config.clone();
            if isolated.scope == McpScope::Global {
                isolated.scope = McpScope::Project;
            }
            McpRegistry::from_non_session_configs_background(vec![isolated])
        };
        let snapshot = probe_session_registry(probe, vec![config.clone()]).await;
        let status = snapshot
            .statuses
            .iter()
            .find(|(name, _)| name == &config.name)
            .map(|(_, status)| status.clone())
            .unwrap_or(ServerStatus::Disconnected);
        let tools = snapshot
            .tools
            .into_iter()
            .filter(|tool| tool.server_name == config.name)
            .collect::<Vec<_>>();
        let instructions = snapshot.instructions.get(&config.name).cloned();
        let entry = CachedServerProbe {
            tools,
            instructions,
            status,
        };
        let mut by_identity = cache().by_identity.write().await;
        if matches!(entry.status, ServerStatus::Connected) {
            by_identity.insert(id_key, entry.clone());
        } else {
            by_identity.remove(&id_key);
        }
        drop(by_identity);
        (config, entry)
    });
    let results = futures::future::join_all(futs).await;
    assemble_session_snapshot(results)
}

/// Probe (or reuse `by_identity`) non-session (`project` / `global`) MCP server
/// metadata via short-lived probes that immediately shut down after `tools/list`.
pub async fn ensure_non_session_mcp_schema(
    configs: Vec<McpServerConfig>,
) -> SessionMcpSchemaSnapshot {
    probe_or_reuse_configs(configs, false, false).await
}

/// Force-refresh non-session (`project` / `global`) MCP server metadata via
/// short-lived probes that immediately shut down after `tools/list`.
pub async fn refresh_non_session_mcp_schema(
    configs: Vec<McpServerConfig>,
) -> SessionMcpSchemaSnapshot {
    probe_or_reuse_configs(configs, true, false).await
}

async fn probe_lock(project_dir: &Path) -> Arc<Mutex<()>> {
    let key = project_key(project_dir);
    let mut locks = cache().probe_locks.lock().await;
    locks
        .entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

async fn probe_session_registry(
    probe: McpRegistry,
    configs: Vec<McpServerConfig>,
) -> SessionMcpSchemaSnapshot {
    probe.wait_for_initial_connections(CONNECT_TIMEOUT).await;
    let tools = probe.list_all_tools_cached().await;
    let statuses = probe.server_statuses().await;
    let instructions = probe.server_instructions_snapshot();
    let descriptions = probe.server_descriptions_snapshot();
    probe.shutdown().await;
    SessionMcpSchemaSnapshot {
        tools,
        instructions,
        descriptions,
        statuses,
        configs,
    }
}

/// Run one short-lived session-scope registry, store the snapshot, hydrate any
/// already-live session registries, then shut the probe down. Existing
/// per-session transports are left running.
pub async fn refresh_session_mcp_schema(project_dir: &Path) -> SessionMcpSchemaSnapshot {
    let key = project_key(project_dir);
    let lock = probe_lock(project_dir).await;
    let _guard = lock.lock().await;
    refresh_session_mcp_schema_locked(project_dir, &key, true).await
}

/// Reconcile a project's `scope=session` schema snapshot against disk while
/// reusing `by_identity` for unchanged healthy servers (0ms hit, no re-probe).
pub async fn reconcile_session_mcp_schema(project_dir: &Path) -> SessionMcpSchemaSnapshot {
    let key = project_key(project_dir);
    let lock = probe_lock(project_dir).await;
    let _guard = lock.lock().await;
    refresh_session_mcp_schema_locked(project_dir, &key, false).await
}

async fn refresh_session_mcp_schema_locked(
    project_dir: &Path,
    key: &Path,
    force_refresh: bool,
) -> SessionMcpSchemaSnapshot {
    let configs = match load_mcp_config(project_dir) {
        Ok(_) => allowed_session_configs(project_dir),
        Err(_) => cache()
            .by_project
            .read()
            .await
            .get(key)
            .map(|previous| previous.configs.clone())
            .unwrap_or_default(),
    };
    let snapshot = probe_or_reuse_session_configs(configs, force_refresh).await;
    cache()
        .by_project
        .write()
        .await
        .insert(key.to_path_buf(), snapshot.clone());
    super::session_pool::SessionMcpPool::global()
        .hydrate_project(key, &snapshot)
        .await;
    snapshot
}

/// 探测仅由 `$JEIKCODE_HOME/mcp.json` 声明的 `scope = "session"` MCP 工具与状态快照，
/// 不受任何工作区 `.mcp.json` 覆盖或信任门控影响。
pub async fn refresh_global_session_mcp_schema() -> SessionMcpSchemaSnapshot {
    let _guard = cache().global_probe_lock.lock().await;
    refresh_global_session_mcp_schema_locked(true).await
}

/// Reconcile the pure-global `scope=session` schema snapshot while reusing
/// `by_identity` for unchanged servers.
pub async fn reconcile_global_session_mcp_schema() -> SessionMcpSchemaSnapshot {
    let _guard = cache().global_probe_lock.lock().await;
    refresh_global_session_mcp_schema_locked(false).await
}

async fn refresh_global_session_mcp_schema_locked(force_refresh: bool) -> SessionMcpSchemaSnapshot {
    let configs = match load_global_mcp_config() {
        Ok(configs) => configs
            .into_iter()
            .filter(|config| config.scope == McpScope::Session)
            .collect(),
        Err(_) => cache()
            .global_session
            .read()
            .await
            .as_ref()
            .map(|previous| previous.configs.clone())
            .unwrap_or_default(),
    };
    let snapshot = probe_or_reuse_session_configs(configs, force_refresh).await;
    *cache().global_session.write().await = Some(snapshot.clone());
    snapshot
}

/// Return the cached complete snapshot, probing once for any missing servers
/// (while preserving cached healthy entries and terminal failures matching the
/// current spawn identity). Uses double-checked locking so concurrent callers
/// only trigger a single probe pass.
pub async fn ensure_session_mcp_schema(project_dir: &Path) -> SessionMcpSchemaSnapshot {
    let (snapshot, complete) = cached_session_mcp_schema_status(project_dir).await;
    if complete {
        return snapshot;
    }
    let key = project_key(project_dir);
    let lock = probe_lock(project_dir).await;
    let _guard = lock.lock().await;
    let (snapshot, complete) = cached_session_mcp_schema_status(project_dir).await;
    if complete {
        return snapshot;
    }
    let prev_snapshot = cache().by_project.read().await.get(&key).cloned();
    let configs = match load_mcp_config(project_dir) {
        Ok(_) => allowed_session_configs(project_dir),
        Err(_) => Vec::new(),
    };
    let mut retained_entries: Vec<(McpServerConfig, CachedServerProbe)> = Vec::new();
    let mut to_probe: Vec<McpServerConfig> = Vec::new();
    for config in configs {
        if let Some(failed_status) = prev_failed_status_for_config(prev_snapshot.as_ref(), &config)
        {
            retained_entries.push((
                config,
                CachedServerProbe {
                    tools: Vec::new(),
                    instructions: None,
                    status: failed_status,
                },
            ));
        } else {
            to_probe.push(config);
        }
    }
    let probed = probe_or_reuse_session_configs(to_probe, false).await;
    let snapshot = if retained_entries.is_empty() {
        probed
    } else {
        let mut combined = retained_entries;
        for config in probed.configs {
            let status = probed
                .statuses
                .iter()
                .find(|(name, _)| name == &config.name)
                .map(|(_, status)| status.clone())
                .unwrap_or(ServerStatus::Disconnected);
            let tools = probed
                .tools
                .iter()
                .filter(|tool| tool.server_name == config.name)
                .cloned()
                .collect();
            let instructions = probed.instructions.get(&config.name).cloned();
            combined.push((
                config,
                CachedServerProbe {
                    tools,
                    instructions,
                    status,
                },
            ));
        }
        assemble_session_snapshot(combined)
    };
    cache()
        .by_project
        .write()
        .await
        .insert(key.clone(), snapshot.clone());
    super::session_pool::SessionMcpPool::global()
        .hydrate_project(&key, &snapshot)
        .await;
    snapshot
}

/// 返回纯全局 `scope = "session"` 缓存快照；若尚未探测则触发一次带双检锁的按需探测（复用 `by_identity`）。
pub async fn ensure_global_session_mcp_schema() -> SessionMcpSchemaSnapshot {
    if let Some(snapshot) = cached_global_session_mcp_schema().await {
        return snapshot;
    }
    let _guard = cache().global_probe_lock.lock().await;
    if let Some(snapshot) = cached_global_session_mcp_schema().await {
        return snapshot;
    }
    let configs = load_global_mcp_config()
        .unwrap_or_default()
        .into_iter()
        .filter(|config| config.scope == McpScope::Session)
        .collect();
    let snapshot = probe_or_reuse_session_configs(configs, false).await;
    *cache().global_session.write().await = Some(snapshot.clone());
    snapshot
}

fn allowed_session_configs(project_dir: &Path) -> Vec<McpServerConfig> {
    match load_mcp_config(project_dir) {
        Ok(configs) => {
            let session: Vec<_> = configs
                .into_iter()
                .filter(|config| config.scope == McpScope::Session)
                .collect();
            McpRegistry::partition_by_trust(session, project_dir).0
        }
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
pub(crate) async fn seed_identity_probe_for_test(
    name: &str,
    spawn_identity: &str,
    tools: Vec<McpToolInfo>,
    status: ServerStatus,
) {
    cache().by_identity.write().await.insert(
        (name.to_string(), spawn_identity.to_string()),
        CachedServerProbe {
            tools,
            instructions: None,
            status,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[serial_test::serial]
    async fn global_session_status_reuses_by_identity_and_ignores_mismatched_override() {
        let dir = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(dir.path());
        std::fs::write(
            dir.path().join("mcp.json"),
            serde_json::json!({
                "mcpServers": {
                    "shared-browser": {
                        "url": "https://example.test/global",
                        "scope": "session",
                        "description": "Shared browser"
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        invalidate_global_session_mcp_schema().await;
        let global_cfg = load_global_mcp_config()
            .unwrap()
            .into_iter()
            .find(|cfg| cfg.name == "shared-browser")
            .unwrap();

        // 仅写入不同 spawn_identity（如工作区覆盖 URL）时绝不能误命中全局缓存。
        cache().by_identity.write().await.insert(
            (
                "shared-browser".to_string(),
                "different-identity".to_string(),
            ),
            CachedServerProbe {
                tools: Vec::new(),
                instructions: None,
                status: ServerStatus::Connected,
            },
        );
        let (_, complete_mismatch) = cached_global_session_mcp_schema_status().await;
        assert!(
            !complete_mismatch,
            "mismatched workspace override identity must not satisfy global status"
        );

        // 写入相同 (name, spawn_identity) 后必须 0ms 完整命中，不再触发探测。
        cache().by_identity.write().await.insert(
            (global_cfg.name.clone(), global_cfg.spawn_identity()),
            CachedServerProbe {
                tools: vec![McpToolInfo {
                    server_name: "shared-browser".into(),
                    tool_name: "snapshot".into(),
                    description: "Take snapshot".into(),
                    input_schema: serde_json::json!({"type":"object"}),
                    read_only: true,
                }],
                instructions: None,
                status: ServerStatus::Connected,
            },
        );
        let (snapshot, complete) = cached_global_session_mcp_schema_status().await;
        assert!(complete);
        assert_eq!(snapshot.tools.len(), 1);
        assert_eq!(snapshot.statuses[0].0, "shared-browser");
        assert!(matches!(snapshot.statuses[0].1, ServerStatus::Connected));
        assert_eq!(
            snapshot
                .descriptions
                .get("shared-browser")
                .map(String::as_str),
            Some("Shared browser")
        );

        // invalidate 必须同时清空 global_session 与 by_identity。
        invalidate_global_session_mcp_schema().await;
        assert!(cache().global_session.read().await.is_none());
        assert!(cache().by_identity.read().await.is_empty());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn session_status_placeholder_never_blocks_probe_and_preserves_terminal_failure() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        std::fs::write(
            project.path().join(".mcp.json"),
            serde_json::json!({
                "mcpServers": {
                    "broken-session": {
                        "command": "jeikcode-nonexistent-session-mcp-test-bin",
                        "scope": "session"
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        crate::mcp::trust::trust_project(project.path()).unwrap();
        invalidate_global_session_mcp_schema().await;
        cache()
            .by_project
            .write()
            .await
            .remove(&project_key(project.path()));

        // First status read reports Connecting + incomplete and must NOT poison by_project.
        let (initial, complete) = cached_session_mcp_schema_status(project.path()).await;
        assert!(!complete);
        assert!(matches!(
            initial.statuses.first().map(|(_, s)| s),
            Some(ServerStatus::Connecting)
        ));
        assert!(
            cached_session_mcp_schema(project.path()).await.is_none(),
            "incomplete Connecting placeholder must not be persisted into by_project"
        );

        // ensure_session_mcp_schema must actually run the probe and reach Failed, not deadlock on Connecting.
        let probed = ensure_session_mcp_schema(project.path()).await;
        assert!(
            matches!(
                probed.statuses.first().map(|(_, s)| s),
                Some(ServerStatus::Failed(_))
            ),
            "expected Failed after probe, got {:?}",
            probed.statuses
        );

        // Subsequent status polls must preserve terminal Failed for the same spawn identity (no yellow reset / probe loop).
        let (after_poll, complete_after) = cached_session_mcp_schema_status(project.path()).await;
        assert!(complete_after);
        assert!(matches!(
            after_poll.statuses.first().map(|(_, s)| s),
            Some(ServerStatus::Failed(_))
        ));

        // Explicit server invalidation clears its cached failure so retry/refresh probes again.
        invalidate_server_probe_cache("broken-session").await;
        let (after_invalidate, complete_invalidated) =
            cached_session_mcp_schema_status(project.path()).await;
        assert!(!complete_invalidated);
        assert!(matches!(
            after_invalidate.statuses.first().map(|(_, s)| s),
            Some(ServerStatus::Connecting)
        ));

        // Editing the server config (changing spawn_identity) also drops stale Failed state.
        let _ = ensure_session_mcp_schema(project.path()).await;
        std::fs::write(
            project.path().join(".mcp.json"),
            serde_json::json!({
                "mcpServers": {
                    "broken-session": {
                        "command": "jeikcode-nonexistent-session-mcp-test-bin-v2",
                        "scope": "session"
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        let (after_edit, complete_after_edit) =
            cached_session_mcp_schema_status(project.path()).await;
        assert!(!complete_after_edit);
        assert!(matches!(
            after_edit.statuses.first().map(|(_, s)| s),
            Some(ServerStatus::Connecting)
        ));

        cache()
            .by_project
            .write()
            .await
            .remove(&project_key(project.path()));
        invalidate_global_session_mcp_schema().await;
    }
}
