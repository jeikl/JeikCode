//! Per-project MCP connection pool for a single driver process.
//!
//! Transports are shared across every [`CodingRuntime`] that targets the same
//! working directory (TUI foreground/background slots, CLI, daemon `/chat`).
//! Reload tears down the previous registry — stdio subprocess trees included —
//! before building a replacement from disk.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use tokio::sync::{watch, Mutex, RwLock};

use super::registry::McpRegistry;

/// Maximum number of per-project MCP registries cached in one process.
pub const MCP_CACHE_MAX: usize = 5;

/// Cached MCP registry for a specific project directory.
#[derive(Clone)]
pub struct CachedMcpRegistry {
    pub registry: Arc<McpRegistry>,
    pub last_used: Instant,
}

struct ProjectMcpSlot {
    registry: Arc<McpRegistry>,
    generation: watch::Sender<u64>,
    last_used: Instant,
}

/// Process-wide pool keyed by project working directory, plus an isolated slot
/// evaluating pure global (`$JEIKCODE_HOME/mcp.json`) configs.
pub struct ProjectMcpPool {
    slots: RwLock<HashMap<PathBuf, ProjectMcpSlot>>,
    global_slot: RwLock<Option<Arc<McpRegistry>>>,
    /// Serializes only registry lifecycle transitions. MCP tool calls never
    /// take this lock: sessions continue to call shared transports concurrently.
    /// Without it, two cache misses (or a miss racing reload) can both spawn a
    /// complete registry and one becomes an unreachable process-tree leak.
    lifecycle: Mutex<()>,
    global_lifecycle: Mutex<()>,
}

static GLOBAL_MCP_POOL: OnceLock<Arc<ProjectMcpPool>> = OnceLock::new();

impl ProjectMcpPool {
    pub fn new() -> Self {
        Self {
            slots: RwLock::new(HashMap::new()),
            global_slot: RwLock::new(None),
            lifecycle: Mutex::new(()),
            global_lifecycle: Mutex::new(()),
        }
    }

    /// Non-blocking slot occupancy check for `JEIKCODE_PERF_TRACE`.
    pub fn slot_count_try(&self) -> (Option<usize>, Option<bool>) {
        let project_slots = self.slots.try_read().ok().map(|g| g.len());
        let has_global = self.global_slot.try_read().ok().map(|g| g.is_some());
        (project_slots, has_global)
    }

    /// 获取或延迟初始化纯全局 MCP 注册表（仅来自 `$JEIKCODE_HOME/mcp.json`，不绑定任何工作区）。
    pub async fn global_registry(&self) -> Arc<McpRegistry> {
        if let Some(existing) = self.global_slot.read().await.clone() {
            return existing;
        }
        let _lifecycle = self.global_lifecycle.lock().await;
        if let Some(existing) = self.global_slot.read().await.clone() {
            return existing;
        }
        let configs = super::config::load_global_mcp_config().unwrap_or_default();
        let registry = Arc::new(McpRegistry::from_non_session_configs_lazy(
            configs, None, None,
        ));
        hydrate_cached_and_spawn_missing(
            registry.clone(),
            registry.pending_configs_snapshot(),
            false,
        )
        .await;
        spawn_mcp_registry_warmup(registry.clone());
        tokio::spawn(async {
            let _ = super::schema_cache::ensure_global_session_mcp_schema().await;
        });
        *self.global_slot.write().await = Some(registry.clone());
        registry
    }

    /// 从已有缓存注册表按 `(name, spawn_identity)` 复用实时状态与工具缓存，
    /// 避免打开全局设置页时为已连接的 MCP 重复拉起进程。
    pub async fn find_cached_server_snapshot(
        &self,
        preferred_project: Option<&Path>,
        name: &str,
        spawn_identity: &str,
    ) -> Option<(super::types::ServerStatus, Vec<super::client::McpToolInfo>)> {
        let mut candidates: Vec<Arc<McpRegistry>> = Vec::new();
        {
            let slots = self.slots.read().await;
            if let Some(dir) = preferred_project {
                let key = project_key(dir);
                if let Some(slot) = slots.get(&key) {
                    candidates.push(slot.registry.clone());
                }
            }
            for slot in slots.values() {
                if !candidates
                    .iter()
                    .any(|existing| Arc::ptr_eq(existing, &slot.registry))
                {
                    candidates.push(slot.registry.clone());
                }
            }
        }
        if let Some(global) = self.global_slot.read().await.clone() {
            if !candidates
                .iter()
                .any(|existing| Arc::ptr_eq(existing, &global))
            {
                candidates.push(global);
            }
        }
        for reg in candidates {
            if !reg.has_matching_config(name, spawn_identity) {
                continue;
            }
            let status = reg
                .server_statuses()
                .await
                .into_iter()
                .find(|(server, _)| server == name)
                .map(|(_, status)| status)
                .unwrap_or(super::types::ServerStatus::Connecting);
            let tools = if matches!(status, super::types::ServerStatus::Connected) {
                let cached = reg.cached_tools_for_server_nonblocking(name).await;
                if cached.is_empty() {
                    reg.list_tools_for_server(name).await
                } else {
                    cached
                }
            } else {
                Vec::new()
            };
            return Some((status, tools));
        }
        None
    }

    /// 仅针对未被任何已有项目槽位覆盖的全局非 session MCP 按需维护 `global_slot`。
    pub async fn ensure_global_uncovered_registry(
        &self,
        uncovered: Vec<super::config::McpServerConfig>,
    ) -> Arc<McpRegistry> {
        let target_ids: std::collections::BTreeMap<String, String> = uncovered
            .iter()
            .map(|config| (config.name.clone(), config.spawn_identity()))
            .collect();
        if let Some(existing) = self.global_slot.read().await.clone() {
            if existing.matches_configured_identities(&target_ids) {
                return existing;
            }
        }
        let _lifecycle = self.global_lifecycle.lock().await;
        if let Some(existing) = self.global_slot.read().await.clone() {
            if existing.matches_configured_identities(&target_ids) {
                return existing;
            }
        }
        let registry = Arc::new(McpRegistry::from_non_session_configs_lazy(
            uncovered, None, None,
        ));
        hydrate_cached_and_spawn_missing(
            registry.clone(),
            registry.pending_configs_snapshot(),
            false,
        )
        .await;
        spawn_mcp_registry_warmup(registry.clone());
        let stale = {
            let mut slot = self.global_slot.write().await;
            std::mem::replace(&mut *slot, Some(registry.clone()))
        };
        if let Some(stale) = stale {
            if !Arc::ptr_eq(&stale, &registry) {
                stale.shutdown().await;
            }
        }
        registry
    }

    /// 释放旧 `global_slot` 并清空全局/按身份共享的 session 探测缓存，
    /// 避免紧随其后的 `reload_all()` 触发双重拉起与双重探测。
    pub async fn evict_global(&self) {
        super::schema_cache::invalidate_global_session_mcp_schema().await;
        let _lifecycle = self.global_lifecycle.lock().await;
        let stale = self.global_slot.write().await.take();
        if let Some(stale) = stale {
            stale.shutdown().await;
        }
    }

    /// 重建纯全局 MCP 注册表并清除陈旧的全局 `scope = "session"` 探针快照。
    pub async fn reload_global(&self) -> Arc<McpRegistry> {
        super::GlobalMcpPool::global().reconcile_from_disk().await;
        super::schema_cache::invalidate_global_session_mcp_schema().await;
        let _lifecycle = self.global_lifecycle.lock().await;
        let configs = super::config::load_global_mcp_config().unwrap_or_default();
        let registry = Arc::new(McpRegistry::from_non_session_configs_lazy(
            configs, None, None,
        ));
        spawn_non_session_schema_hydration_for_configs(
            registry.clone(),
            registry.pending_configs_snapshot(),
            true,
        );
        spawn_mcp_registry_warmup(registry.clone());
        let stale = {
            let mut slot = self.global_slot.write().await;
            std::mem::replace(&mut *slot, Some(registry.clone()))
        };
        if let Some(stale) = stale {
            if !Arc::ptr_eq(&stale, &registry) {
                stale.shutdown().await;
            }
        }
        tokio::spawn(async {
            let _ = super::schema_cache::refresh_global_session_mcp_schema().await;
        });
        registry
    }

    /// Shared pool for the current driver process.
    pub fn global() -> Arc<Self> {
        GLOBAL_MCP_POOL
            .get_or_init(|| Arc::new(Self::new()))
            .clone()
    }

    /// Stable handle used by runtimes and drivers for one project directory.
    pub fn handle(self: &Arc<Self>, project_dir: &Path) -> ProjectMcpHandle {
        ProjectMcpHandle {
            project_dir: project_key(project_dir),
            pool: Arc::clone(self),
        }
    }

    /// Get or lazily initialize the shared registry for `project_dir`.
    pub async fn registry(&self, project_dir: &Path) -> Arc<McpRegistry> {
        self.get_or_init(&project_key(project_dir)).await
    }

    /// Subscribe to registry generation changes for `project_dir`.
    pub async fn generation_rx(&self, project_dir: &Path) -> watch::Receiver<u64> {
        let project_dir = project_key(project_dir);
        self.get_or_init(&project_dir).await;
        let slots = self.slots.read().await;
        slots
            .get(&project_dir)
            .map(|slot| slot.generation.subscribe())
            .unwrap_or_else(|| watch::channel(0).1)
    }

    /// Incrementally reconcile one project registry against disk without tearing down
    /// unaffected healthy transports or clearing unrelated `by_identity` probe caches.
    pub async fn reconcile_project(
        &self,
        project_dir: &Path,
        invalidate_server: Option<&str>,
    ) -> Arc<McpRegistry> {
        self.reconcile_project_with_options(project_dir, invalidate_server, false)
            .await
    }

    pub async fn reconcile_project_with_options(
        &self,
        project_dir: &Path,
        invalidate_server: Option<&str>,
        retry_failed: bool,
    ) -> Arc<McpRegistry> {
        if let Some(name) = invalidate_server {
            super::schema_cache::invalidate_server_probe_cache(name).await;
        }
        let project_dir = project_key(project_dir);
        let existing = {
            let slots = self.slots.read().await;
            slots
                .get(&project_dir)
                .map(|slot| (slot.registry.clone(), slot.generation.clone()))
        };
        let registry = if let Some((registry, generation)) = existing {
            let _lifecycle = self.lifecycle.lock().await;
            let configs = super::config::load_mcp_config(&project_dir).unwrap_or_default();
            let (to_hydrate, changed_any) = registry
                .reconcile_non_session_configs_with_options(
                    configs,
                    Some(&project_dir),
                    retry_failed,
                )
                .await;
            if !to_hydrate.is_empty() {
                hydrate_cached_and_spawn_missing(registry.clone(), to_hydrate, false).await;
            }
            if changed_any {
                let next = (*generation.borrow()).saturating_add(1);
                generation.send_replace(next);
            }
            registry
        } else {
            self.get_or_init(&project_dir).await
        };
        super::schema_cache::reconcile_session_mcp_schema_nonblocking(&project_dir, retry_failed)
            .await;
        let keep_global = self.collect_retained_global_identities().await;
        super::GlobalMcpPool::global()
            .reconcile_from_disk_keeping(&keep_global)
            .await;
        registry
    }

    /// Incrementally reconcile `current`, every other cached project registry, and
    /// `global_slot` in place so a global toggle/edit never restarts unaffected healthy
    /// MCP servers or wipes their probe cache.
    pub async fn reconcile_all(
        &self,
        current: &Path,
        invalidate_server: Option<&str>,
    ) -> Arc<McpRegistry> {
        self.reconcile_all_with_options(current, invalidate_server, false)
            .await
    }

    pub async fn reconcile_all_with_options(
        &self,
        current: &Path,
        invalidate_server: Option<&str>,
        retry_failed: bool,
    ) -> Arc<McpRegistry> {
        if let Some(name) = invalidate_server {
            super::schema_cache::invalidate_server_probe_cache(name).await;
        }
        let current_key = project_key(current);
        let current_registry = {
            let existing = {
                let slots = self.slots.read().await;
                slots
                    .get(&current_key)
                    .map(|slot| (slot.registry.clone(), slot.generation.clone()))
            };
            if let Some((registry, generation)) = existing {
                let _lifecycle = self.lifecycle.lock().await;
                let configs = super::config::load_mcp_config(&current_key).unwrap_or_default();
                let (to_hydrate, changed_any) = registry
                    .reconcile_non_session_configs_with_options(
                        configs,
                        Some(&current_key),
                        retry_failed,
                    )
                    .await;
                if !to_hydrate.is_empty() {
                    hydrate_cached_and_spawn_missing(registry.clone(), to_hydrate, false).await;
                }
                if changed_any {
                    let next = (*generation.borrow()).saturating_add(1);
                    generation.send_replace(next);
                }
                registry
            } else {
                self.get_or_init(&current_key).await
            }
        };

        let others: Vec<(PathBuf, Arc<McpRegistry>, watch::Sender<u64>)> = {
            let slots = self.slots.read().await;
            slots
                .iter()
                .filter(|(key, _)| **key != current_key)
                .map(|(key, slot)| (key.clone(), slot.registry.clone(), slot.generation.clone()))
                .collect()
        };
        for (dir, registry, generation) in &others {
            let _lifecycle = self.lifecycle.lock().await;
            let configs = super::config::load_mcp_config(dir).unwrap_or_default();
            let (to_hydrate, changed_any) = registry
                .reconcile_non_session_configs_with_options(configs, Some(dir), retry_failed)
                .await;
            if !to_hydrate.is_empty() {
                hydrate_cached_and_spawn_missing(registry.clone(), to_hydrate, false).await;
            }
            if changed_any {
                let next = (*generation.borrow()).saturating_add(1);
                generation.send_replace(next);
            }
        }

        if let Some(global_reg) = self.global_slot.read().await.clone() {
            let _global_lifecycle = self.global_lifecycle.lock().await;
            let covered = self.collect_retained_global_identities_from_slots().await;
            let uncovered: Vec<_> = super::config::load_global_mcp_config()
                .unwrap_or_default()
                .into_iter()
                .filter(|cfg| cfg.scope != super::config::McpScope::Session)
                .filter(|cfg| covered.get(&cfg.name) != Some(&cfg.spawn_identity()))
                .collect();
            let (to_hydrate, _) = global_reg
                .reconcile_non_session_configs_with_options(uncovered, None, retry_failed)
                .await;
            if !to_hydrate.is_empty() {
                hydrate_cached_and_spawn_missing(global_reg, to_hydrate, false).await;
            }
        }

        super::schema_cache::reconcile_session_mcp_schema_nonblocking(&current_key, retry_failed)
            .await;
        for (dir, _, _) in &others {
            super::schema_cache::reconcile_session_mcp_schema_nonblocking(dir, retry_failed).await;
        }
        super::schema_cache::reconcile_global_session_mcp_schema_nonblocking().await;

        let keep_global = self.collect_retained_global_identities().await;
        super::GlobalMcpPool::global()
            .reconcile_from_disk_keeping(&keep_global)
            .await;
        current_registry
    }

    async fn collect_retained_global_identities_from_slots(&self) -> HashMap<String, String> {
        let mut out = HashMap::new();
        let slots = self.slots.read().await;
        for slot in slots.values() {
            for (name, id) in slot.registry.retained_global_identities() {
                out.entry(name).or_insert(id);
            }
        }
        out
    }

    async fn collect_retained_global_identities(&self) -> HashMap<String, String> {
        let mut out = self.collect_retained_global_identities_from_slots().await;
        if let Some(global_reg) = self.global_slot.read().await.clone() {
            for (name, id) in global_reg.retained_global_identities() {
                out.entry(name).or_insert(id);
            }
        }
        out
    }

    /// Tear down the current registry for `project_dir` and build a fresh one.
    pub async fn reload_full(&self, project_dir: &Path) -> Arc<McpRegistry> {
        super::GlobalMcpPool::global().reconcile_from_disk().await;
        let project_dir = project_key(project_dir);
        super::schema_cache::refresh_session_mcp_schema(&project_dir).await;
        let _lifecycle = self.lifecycle.lock().await;
        let configs = super::config::load_mcp_config(&project_dir).unwrap_or_default();
        let registry = Arc::new(McpRegistry::from_non_session_configs_lazy(
            configs,
            Some(&project_dir),
            None,
        ));
        spawn_non_session_schema_hydration_for_configs(
            registry.clone(),
            registry.pending_configs_snapshot(),
            true,
        );
        spawn_mcp_registry_warmup(registry.clone());
        let (stale, evicted) = {
            let mut slots = self.slots.write().await;
            let stale = slots.remove(&project_dir);
            let generation = generation_for_replacement(stale.as_ref());
            let evicted = evict_oldest_if_needed(&mut slots, &project_dir);
            slots.insert(
                project_dir,
                ProjectMcpSlot {
                    registry: registry.clone(),
                    generation,
                    last_used: Instant::now(),
                },
            );
            (stale, evicted)
        };
        shutdown_distinct(stale, &registry).await;
        shutdown_slot(evicted).await;
        registry
    }

    /// Replace the cached registry and shut down superseded instances.
    pub async fn replace(&self, project_dir: &Path, replacement: Arc<McpRegistry>) {
        let project_dir = project_key(project_dir);
        let _lifecycle = self.lifecycle.lock().await;
        spawn_mcp_registry_warmup(replacement.clone());
        let (stale, evicted) = {
            let mut slots = self.slots.write().await;
            let stale = slots.remove(&project_dir);
            let generation = generation_for_replacement(stale.as_ref());
            let evicted = evict_oldest_if_needed(&mut slots, &project_dir);
            slots.insert(
                project_dir,
                ProjectMcpSlot {
                    registry: replacement.clone(),
                    generation,
                    last_used: Instant::now(),
                },
            );
            (stale, evicted)
        };
        shutdown_distinct(stale, &replacement).await;
        shutdown_slot(evicted).await;
    }

    /// Read-through accessor for daemon status endpoints.
    pub async fn cached_registry(&self, project_dir: &Path) -> Option<Arc<McpRegistry>> {
        let project_dir = project_key(project_dir);
        let slots = self.slots.read().await;
        slots.get(&project_dir).map(|slot| slot.registry.clone())
    }

    /// Project keys currently holding a cached registry, in insertion-independent
    /// order (the map is unordered, so callers must not depend on order).
    pub async fn cached_project_dirs(&self) -> Vec<PathBuf> {
        self.slots.read().await.keys().cloned().collect()
    }

    /// Rebuild `current` from disk, then DROP every OTHER cached project registry,
    /// and return the fresh registry for `current`.
    ///
    /// A capability toggle or an explicit MCP reload is process-wide in intent:
    /// disabling a server at the GLOBAL scope must remove its tools from EVERY
    /// project, not only from the directory the caller happens to treat as
    /// "current". Keeping the other slots would leave their pre-toggle tool set on
    /// the wire until the process restarts.
    ///
    /// The other slots are EVICTED rather than eagerly rebuilt: rebuilding them
    /// would re-spawn every project's MCP servers (including slow `npx` handshakes)
    /// for projects nobody is looking at. A dropped slot rebuilds from the new
    /// on-disk config on its next lookup — same guarantee, no startup storm.
    ///
    /// `current` is always reloaded even when it is not cached yet, so the
    /// returned registry reflects the on-disk config.
    pub async fn reload_all(&self, current: &Path) -> Arc<McpRegistry> {
        let registry = self.reload_full(current).await;
        self.invalidate_others(current).await;
        registry
    }

    /// Shut down and forget every cached project registry except `keep`. The next
    /// lookup for an evicted project rebuilds it from disk.
    async fn invalidate_others(&self, keep: &Path) {
        let keep_key = project_key(keep);
        let stale: Vec<ProjectMcpSlot> = {
            let _lifecycle = self.lifecycle.lock().await;
            let mut slots = self.slots.write().await;
            let keys: Vec<PathBuf> = slots
                .keys()
                .filter(|key| **key != keep_key)
                .cloned()
                .collect();
            keys.into_iter()
                .filter_map(|key| slots.remove(&key))
                .collect()
        };
        for slot in stale {
            slot.registry.shutdown().await;
        }
    }

    async fn get_or_init(&self, project_dir: &Path) -> Arc<McpRegistry> {
        let _lifecycle = self.lifecycle.lock().await;
        {
            let mut slots = self.slots.write().await;
            if let Some(slot) = slots.get_mut(project_dir) {
                slot.last_used = Instant::now();
                return slot.registry.clone();
            }
        }

        let configs = super::config::load_mcp_config(project_dir).unwrap_or_default();
        let registry = Arc::new(McpRegistry::from_non_session_configs_lazy(
            configs,
            Some(project_dir),
            None,
        ));
        hydrate_cached_and_spawn_missing(
            registry.clone(),
            registry.pending_configs_snapshot(),
            false,
        )
        .await;
        spawn_mcp_registry_warmup(registry.clone());
        let (_session_snapshot, session_complete) =
            super::schema_cache::cached_session_mcp_schema_status(project_dir).await;
        if !session_complete {
            tokio::spawn({
                let project_dir = project_dir.to_path_buf();
                async move {
                    let _ = super::schema_cache::ensure_session_mcp_schema(&project_dir).await;
                }
            });
        }
        let evicted = {
            let mut slots = self.slots.write().await;
            let evicted = evict_oldest_if_needed(&mut slots, project_dir);
            slots.insert(
                project_dir.to_path_buf(),
                ProjectMcpSlot {
                    registry: registry.clone(),
                    generation: watch::Sender::new(1),
                    last_used: Instant::now(),
                },
            );
            evicted
        };
        shutdown_slot(evicted).await;
        registry
    }

    /// Park idle project/global-slot transports after `ttl` of `call_tool` inactivity.
    /// Keeps schema caches hydrated so the next `call_tool` lazily respawns.
    pub async fn reap_idle(&self, ttl: std::time::Duration) -> usize {
        if ttl.is_zero() {
            return 0;
        }
        let registries: Vec<Arc<McpRegistry>> = {
            let mut out = Vec::new();
            let slots = self.slots.read().await;
            for slot in slots.values() {
                out.push(slot.registry.clone());
            }
            drop(slots);
            if let Some(global) = self.global_slot.read().await.clone() {
                out.push(global);
            }
            out
        };
        let mut parked = 0usize;
        for registry in registries {
            if registry.park_if_idle(ttl).await {
                parked += 1;
            }
        }
        parked
    }

    /// Explicit owner shutdown for long-lived drivers. Draining the map first
    /// prevents a concurrent status lookup from retaining a supposedly cached
    /// registry while its process trees are being reaped.
    pub async fn shutdown_all(&self) {
        let _lifecycle = self.lifecycle.lock().await;
        let _global_lifecycle = self.global_lifecycle.lock().await;
        let stale: Vec<_> = {
            let mut slots = self.slots.write().await;
            slots.drain().map(|(_, slot)| slot).collect()
        };
        let global_stale = self.global_slot.write().await.take();
        for slot in stale {
            slot.registry.shutdown().await;
        }
        if let Some(global) = global_stale {
            global.shutdown().await;
        }
    }
}

/// Stable per-project reference into a [`ProjectMcpPool`].
#[derive(Clone)]
pub struct ProjectMcpHandle {
    project_dir: PathBuf,
    pool: Arc<ProjectMcpPool>,
}

impl ProjectMcpHandle {
    pub async fn registry(&self) -> Arc<McpRegistry> {
        self.pool.registry(&self.project_dir).await
    }

    pub async fn reload_full(&self) -> Arc<McpRegistry> {
        self.pool.reload_full(&self.project_dir).await
    }

    pub async fn generation_rx(&self) -> watch::Receiver<u64> {
        self.pool.generation_rx(&self.project_dir).await
    }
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

fn generation_for_replacement(stale: Option<&ProjectMcpSlot>) -> watch::Sender<u64> {
    if let Some(stale) = stale {
        let generation = stale.generation.clone();
        let next = (*generation.borrow()).saturating_add(1);
        generation.send_replace(next);
        generation
    } else {
        watch::Sender::new(1)
    }
}

fn evict_oldest_if_needed(
    slots: &mut HashMap<PathBuf, ProjectMcpSlot>,
    incoming: &Path,
) -> Option<ProjectMcpSlot> {
    if slots.contains_key(incoming) || slots.len() < MCP_CACHE_MAX {
        return None;
    }
    let oldest_key = slots
        .iter()
        .min_by_key(|(_, slot)| slot.last_used)
        .map(|(key, _)| key.clone())?;
    slots.remove(&oldest_key)
}

async fn shutdown_slot(slot: Option<ProjectMcpSlot>) {
    if let Some(slot) = slot {
        slot.registry.shutdown().await;
    }
}

async fn shutdown_distinct(stale: Option<ProjectMcpSlot>, current: &Arc<McpRegistry>) {
    if let Some(stale) = stale {
        if !Arc::ptr_eq(&stale.registry, current) {
            stale.registry.shutdown().await;
        }
    }
}

async fn hydrate_cached_and_spawn_missing(
    registry: Arc<McpRegistry>,
    configs: Vec<super::config::McpServerConfig>,
    force_refresh: bool,
) {
    if configs.is_empty() {
        registry.mark_initial_connections_done();
        return;
    }
    if force_refresh {
        spawn_non_session_schema_hydration_for_configs(registry, configs, true);
        return;
    }
    let (cached_snapshot, missing_configs) =
        super::schema_cache::split_cached_non_session_schema(configs).await;
    if !cached_snapshot.statuses.is_empty() {
        registry.hydrate_session_schema(&cached_snapshot).await;
    }
    if missing_configs.is_empty() {
        registry.mark_initial_connections_done();
    } else {
        spawn_non_session_schema_hydration_for_configs(registry, missing_configs, false);
    }
}

fn spawn_non_session_schema_hydration_for_configs(
    registry: Arc<McpRegistry>,
    configs: Vec<super::config::McpServerConfig>,
    force_refresh: bool,
) {
    if configs.is_empty() {
        registry.mark_initial_connections_done();
        return;
    }
    tokio::spawn(async move {
        let snapshot = tokio::select! {
            snapshot = async {
                if force_refresh {
                    super::schema_cache::refresh_non_session_mcp_schema(configs).await
                } else {
                    super::schema_cache::ensure_non_session_mcp_schema(configs).await
                }
            } => snapshot,
            _ = registry.wait_for_cancellation() => {
                registry.mark_initial_connections_done();
                return;
            }
        };
        registry.hydrate_session_schema(&snapshot).await;
        registry.mark_initial_connections_done();
    });
}

fn spawn_mcp_registry_warmup(registry: Arc<McpRegistry>) {
    tokio::spawn(async move {
        tokio::select! {
            _ = registry.wait_until_initial_connections_done() => {}
            _ = registry.wait_for_cancellation() => return,
        }
        let _statuses = registry.server_statuses().await;
        let _tools = registry.list_all_tools_cached().await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reload_full_replaces_the_cached_registry_for_one_project() {
        let pool = Arc::new(ProjectMcpPool::new());
        let project = tempfile::tempdir().unwrap();
        let first = pool.registry(project.path()).await;
        let second = pool.reload_full(project.path()).await;
        assert!(!Arc::ptr_eq(&first, &second));
        let cached = pool
            .cached_registry(project.path())
            .await
            .expect("project must stay cached");
        assert!(Arc::ptr_eq(&cached, &second));
    }

    #[tokio::test]
    async fn concurrent_cache_misses_share_exactly_one_registry() {
        let pool = Arc::new(ProjectMcpPool::new());
        let project = tempfile::tempdir().unwrap();
        let futures = (0..32).map(|_| pool.registry(project.path()));
        let registries = futures::future::join_all(futures).await;
        let first = &registries[0];
        assert!(registries
            .iter()
            .all(|registry| Arc::ptr_eq(first, registry)));
        assert_eq!(pool.slots.read().await.len(), 1);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn reload_all_rebuilds_current_and_evicts_others() {
        let pool = Arc::new(ProjectMcpPool::new());
        let first_project = tempfile::tempdir().unwrap();
        let second_project = tempfile::tempdir().unwrap();
        let first_before = pool.registry(first_project.path()).await;
        let second_before = pool.registry(second_project.path()).await;

        let current = pool.reload_all(first_project.path()).await;

        let first_after = pool
            .cached_registry(first_project.path())
            .await
            .expect("current project must stay cached");
        assert!(
            Arc::ptr_eq(&current, &first_after),
            "reload_all must return the current project's fresh registry"
        );
        assert!(
            !Arc::ptr_eq(&first_before, &first_after),
            "current project registry must be rebuilt"
        );
        assert!(
            pool.cached_registry(second_project.path()).await.is_none(),
            "other projects must be EVICTED so they rebuild from the new config"
        );

        let second_after = pool.registry(second_project.path()).await;
        assert!(
            !Arc::ptr_eq(&second_before, &second_after),
            "an evicted project must rebuild lazily on its next lookup"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn reload_all_registers_an_uncached_current_project() {
        let pool = Arc::new(ProjectMcpPool::new());
        let project = tempfile::tempdir().unwrap();

        let current = pool.reload_all(project.path()).await;

        let cached = pool
            .cached_registry(project.path())
            .await
            .expect("current project must be registered even when it was not cached");
        assert!(Arc::ptr_eq(&current, &cached));
    }

    #[tokio::test]
    async fn reload_notifies_existing_generation_subscribers() {
        let pool = Arc::new(ProjectMcpPool::new());
        let project = tempfile::tempdir().unwrap();
        let first = pool.registry(project.path()).await;
        let mut generation = pool.generation_rx(project.path()).await;
        let second = pool.reload_full(project.path()).await;
        generation.changed().await.unwrap();
        assert_eq!(*generation.borrow_and_update(), 2);
        assert!(!Arc::ptr_eq(&first, &second));
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn reload_global_replaces_cached_global_registry() {
        let pool = Arc::new(ProjectMcpPool::new());
        let first = pool.global_registry().await;
        let second = pool.reload_global().await;
        assert!(!Arc::ptr_eq(&first, &second));
        let after = pool.global_registry().await;
        assert!(Arc::ptr_eq(&second, &after));
    }

    #[tokio::test]
    async fn find_cached_server_snapshot_reuses_matching_project_slot_without_global_slot() {
        let pool = Arc::new(ProjectMcpPool::new());
        let project = tempfile::tempdir().unwrap();
        let cfg = super::super::config::McpServerConfig {
            name: "docs".to_string(),
            disabled: false,
            description: String::new(),
            config: super::super::config::McpTransportConfig::Stdio {
                command: "jeikcode-nonexistent-mcp-test-binary".to_string(),
                args: vec![],
                env: Default::default(),
                timeout_ms: Some(50),
            },
            source: super::super::config::McpConfigSource::User,
            trust: false,
            auto_approve: vec![],
            max_concurrent_calls: 1,
            scope: super::super::config::McpScope::Project,
        };
        let identity = cfg.spawn_identity();
        let reg = Arc::new(McpRegistry::new());
        let _ = reg.add_server(cfg).await;
        pool.replace(project.path(), reg).await;

        assert!(pool.global_slot.read().await.is_none());
        let hit = pool
            .find_cached_server_snapshot(Some(project.path()), "docs", &identity)
            .await;
        assert!(hit.is_some(), "matching project slot should be reused");
        assert!(
            pool.global_slot.read().await.is_none(),
            "reusing project slot must not create global_slot"
        );

        let miss = pool
            .find_cached_server_snapshot(Some(project.path()), "docs", "other-identity")
            .await;
        assert!(miss.is_none(), "mismatched identity must not reuse");
    }

    #[tokio::test]
    async fn reconcile_all_preserves_existing_registries_across_projects() {
        let pool = Arc::new(ProjectMcpPool::new());
        let first_project = tempfile::tempdir().unwrap();
        let second_project = tempfile::tempdir().unwrap();
        let first_before = pool.registry(first_project.path()).await;
        let second_before = pool.registry(second_project.path()).await;

        let current = pool.reconcile_all(first_project.path(), None).await;
        let second_after = pool
            .cached_registry(second_project.path())
            .await
            .expect("other project slot must stay cached");
        assert!(
            Arc::ptr_eq(&first_before, &current),
            "reconcile_all must update current registry in place"
        );
        assert!(
            Arc::ptr_eq(&second_before, &second_after),
            "reconcile_all must not evict or rebuild unrelated project registries"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn switching_workspace_hydrates_cached_non_session_status_synchronously() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        std::fs::write(
            home.path().join("mcp.json"),
            serde_json::json!({
                "mcpServers": {
                    "rea": {
                        "command": "jeikcode-nonexistent-rea-test-bin",
                        "scope": "global"
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        super::super::schema_cache::invalidate_global_session_mcp_schema().await;

        let cfg = super::super::config::load_global_mcp_config()
            .unwrap()
            .into_iter()
            .find(|c| c.name == "rea")
            .unwrap();
        super::super::schema_cache::seed_identity_probe_for_test(
            &cfg.name,
            &cfg.spawn_identity(),
            vec![super::super::client::McpToolInfo {
                server_name: "rea".into(),
                tool_name: "inspect".into(),
                description: "Inspect binary".into(),
                input_schema: serde_json::json!({"type":"object"}),
                read_only: true,
            }],
            super::super::types::ServerStatus::Connected,
        )
        .await;

        let pool = Arc::new(ProjectMcpPool::new());
        let reg = pool.registry(project.path()).await;
        // Very first status lookup on a cold project slot must already be Connected (no yellow flash).
        let statuses = reg.server_statuses().await;
        assert!(
            statuses.iter().any(|(name, s)| name == "rea"
                && matches!(s, super::super::types::ServerStatus::Connected)),
            "expected rea to be immediately Connected from by_identity cache, got {:?}",
            statuses
        );
        assert_eq!(reg.list_all_tools_cached().await.len(), 1);
        assert!(reg.initial_connections_complete());

        // Same guarantee for build_global_mcp_status's ensure_global_uncovered_registry path.
        let global_uncovered = pool.ensure_global_uncovered_registry(vec![cfg]).await;
        let global_statuses = global_uncovered.server_statuses().await;
        assert!(
            global_statuses.iter().any(|(name, s)| name == "rea"
                && matches!(s, super::super::types::ServerStatus::Connected)),
            "expected uncovered global registry to be immediately Connected, got {:?}",
            global_statuses
        );

        super::super::schema_cache::invalidate_global_session_mcp_schema().await;
    }
}
