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

struct SchemaCacheState {
    by_project: RwLock<HashMap<PathBuf, SessionMcpSchemaSnapshot>>,
    probe_locks: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
    global_session: RwLock<Option<SessionMcpSchemaSnapshot>>,
    global_probe_lock: Mutex<()>,
}

static CACHE: OnceLock<SchemaCacheState> = OnceLock::new();

fn cache() -> &'static SchemaCacheState {
    CACHE.get_or_init(|| SchemaCacheState {
        by_project: RwLock::new(HashMap::new()),
        probe_locks: Mutex::new(HashMap::new()),
        global_session: RwLock::new(None),
        global_probe_lock: Mutex::new(()),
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
    cache().global_session.read().await.clone()
}

pub async fn invalidate_global_session_mcp_schema() {
    *cache().global_session.write().await = None;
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
    refresh_session_mcp_schema_locked(project_dir, &key).await
}

async fn refresh_session_mcp_schema_locked(
    project_dir: &Path,
    key: &Path,
) -> SessionMcpSchemaSnapshot {
    let probe = McpRegistry::from_config_background_for_scope(
        project_dir,
        None,
        super::config::McpScope::Session,
    );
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
    let snapshot = probe_session_registry(probe, configs).await;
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
    refresh_global_session_mcp_schema_locked().await
}

async fn refresh_global_session_mcp_schema_locked() -> SessionMcpSchemaSnapshot {
    let probe = McpRegistry::from_global_session_config_background();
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
    let snapshot = probe_session_registry(probe, configs).await;
    *cache().global_session.write().await = Some(snapshot.clone());
    snapshot
}

/// Return the cached snapshot, probing once if this project has never been
/// probed in the current process. Uses double-checked locking so concurrent callers
/// only trigger a single probe pass.
pub async fn ensure_session_mcp_schema(project_dir: &Path) -> SessionMcpSchemaSnapshot {
    if let Some(snapshot) = cached_session_mcp_schema(project_dir).await {
        return snapshot;
    }
    let key = project_key(project_dir);
    let lock = probe_lock(project_dir).await;
    let _guard = lock.lock().await;
    if let Some(snapshot) = cached_session_mcp_schema(project_dir).await {
        return snapshot;
    }
    refresh_session_mcp_schema_locked(project_dir, &key).await
}

/// 返回纯全局 `scope = "session"` 缓存快照；若尚未探测则触发一次带双检锁的探测。
pub async fn ensure_global_session_mcp_schema() -> SessionMcpSchemaSnapshot {
    if let Some(snapshot) = cached_global_session_mcp_schema().await {
        return snapshot;
    }
    let _guard = cache().global_probe_lock.lock().await;
    if let Some(snapshot) = cached_global_session_mcp_schema().await {
        return snapshot;
    }
    refresh_global_session_mcp_schema_locked().await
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
