//! The two-phase FULL assembly: `prepare` (async, does I/O: MCP background-start,
//! skill loading, session binding) → `assemble` (pure composition, no I/O).
//!
//! WHY two phases (pre-C1 design review, all four confirmed findings):
//! - **sync/async**: MCP connection is supplemental readiness and must not block a
//!   session transition. `prepare` starts it; an updatable MountedTools publishes
//!   discovered tools atomically for the next turn.
//! - **session_id 单一 owner**: the binding is allocated ONCE here and fanned out to
//!   the builder + every session hook — no driver hand-threading, no divergence.
//! - **状态句柄外露**: `CodingParts` keeps `Arc`s to the approval middleware (grant
//!   store) and hooks, so a RESPAWN (B2 model swap → `assemble` again on the SAME
//!   parts) preserves every allow-always grant and all hook state.
//! - **config 不膨胀**: capability inputs live in [`PrepareOptions`], not in
//!   [`CodingAgentConfig`].
//!
//! A `/mcp reload` rebuilds parts (`prepare` again — reconnect is the point) and
//! respawns; a model swap reuses the SAME parts with a new provider.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use jeikcode_capabilities::cc_hooks::{CCExternalHooks, HookConfig};
use jeikcode_capabilities::datalog::DatalogHook;
use jeikcode_capabilities::mcp::{self, McpRegistry};
use jeikcode_capabilities::memory::MemoryHook;

use jeikcode_capabilities::session::snapshot::SnapshotPersistenceStatus;
use jeikcode_capabilities::session::{
    DisplayAnchor, DisplayHook, PresentationEntry, PresentationFile, PresentationRole,
    SessionContextHook, SessionLease, SessionManager, SessionMeta, SnapshotHook,
    StatusReminderHook, StorageOwner, TranscriptHook,
};
use jeikcode_capabilities::skills::{
    register_skill_tools, runtime_skill_dirs, SkillCatalogHook, SkillRegistry,
};
use jeikcode_capabilities::tools::{
    register_coding_tools_with_vision_and_bash_state,
    register_coding_tools_with_vision_bash_and_window, ApprovalMiddleware, ArtifactMiddleware,
    ArtifactStore, BashRuntimeState, BashWorkspaceGate, ReadFileTool, RepairToolArgsMiddleware,
    SensitivePathGate, WebFetchTool, WebSearchTool, WriteApprovalGate,
};
use jeikcode_kernel::agent::Agent;
use jeikcode_kernel::checkpoint::CompactionCheckpoint;
use jeikcode_kernel::hook::LifecycleHooks;
use jeikcode_kernel::message::{Message, Role, SessionSnapshot};
use jeikcode_kernel::middleware::ToolMiddleware;
use jeikcode_kernel::provider::LlmProvider;
use jeikcode_kernel::tool::{MountedTools, MountedToolsPublisher, ToolRegistry};
use jeikcode_review::SharedReviewProvider;

use crate::config::CodingAgentConfig;
use crate::execution_policy::TurnExecutionPolicy;
use crate::mcp_instructions::McpInstructionsHook;
#[cfg(test)]
use crate::persona::coding_persona;
use crate::plugin_hooks::PluginHookSource;
use crate::rate_limit::RateLimitWindowSource;

/// How `prepare` binds the agent to on-disk session persistence.
#[derive(Clone, Debug, Default)]
pub enum SessionMode {
    /// Allocate a fresh session id (uuid v4). Catalog write is deferred until the
    /// first real user Submit when started via CodingRuntime (staged fresh).
    #[default]
    Fresh,
    /// Same as [`Fresh`] but reuse a pre-assigned id (WebUI/TUI `/new` draft).
    /// Staged until first Submit — no empty catalog row.
    Draft { id: String },
    /// Resume the given session id from its complete native aggregate. `prepare`
    /// errors unless metadata, snapshot, and presentation are all present and the
    /// metadata owner is `Native`; compatibility callers must import first.
    Resume(String),
    /// Bind an externally-loaded snapshot after proving it exactly matches the
    /// complete native aggregate. Compatibility drivers must import first; this
    /// variant cannot create or repair persistent session state.
    ExternalSnapshot {
        id: String,
        snapshot: SessionSnapshot,
    },
    /// No persistence (CI / one-shot / review-style runs).
    Disabled,
}

/// Capability inputs for [`prepare`] — what to wire beyond the always-on core
/// (fs/bash tools + codeintel). Defaults = the full production-parity agent.
#[derive(Clone)]
pub struct PrepareOptions {
    pub session: SessionMode,
    /// Skill dirs in LOW→HIGH priority order; `None` = the standard home+project
    /// precedence ([`standard_skill_dirs`]).
    pub skill_dirs: Option<Vec<PathBuf>>,
    /// Plugin-contributed skill directories, each paired with its namespace
    /// (the plugin manifest's `name`). Loaded AFTER `skill_dirs` so plugin
    /// skills are registered as `<namespace>:<skill-name>` — same convention
    /// the slash menu uses. Empty = no plugin skills. The registry remains
    /// source-neutral; the driver discovers installed-plugin directories and
    /// feeds them in.
    pub plugin_skill_dirs: Vec<(PathBuf, String)>,
    /// Optional shared MCP registry instance. If provided, this registry is reused
    /// instead of spawning new background MCP client processes.
    pub shared_mcp_registry: Option<Arc<McpRegistry>>,
    /// Connect MCP servers from `<working_dir>/.mcp.json` (+ global config).
    pub mcp: bool,
    /// Inject `memory.md` (global + project) at session start. KEEP THIS CONSISTENT
    /// across resumes of one session: the injected block is persisted in the
    /// snapshot, and only a registered MemoryHook reconciles/removes it on resume —
    /// resuming a memory-bearing session with `memory: false` leaves the stale
    /// block frozen in the prefix.
    pub memory: bool,
    /// Mount `web_fetch` / `web_search`.
    pub web: bool,
    /// Mount the `code_review` sub-agent tool (lets the agent review the current changes
    /// in-session via the review specialization). Reuses the host provider (set at
    /// assemble), so it works on a signing gateway. `false` ⇒ not mounted.
    pub review: bool,
    /// Mount the structured `request_user_input` tool. Drivers without a typed
    /// request/response protocol must set this false instead of advertising a tool
    /// they can only fail with `Null`.
    pub request_user_input: bool,
    /// Provider-specific quota source supplied by the host. `None` keeps 429 handling generic.
    pub rate_limit_source: Option<Arc<dyn RateLimitWindowSource>>,
    /// Daemon 宿主机按 `session_id` 长期托管的可复用后台任务注册表。
    pub reuse_bash_runtime: Option<Arc<BashRuntimeState>>,
    /// Daemon 进程级启动标识，用于写入 `.tasks.json` 并在重启后按 `boot_id != current` 对账。
    pub daemon_boot_id: Option<String>,
}

impl std::fmt::Debug for PrepareOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrepareOptions")
            .field("session", &self.session)
            .field("skill_dirs", &self.skill_dirs)
            .field("plugin_skill_dirs", &self.plugin_skill_dirs)
            .field("shared_mcp_registry", &self.shared_mcp_registry.is_some())
            .field("mcp", &self.mcp)
            .field("memory", &self.memory)
            .field("web", &self.web)
            .field("review", &self.review)
            .field("request_user_input", &self.request_user_input)
            .field("rate_limit_source", &self.rate_limit_source.is_some())
            .field("reuse_bash_runtime", &self.reuse_bash_runtime.is_some())
            .field("daemon_boot_id", &self.daemon_boot_id)
            .finish()
    }
}

impl Default for PrepareOptions {
    fn default() -> Self {
        Self {
            session: SessionMode::Fresh,
            skill_dirs: None,
            plugin_skill_dirs: Vec::new(),
            shared_mcp_registry: None,
            mcp: true,
            memory: true,
            web: true,
            review: false,
            request_user_input: true,
            rate_limit_source: None,
            reuse_bash_runtime: None,
            daemon_boot_id: None,
        }
    }
}

/// The session identity + persistence wiring, allocated ONCE by [`prepare`] —
/// the single owner the design review asked for.
pub struct SessionBinding {
    pub id: String,
    pub manager: Arc<SessionManager>,
    /// Active-runtime ownership. Clones share the same OS lock and release it
    /// only when the last runtime generation drops.
    pub(crate) lease: SessionLease,
    /// Canonical snapshot on resume/external binding; `None` on fresh.
    pub resume: Option<SessionSnapshot>,
    /// Accepted user input recovered from an interrupted turn. It is replayed
    /// through the normal runtime submit path after an agent becomes available.
    pub(crate) pending_resume_prompt: Option<Message>,
    /// Fresh metadata prepared in memory but not yet catalog-visible. CodingRuntime
    /// publishes it only after the complete candidate graph has assembled.
    staged_fresh: Option<SessionMeta>,
}

struct McpWorkGuard {
    registry: Option<Arc<McpRegistry>>,
    owns_registry: bool,
    _session_lease: Option<jeikcode_capabilities::mcp::SessionMcpLease>,
    publication_enabled: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for McpWorkGuard {
    fn drop(&mut self) {
        self.publication_enabled
            .store(false, std::sync::atomic::Ordering::Release);
        if self.owns_registry {
            if let Some(registry) = &self.registry {
                registry.cancel_pending_work();
            }
        }
    }
}

/// Everything `assemble` composes — and everything a respawn must REUSE so state
/// survives (approval grants, hook state, session identity).
pub struct CodingParts {
    registry: ToolRegistry,
    tool_names: Vec<String>,
    /// Bash registry/alerts/keyword state owned by this runtime capability graph.
    /// Reprepare within the same CodingRuntime must reuse this exact Arc so detached
    /// background jobs remain visible to control tools and StatusReminder.
    pub(crate) bash_runtime: Arc<BashRuntimeState>,
    /// 后台任务生命周期协调器（与 `bash_runtime` 绑定，并在同会话重建间复用）。
    pub(crate) task_coordinator: Arc<jeikcode_kernel::task_coordinator::TaskCoordinator>,
    /// Capability-graph decision made at prepare time. Like request-user-input,
    /// changing the master switch requires a capability reprepare; provider-only
    /// reassembly must not advertise a tool absent from the mounted catalog.
    todo_enabled: bool,
    request_user_input_enabled: bool,
    mcp_tool_names: Arc<std::sync::RwLock<Vec<String>>>,
    mounted_tools: Option<MountedTools>,
    mounted_tools_publisher: Option<MountedToolsPublisher>,
    mcp_publish_lock: Arc<tokio::sync::Mutex<()>>,
    mcp_publication_enabled: Arc<std::sync::atomic::AtomicBool>,
    /// True only after the publisher has reconciled every initial connection into
    /// the mounted kernel catalog. This is distinct from transport readiness.
    mcp_catalog_ready: tokio::sync::watch::Sender<bool>,
    _mcp_work_guard: McpWorkGuard,
    /// The approval gate, handle EXPOSED: respawning on the same parts keeps every
    /// allow-always grant (the in_memory-buried-in-the-assembly bug from the review).
    pub approval: Arc<ApprovalMiddleware>,
    /// Lifecycle hooks in the CANONICAL ORDER (see [`assemble`]).
    hooks: Vec<Arc<dyn LifecycleHooks>>,
    /// The same session snapshot writer used by `SnapshotHook`, exposed through
    /// the kernel's manual-compaction checkpoint seam.
    compaction_checkpoint: Option<Arc<dyn CompactionCheckpoint>>,
    /// Concrete handle retained so provider-only reassembly can update the
    /// per-turn cost attribution without rebuilding session-owned hooks.
    snapshot_hook: Option<Arc<SnapshotHook>>,
    snapshot_persistence_status: Option<SnapshotPersistenceStatus>,
    /// 统一会话追踪与工具指标落盘钩子；在 `/model` 热切换重装时保留并同步更新模型归属。
    trace_hook: Option<Arc<jeikcode_capabilities::session::SessionTraceHook>>,
    pub session: Option<SessionBinding>,
    /// Runtime-owned resume for sessionless drivers during an in-process reassembly.
    /// Persistent sessions reload their canonical snapshot through `SessionBinding` instead.
    runtime_resume: Option<SessionSnapshot>,
    /// Connected MCP servers (None when `opts.mcp` was false or no config exists).
    pub mcp_registry: Option<Arc<McpRegistry>>,
    /// Per-session isolated registry. Its lease lives in `_mcp_work_guard`.
    /// Transports stay with the session until delete; schema comes from the
    /// shared probe cache so tools are mounted before the first spawn.
    session_mcp_registry: Option<Arc<McpRegistry>>,
    /// The agent's tool working dir as a LIVE handle (kernel Seam 1b): the driver
    /// mutates it to implement `/cd` — tools resolve against the new dir from the
    /// next call. Session/memory/recall stay anchored to the PREPARE-time project
    /// root by design (the per-project stores don't follow a mid-session cd).
    pub shared_cwd: std::sync::Arc<std::sync::RwLock<std::path::PathBuf>>,
    /// Plan-mode toggle (read-only exploration). The runtime flips it on `SetMode`;
    /// the [`PlanModeGate`](crate::PlanModeGate) middleware reads it to
    /// block mutating tools. Shared (not rebuilt) so a respawn preserves the mode.
    pub plan_mode: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Runtime auto-approve (bypass) flag. `SetMode(Auto)` sets it; the runtime
    /// approval seam auto-allows while set. Mirrors `plan_mode`.
    pub bypass_mode: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Auto-accept-edits flag. `SetMode(AcceptEdits)` sets it; the
    /// [`WriteApprovalGate`](crate::tools) reads it to auto-approve NON-sensitive
    /// file edits without a prompt (bash + sensitive paths still prompt). Unlike
    /// `bypass_mode` this is enforced in middleware, mirroring `plan_mode`. Shared
    /// (not rebuilt) so a respawn preserves the mode.
    pub accept_edits: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Current real-user turn's explicit execution restriction. The same instance is
    /// a lifecycle hook and a pre-approval Bash middleware.
    pub(crate) turn_execution_policy: Arc<TurnExecutionPolicy>,
    /// First-query `code_explore` tail + per-session wander meter. Lifecycle hook
    /// (opening tail) and tool middleware (grep/glob/read_file result tail). Shared
    /// so a `/model` respawn keeps the same session counter.
    pub(crate) code_tools_first: Arc<crate::code_tools_first::CodeToolsFirstHook>,
    /// Session grant store for mutating MCP tools the user approved "always" while in
    /// PLAN mode. Owned here (not rebuilt in [`assemble`]) so a respawn / model-swap
    /// preserves the grants — the same reason the mode flags above are shared.
    pub mcp_plan_grants: std::sync::Arc<dyn jeikcode_capabilities::tools::PermissionStore>,
    pub write_approval_grants: std::sync::Arc<dyn jeikcode_capabilities::tools::PermissionStore>,
    pub bash_workspace_grants: std::sync::Arc<dyn jeikcode_capabilities::tools::PermissionStore>,
    pub sensitive_path_grants: std::sync::Arc<dyn jeikcode_capabilities::tools::PermissionStore>,
    /// Provider slot for the `code_review` sub-agent tool, FILLED by [`assemble`] (the tool
    /// is built in `prepare` before the provider exists). Shared so a respawn/model-swap
    /// updates the reviewer's provider too. `None` when `opts.review` was false.
    pub review_provider: Option<SharedReviewProvider>,
    /// Host-provider fallback slot for the `task` subagent tool, filled by [`assemble`].
    /// Configured fast/capable tiers are resolved through the runtime-owned cells on
    /// [`CodingAgentConfig`].
    /// `None` when the `JEIKCODE_SUBAGENT` env gate is off.
    pub subagent_provider: Option<SharedReviewProvider>,
    /// 热切换兼容：与运行中 `ReadFileTool` 共享的实时视觉能力标记。
    pub(crate) supports_vision: Arc<std::sync::atomic::AtomicBool>,
    /// 热切换兼容：与 `ReadFileTool` / `GrepTool` / `ArtifactMiddleware` 共享的模型上下文窗口。
    pub(crate) context_window: Arc<std::sync::atomic::AtomicU32>,
    /// Hot-swap slot for the PRIMARY provider. Reused across `assemble`/respawn so
    /// the runtime can queue a provider change for the next kernel round without
    /// stopping the in-flight turn (`runtime model switch` setting).
    pub(crate) primary_provider_swap: Option<Arc<crate::provider_swap::SwappableProvider>>,
    /// 脱环摘要调用的动态计费归属包装器（随热切换模型 `on_applied` 同步刷新模型归属）。
    pub(crate) summary_usage_provider:
        Option<Arc<jeikcode_capabilities::session::UsageRecordingProvider>>,
    /// 当前会话的「上下文与压缩」6 项配置热更新共享句柄（与内核和策略共享）。
    pub(crate) shared_compaction_config: jeikcode_kernel::message::SharedCompactionConfig,
    /// 当前已装配的 `OverflowCompaction` 实例，供运行期切策略/切模型/盘外改历史同步清理在飞任务。
    pub(crate) compaction_strategy:
        Option<Arc<jeikcode_capabilities::compaction::OverflowCompaction>>,
    /// User/project CC external hooks (`$JEIKCODE_HOME/hooks.json` + `<root>/.hooks.json`).
    /// ONE instance is registered as BOTH a [`LifecycleHooks`] (already pushed into `hooks`)
    /// and a [`ToolMiddleware`](jeikcode_kernel::middleware::ToolMiddleware) (registered by
    /// [`assemble`], before approval). `None` when no hooks are configured — the common path
    /// adds zero overhead (no registration at all).
    pub cc_external_hooks: Option<Arc<CCExternalHooks>>,
    rate_limit_source: Option<Arc<dyn RateLimitWindowSource>>,
}

/// Phase 1 — gather + connect everything the agent needs (async: MCP connect,
/// snapshot load, skill-dir scans). Errors only on a broken EXPLICIT persistent
/// session request whose native aggregate is invalid; everything optional degrades
/// gracefully (no `.mcp.json` → no MCP tools; empty skill dirs → none).
pub async fn prepare(cfg: &CodingAgentConfig, opts: PrepareOptions) -> io::Result<CodingParts> {
    prepare_with_plugin_hooks(cfg, opts, Vec::new()).await
}

/// Like [`prepare`], plus `plugin_cc_hooks` — CC hooks contributed INLINE by installed
/// plugins, which the DRIVER resolves through `jeikcode-capabilities::plugin` and
/// threads in here. They are merged with the
/// user/project `hooks.json` into the one [`CCExternalHooks`] runner. Drivers without a
/// plugin system (or with none installed) pass an empty vec and get the same result as
/// [`prepare`].
pub async fn prepare_with_plugin_hooks(
    cfg: &CodingAgentConfig,
    opts: PrepareOptions,
    plugin_cc_hooks: Vec<HookConfig>,
) -> io::Result<CodingParts> {
    prepare_with_plugin_hooks_reusing_lease(cfg, opts, plugin_cc_hooks, None, false, None).await
}

async fn prepare_with_plugin_hooks_reusing_lease(
    cfg: &CodingAgentConfig,
    opts: PrepareOptions,
    plugin_cc_hooks: Vec<HookConfig>,
    reuse_lease: Option<SessionLease>,
    stage_fresh: bool,
    reuse_bash_runtime: Option<Arc<BashRuntimeState>>,
) -> io::Result<CodingParts> {
    let mut registry = ToolRegistry::new();
    let mut names: Vec<String> = Vec::new();
    let turn_execution_policy = Arc::new(TurnExecutionPolicy::new());
    let shared_compaction_config = cfg
        .shared_compaction_config
        .clone()
        .unwrap_or_else(|| Arc::new(std::sync::RwLock::new(cfg.compaction_config.normalized())));
    // 每个 CodingRuntime 独占一个 BashRuntimeState：只有同一 runtime 的能力重载
    // （Reprepare / 同会话 reconfigure）才复用旧状态，以便后台任务与关键词继续可见。
    // 绝不能回退到进程级 `legacy_bash_runtime_state()`——那会让同进程内多个会话共享
    // 一个任务注册表，导致 A 会话 Stop/被回收时误杀 B 会话正在执行的前台 run_command。
    let bash_runtime = reuse_bash_runtime
        .or_else(|| opts.reuse_bash_runtime.clone())
        .unwrap_or_else(|| Arc::new(BashRuntimeState::new()));
    let task_coordinator = bash_runtime.coordinator().unwrap_or_else(|| {
        let coord = Arc::new(jeikcode_kernel::task_coordinator::TaskCoordinator::new());
        bash_runtime.attach_coordinator(Arc::clone(&coord));
        coord
    });
    let context_window = Arc::new(std::sync::atomic::AtomicU32::new(cfg.context_window));

    // Always-on core: neutral fs/bash toolset + codeintel. Vision gating: a VL model
    // (e.g. Qwen3-VL) makes read_file hand image files to the model as pictures. Uses the
    // SAME flag as the user-paste path (`cfg.supports_vision`) so one
    // model can't accept a pasted image yet refuse a read_file image. NOTE: this is the
    // PREPARE-time flag; `assemble` re-registers read_file on every model swap (see there)
    // so a `/model` change to/from a VL model can't leave it stale.
    register_coding_tools_with_vision_bash_and_window(
        &mut registry,
        cfg.supports_vision,
        Arc::clone(&bash_runtime),
        Some(Arc::clone(&context_window)),
    );
    let todo_enabled = crate::persona::todo_switch_enabled_for(cfg.todo.enabled);
    let todo_live = if todo_enabled {
        Some(jeikcode_capabilities::tools::bind_todowrite(&mut registry))
    } else {
        None
    };
    names.extend(
        jeikcode_capabilities::tools::coding_tool_names()
            .iter()
            .map(|s| s.to_string()),
    );
    let request_user_input_enabled =
        opts.request_user_input && crate::persona::request_user_input_switch_enabled();
    if !todo_enabled {
        names.retain(|name| name != jeikcode_capabilities::tools::TODO_TOOL_NAME);
    }
    if !request_user_input_enabled {
        names.retain(|name| name != "request_user_input");
    }
    let codeintel_mode = jeikcode_capabilities::codeintel::CodeIntelMode::from_env_or_config(
        std::env::var("JEIKCODE_CODEINTEL_MODE").ok().as_deref(),
        None,
    );
    jeikcode_capabilities::codeintel::register_codeintel_tools_with_mode(
        &mut registry,
        &codeintel_mode,
    );
    names.extend(
        jeikcode_capabilities::codeintel::codeintel_tool_names()
            .iter()
            .map(|s| s.to_string()),
    );
    if opts.web && !jeikcode_config::config::offline::is_offline_active() {
        registry.register(Arc::new(WebFetchTool));
        // web_search backend: explicit config wins; else the `JEIKCODE_WEB_SEARCH_PROVIDER`
        // env knob; else Exa. `with_provider` maps unknown values to Exa, the safe default.
        let provider = cfg
            .web_search_provider
            .clone()
            .or_else(|| std::env::var("JEIKCODE_WEB_SEARCH_PROVIDER").ok())
            .filter(|p| !p.trim().is_empty());
        let web_search = match provider {
            Some(p) => WebSearchTool::with_provider(&p),
            None => WebSearchTool::new(),
        };
        registry.register(Arc::new(web_search));
        names.push("web_fetch".into());
        names.push("web_search".into());
    }

    // Review-as-capability: code_review tool mounting removed per requirement.
    let review_provider: Option<SharedReviewProvider> = None;

    // `task` subagent tool (opt-in with JEIKCODE_SUBAGENT=1; default unmounted).
    // Configured fast/capable tiers use runtime-owned provider cells; missing/same-as-host
    // tiers reuse the host slot. Child tools: read-only `explore` vs edit-capable `worker`.
    let subagent_parent_session: Arc<std::sync::OnceLock<(Arc<SessionManager>, String)>> =
        Arc::new(std::sync::OnceLock::new());
    let subagent_provider: Option<SharedReviewProvider> =
        if subagent_enabled_from_env(std::env::var("JEIKCODE_SUBAGENT").ok().as_deref()) {
            use jeikcode_capabilities::tools::TaskTool;

            let slot: SharedReviewProvider = Arc::new(std::sync::RwLock::new(None));

            // Child subagent tool registry (mount a subset per type).
            let mut child_reg = jeikcode_kernel::tool::ToolRegistry::new();
            register_coding_tools_with_vision_and_bash_state(
                &mut child_reg,
                false,
                Arc::new(BashRuntimeState::child_isolated()),
            );
            jeikcode_capabilities::codeintel::register_codeintel_tools_with_mode(
                &mut child_reg,
                &codeintel_mode,
            );
            let child_reg = Arc::new(child_reg);

            let explore_names: Vec<String> = ["read", "code_explore", "grep", "glob"]
                .iter()
                .map(|s| s.to_string())
                .collect();
            let worker_names: Vec<String> = [
                "read",
                "code_explore",
                "edit",
                "write",
                "run_command",
                "grep",
                "glob",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();

            let reg_e = child_reg.clone();
            let reg_w = child_reg.clone();
            let make_explore_tools = move || {
                let refs: Vec<&str> = explore_names.iter().map(|s| s.as_str()).collect();
                reg_e.mount(&refs)
            };
            let make_worker_tools = move || {
                let refs: Vec<&str> = worker_names.iter().map(|s| s.as_str()).collect();
                reg_w.mount(&refs)
            };

            // Prefer a runtime-injected tier provider, else fall back to the host-provider
            // slot (filled at assemble — the single-model / same-as-host collapse path). The
            // tier provider is a SHARED, swap-aware cell ([`TierProvider`]): it builds lazily on
            // first `task` use (startup never pays the reqwest-client cost) and its cache is
            // reset by the runtime on a `/model` swap, so routing re-resolves without a respawn.
            let fast_cell = cfg.subagent_fast_provider.clone();
            let cap_cell = cfg.subagent_capable_provider.clone();
            let slot_fast = slot.clone();
            let slot_cap = slot.clone();
            let make_fast = move || {
                fast_cell.as_ref().and_then(|c| c.get()).unwrap_or_else(|| {
                    slot_fast
                        .read()
                        .ok()
                        .and_then(|g| g.clone())
                        .expect("subagent provider slot filled at assemble before any turn")
                })
            };
            let make_capable = move || {
                cap_cell.as_ref().and_then(|c| c.get()).unwrap_or_else(|| {
                    slot_cap
                        .read()
                        .ok()
                        .and_then(|g| g.clone())
                        .expect("subagent provider slot filled at assemble before any turn")
                })
            };

            // `[subagent]` live knobs. `timeout_secs` remains parse-only compatibility:
            // a productive child is never cancelled for total wall-clock age.
            let subagent_cfg = cfg
                .subagent_config
                .as_ref()
                .map(|c| c.subagent.clone())
                .unwrap_or_default();
            let (max_concurrent, max_rounds) = subagent_runtime_knobs(
                &subagent_cfg,
                std::env::var("JEIKCODE_SUBAGENT_MAX_ROUNDS")
                    .ok()
                    .as_deref(),
            );
            registry.register(Arc::new(
                TaskTool::new(
                    make_fast,
                    make_capable,
                    make_explore_tools,
                    make_worker_tools,
                )
                .with_max_concurrent(max_concurrent)
                .with_max_rounds(max_rounds)
                .with_tool_loop_policy(cfg.tool_loop_policy)
                .with_worker_middleware(turn_execution_policy.clone())
                .with_worker_middleware(Arc::new(
                    jeikcode_capabilities::tools::ToolImagePipelineMiddleware::new(Arc::clone(
                        &shared_compaction_config,
                    )),
                ))
                .with_parent_session_slot(subagent_parent_session.clone()),
            ));
            names.push("task".to_string());
            Some(slot)
        } else {
            None
        };

    // Skills: standard home+project precedence unless the caller supplied dirs.
    let skill_dirs = opts.skill_dirs.clone().unwrap_or_else(|| {
        // Effective user's home (shared rule) — see jeikcode_config::util::real_home_dir.
        let home = jeikcode_config::util::real_home_dir().unwrap_or_else(|| PathBuf::from("."));
        runtime_skill_dirs(&home, &cfg.working_dir)
    });
    // Plugin-contributed skills: each (dir, namespace) pair registered as
    // `<namespace>:<skill-name>`, matching the slash-menu's core registry
    // convention. Empty when the driver saw no installed plugins (the L1
    // capabilities crate cannot reach the core plugin loader by design).
    let mut skills = SkillRegistry::load(&skill_dirs);
    for (dir, ns) in &opts.plugin_skill_dirs {
        skills.load_dir(dir, Some(ns));
    }
    // Honor the persisted GLOBAL/PROJECT skill disable state: a disabled skill is
    // dropped from BOTH the prompt catalog and `use_skill`. A capability reload
    // re-runs `prepare`, so a fresh disable/enable lands in the very next prompt.
    skills.retain_enabled(&jeikcode_capabilities::skills::controls::load_disabled(
        &cfg.working_dir,
    ));
    let skills = Arc::new(skills);
    // Render the catalog BEFORE the registry is moved into the tools; injected as a
    // leading system message by SkillCatalogHook below (without it the model never
    // learns which skills exist — only the use_skill tool was mounted).
    let skill_catalog = skills.render_catalog();
    register_skill_tools(&mut registry, skills);
    names.extend(
        jeikcode_capabilities::skills::skill_tool_names()
            .iter()
            .map(|s| s.to_string()),
    );

    // MCP readiness is supplemental: start connections now, but never await them on
    // the session candidate path. `mount()` publishes each connected server's tools
    // atomically for the next turn, then publishes once more when the initial pass
    // reaches its bounded terminal state.
    let (mcp_registry, owns_mcp_registry) = if !opts.mcp {
        (None, false)
    } else if let Some(shared) = opts.shared_mcp_registry.clone() {
        (Some(shared), false)
    } else {
        let registry = jeikcode_capabilities::mcp::ProjectMcpPool::global()
            .registry(&cfg.working_dir)
            .await;
        (Some(registry), false)
    };
    let mcp_tool_names = Arc::new(std::sync::RwLock::new(Vec::new()));

    // Session binding: the id's single owner.
    let session = match &opts.session {
        SessionMode::Disabled => None,
        SessionMode::Fresh => {
            let id = uuid::Uuid::new_v4().to_string();
            let manager = Arc::new(SessionManager::for_project(&cfg.working_dir));
            let lease = session_lease(&manager, &id, reuse_lease.as_ref())?;
            let now = jeikcode_capabilities::session::now_ms();
            let mut meta = SessionMeta::new(&id, cfg.working_dir.to_string_lossy().as_ref(), now);
            meta.owner = StorageOwner::Native;
            // OpenAI / Anthropic / compat `user` (or user_title): pin as
            // user_renamed so first-prompt seed and AI naming never overwrite.
            apply_pinned_session_display_name(&mut meta, cfg.session_display_name.as_deref());
            if !stage_fresh {
                manager
                    .commit_native_import(
                        &lease,
                        Some(&SessionSnapshot::new(Vec::new())),
                        Some(&PresentationFile::default()),
                        &meta,
                    )
                    .map_err(io::Error::from)?;
            }
            Some(SessionBinding {
                id,
                manager,
                lease,
                resume: None,
                pending_resume_prompt: None,
                staged_fresh: stage_fresh.then_some(meta),
            })
        }
        SessionMode::Draft { id } => {
            let manager = Arc::new(SessionManager::for_project(&cfg.working_dir));
            let lease = session_lease(&manager, id, reuse_lease.as_ref())?;
            let now = jeikcode_capabilities::session::now_ms();
            let mut meta = SessionMeta::new(id, cfg.working_dir.to_string_lossy().as_ref(), now);
            meta.owner = StorageOwner::Native;
            apply_pinned_session_display_name(&mut meta, cfg.session_display_name.as_deref());
            // Drafts are always staged — never catalog-visible until first Submit.
            Some(SessionBinding {
                id: id.clone(),
                manager,
                lease,
                resume: None,
                pending_resume_prompt: None,
                staged_fresh: Some(meta),
            })
        }
        SessionMode::Resume(id) => {
            let manager = Arc::new(SessionManager::for_project(&cfg.working_dir));
            let lease = session_lease(&manager, id, reuse_lease.as_ref())?;
            // Resume is a native-only boundary. Legacy/unconfirmed data must first
            // converge through a driver importer; accepting a lone snapshot here
            // would bypass ownership and manufacture an incomplete native session.
            let (loaded, pending_resume_prompt) = manager
                .load_native_session_for_resume(&lease)
                .map_err(io::Error::from)?;
            // A version-mismatched snapshot must FAIL here, not fall through to the
            // kernel's empty-start seam — that would silently fresh-start under the
            // SAME session id and corrupt on-disk state.
            check_snapshot_version(&loaded.snapshot)?;
            Some(SessionBinding {
                id: id.clone(),
                manager,
                lease,
                resume: Some(loaded.snapshot),
                pending_resume_prompt,
                staged_fresh: None,
            })
        }
        SessionMode::ExternalSnapshot { id, snapshot } => {
            check_snapshot_version(snapshot)?;
            let manager = Arc::new(SessionManager::for_project(&cfg.working_dir));
            let lease = session_lease(&manager, id, reuse_lease.as_ref())?;
            let loaded = manager.load_native_session(id).map_err(io::Error::from)?;
            check_snapshot_version(&loaded.snapshot)?;
            if loaded.snapshot != *snapshot {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "external snapshot for session {id:?} does not match the canonical native snapshot"
                    ),
                ));
            }
            Some(SessionBinding {
                id: id.clone(),
                manager,
                lease,
                resume: Some(loaded.snapshot),
                pending_resume_prompt: None,
                staged_fresh: None,
            })
        }
    };

    if let Some(b) = &session {
        let _ = subagent_parent_session.set((b.manager.clone(), b.id.clone()));
        // 绑定会话 ID 到当前运行时，确保所有后台任务归属当前会话且不串台。
        bash_runtime.bind_session(b.id.as_str());
        if let Ok(ledger_path) = b.manager.tasks_ledger_path(&b.id) {
            let boot_id = opts
                .daemon_boot_id
                .clone()
                .unwrap_or_else(|| format!("pid-{}", std::process::id()));
            bash_runtime.attach_task_ledger(ledger_path, boot_id);
        }
    }

    let session_mcp_lease = if opts.mcp {
        if let Some(binding) = &session {
            Some(
                jeikcode_capabilities::mcp::SessionMcpPool::global()
                    .acquire(&cfg.working_dir, &binding.id)
                    .await,
            )
        } else {
            None
        }
    } else {
        None
    };
    let session_mcp_registry = session_mcp_lease
        .as_ref()
        .map(jeikcode_capabilities::mcp::SessionMcpLease::registry);

    // Hooks in the CANONICAL ORDER (registration order = HookChain execution order):
    // 1. SessionContextHook — session_start: inject project-instructions (AGENTS.md /
    //    glossary) as frozen synthetic User inside sacred_floor; purges redundant baseline.
    //    Rewrites instructions in place on turn_start.
    // 2. MemoryHook    — session_start: inject memory.md as a frozen synthetic User
    //    after the leading-system run (fresh inject / resume reconcile). Inside
    //    sacred_floor — compaction cannot drain it.
    // 2b. SkillCatalogHook — session_start: inject AVAILABLE SKILLS catalog as an
    //    independent System block (Block 3, order 30).
    // 2c. McpInstructionsHook — session_start / turn_start: inject MCP server
    //     instructions as an independent System block (Block 4, order 40).
    // 3. SnapshotHook  — turn_complete: persist .snapshot + .meta.
    // 4. TranscriptHook— turn_complete: append the .jsonl record. (No coupling with
    //    3 — the order is fixed purely for determinism.)
    // 5. StatusReminderHook — turn_start tail-append on the current real user block.
    let mut hooks: Vec<Arc<dyn LifecycleHooks>> = Vec::new();
    let mut compaction_checkpoint: Option<Arc<dyn CompactionCheckpoint>> = None;
    let mut snapshot_hook_handle = None;
    let mut snapshot_persistence_status = None;
    let mut trace_hook_handle = None;
    // Env / project-instructions / git context — unconditional (v1 parity: always present).
    // Optional client system append (OpenAI/Anthropic compat) lands after AGENTS/glossary/db.
    hooks.push(Arc::new(
        SessionContextHook::new(&cfg.working_dir)
            .with_extra_append(cfg.extra_system_append.clone()),
    ));
    hooks.push(Arc::new(crate::custom_prompts::CustomUserPromptsHook::new(
        &cfg.working_dir,
    )));
    hooks.push(Arc::new(jeikcode_capabilities::session::UserWrapHook::new(
        &cfg.working_dir,
    )));
    hooks.push(Arc::new(crate::custom_prompts::FirstUserQueryHook::new(
        &cfg.working_dir,
    )));
    if opts.memory {
        hooks.push(Arc::new(MemoryHook::for_project(&cfg.working_dir)));
    }
    // Skill catalog — independent System block (Block 3, order 30), so
    // the model sees which skills are installed and can trigger one on a description
    // match. `None` (no skills) makes the hook a no-op. Reconciles in place on resume.
    hooks.push(Arc::new(SkillCatalogHook::new(skill_catalog)));
    let code_explore_mounted = names.iter().any(|n| n == "code_explore");
    let mcp_registries: Vec<_> = mcp_registry
        .iter()
        .chain(session_mcp_registry.iter())
        .cloned()
        .collect();
    if !mcp_registries.is_empty() {
        hooks.push(Arc::new(McpInstructionsHook::new(
            mcp_registries,
            Arc::clone(&mcp_tool_names),
        )));
    }
    // Todo hook (native runtime path — the live TUI + webui): per-turn <system-reminder> of the
    // current list so the model keeps it accurate after compaction, PLUS an `offer_continuation`
    // that nudges once to close out open items when the model tries to stop. Gated on the SAME
    // JEIKCODE_TODO switch as the todowrite/todo tools + persona guidance (so the reminder never
    // references tools that aren't mounted). This is the ONLY production registration of
    // TodoHook — every real entrypoint (CLI, daemon, clix) goes through prepare()/assemble()
    // here; `assemble.rs::build_coding_agent` (which also registers it) is reachable only
    // from tests + examples, so there is no double-registration.
    //
    // CRITICAL: Registered BEFORE SnapshotHook so that on turn_complete, TodoHook's
    // close_todo_board_if_complete runs first, allowing SnapshotHook to observe the converged
    // board closure and delete completed .todo sidecars during commit_native_runtime_mutation.
    if crate::persona::todo_switch_enabled_for(cfg.todo.enabled) {
        hooks.push(Arc::new(match todo_live {
            Some(live) => crate::todo::TodoHook::with_live(live),
            None => crate::todo::TodoHook::new(),
        }));
    }
    if let Some(b) = &session {
        let wd = cfg.working_dir.to_string_lossy().into_owned();
        let snapshot_hook = Arc::new(
            SnapshotHook::new(b.manager.clone(), &b.id, &wd)
                .with_lease(b.lease.clone())
                .with_model_attribution(&cfg.provider_name, &cfg.model, cfg.pricing),
        );
        snapshot_persistence_status = Some(snapshot_hook.persistence_status());
        compaction_checkpoint = Some(snapshot_hook.clone());
        snapshot_hook_handle = Some(snapshot_hook.clone());
        // UI-only display log must run BEFORE SnapshotHook clears the partial
        // sidecar on a cancelled turn; otherwise the already-rendered partial
        // assistant can never be persisted for a cold start.
        hooks.push(Arc::new(DisplayHook::new(
            b.manager.clone(),
            &b.id,
            &cfg.working_dir,
        )));
        hooks.push(snapshot_hook.clone());
        hooks.push(Arc::new(
            TranscriptHook::new(b.manager.clone(), &b.id)
                .with_persistence_status(snapshot_hook.persistence_status()),
        ));
        let trace_hook = Arc::new(jeikcode_capabilities::session::SessionTraceHook::new(
            b.manager.clone(),
            &b.id,
            &cfg.provider_name,
            &cfg.model,
        ));
        trace_hook_handle = Some(trace_hook.clone());
        hooks.push(trace_hook);
    }
    // Status awareness is UNCONDITIONAL: a per-turn <system-reminder> with the calendar
    // date (NO context-usage gauge — pressure is handled silently by auto-compaction).
    // Appended on `turn_start` to the BOTTOM of the current real user block, so every
    // provider sees one user message instead of a synthetic-user/query pair.
    let mut status_reminder = StatusReminderHook::with_runtime_state(Arc::clone(&bash_runtime));
    if let Some(b) = &session {
        status_reminder = status_reminder.with_session_id(b.id.as_str());
    }
    hooks.push(Arc::new(status_reminder));
    hooks.push(turn_execution_policy.clone());
    hooks.push(Arc::new(
        jeikcode_capabilities::session::WriteStateHook::new(),
    ));
    // Per-session code_explore wander meter: the tool middleware is registered in
    // `assemble`, and this lifecycle handle keeps the session-end cleanup.
    let code_tools_first = Arc::new(crate::code_tools_first::CodeToolsFirstHook::new(
        code_explore_mounted,
        session.as_ref().map(|b| b.id.as_str()),
    ));
    hooks.push(code_tools_first.clone());
    // NOTE: the `RateLimitHook` is NOT built here. It gates CodingPlan-specific 429
    // messaging on `cfg.base_url` being the gateway, so — like the turn-level
    // `TelemetryHook` — it must be built in `assemble` (which re-runs on a /model
    // swap), NOT here in `prepare` (which does not). A prepare-frozen base_url would
    // keep mislabelling an external-model 429 as a CodingPlan quota after a switch.
    // CC external hooks: user/project `hooks.json` + plugin-contributed inline hooks
    // (`plugin_cc_hooks`, resolved by the host) on the kernel seams — the port of core's
    // CC-parity hook engine onto CodingRuntime. ONE instance serves both seams: pushed here
    // for its LifecycleHooks side (session_start / user_prompt_submit / session_end) and
    // stored in `cc_external_hooks` for its ToolMiddleware side (assemble registers it
    // before approval). Only when hooks actually exist — no hooks at all registers nothing,
    // so the no-hooks path stays free. Its session_start context append sits after the
    // built-in context/status hooks (later = appended after).
    let cc_external = {
        let mut cc = CCExternalHooks::load_with_extra(&cfg.working_dir, plugin_cc_hooks);
        // Stamp the persistent session id into every CC payload (CC `session_id`), so a
        // hook can correlate its events with the session. Empty for non-persistent runs.
        if let Some(b) = &session {
            cc = cc.with_session_id(b.id.as_str());
        }
        if cc.is_empty() {
            None
        } else {
            let cc = Arc::new(cc);
            hooks.push(cc.clone() as Arc<dyn LifecycleHooks>);
            Some(cc)
        }
    };
    // NOTE: the turn-level `TelemetryHook` is NOT built here. Its envelope fixes the
    // model + provider_host at construction, and a `/login` or `/model` swap re-runs
    // `assemble` ONLY (never `prepare`) — so building it here froze the prepare-time
    // values (most visibly model="" + the openai host default `api.openai.com` for a
    // session launched before a provider was resolvable). It is built in `assemble`
    // instead, alongside `ToolTelemetryMiddleware`, so every reload re-attributes to
    // the currently active model. (v1 sourced the model live from the running provider;
    // this is the v2 equivalent.)

    let mcp_publication_enabled = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let mcp_work_guard = McpWorkGuard {
        registry: mcp_registry.clone(),
        owns_registry: owns_mcp_registry,
        _session_lease: session_mcp_lease,
        publication_enabled: Arc::clone(&mcp_publication_enabled),
    };

    Ok(CodingParts {
        bash_runtime: Arc::clone(&bash_runtime),
        task_coordinator: Arc::clone(&task_coordinator),
        shared_cwd: std::sync::Arc::new(std::sync::RwLock::new(cfg.working_dir.clone())),
        plan_mode: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        bypass_mode: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        accept_edits: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        turn_execution_policy,
        code_tools_first,
        mcp_plan_grants: std::sync::Arc::new(
            jeikcode_capabilities::tools::InMemoryPermissionStore::new(),
        ),
        write_approval_grants: std::sync::Arc::new(
            jeikcode_capabilities::tools::InMemoryPermissionStore::new(),
        ),
        bash_workspace_grants: std::sync::Arc::new(
            jeikcode_capabilities::tools::InMemoryPermissionStore::new(),
        ),
        sensitive_path_grants: std::sync::Arc::new(
            jeikcode_capabilities::tools::InMemoryPermissionStore::new(),
        ),
        registry,
        tool_names: names,
        todo_enabled,
        request_user_input_enabled,
        mcp_tool_names,
        mounted_tools: None,
        mounted_tools_publisher: None,
        mcp_publish_lock: Arc::new(tokio::sync::Mutex::new(())),
        mcp_publication_enabled,
        mcp_catalog_ready: tokio::sync::watch::channel(
            mcp_registry.is_none() && session_mcp_registry.is_none(),
        )
        .0,
        _mcp_work_guard: mcp_work_guard,
        approval: Arc::new(ApprovalMiddleware::in_memory()),
        hooks,
        compaction_checkpoint,
        snapshot_hook: snapshot_hook_handle,
        snapshot_persistence_status,
        trace_hook: trace_hook_handle,
        session,
        runtime_resume: None,
        mcp_registry,
        session_mcp_registry,
        review_provider,
        subagent_provider,
        primary_provider_swap: None,
        summary_usage_provider: None,
        shared_compaction_config,
        compaction_strategy: None,
        supports_vision: Arc::new(std::sync::atomic::AtomicBool::new(cfg.supports_vision)),
        context_window,
        cc_external_hooks: cc_external,
        rate_limit_source: opts.rate_limit_source,
    })
}

/// Load plugin-contributed hooks for every prepare/reprepare instead of freezing the startup
/// vector. Source failures are explicit because silently dropping security hooks would make a
/// reload appear successful with weaker policy.
pub async fn prepare_with_plugin_hook_source(
    cfg: &CodingAgentConfig,
    opts: PrepareOptions,
    source: &dyn PluginHookSource,
) -> io::Result<CodingParts> {
    prepare_with_plugin_hook_source_reusing_lease(cfg, opts, source, None, false, None).await
}

pub(crate) async fn prepare_with_plugin_hook_source_reusing_lease(
    cfg: &CodingAgentConfig,
    opts: PrepareOptions,
    source: &dyn PluginHookSource,
    reuse_lease: Option<SessionLease>,
    stage_fresh: bool,
    reuse_bash_runtime: Option<Arc<BashRuntimeState>>,
) -> io::Result<CodingParts> {
    let hooks = source
        .load()
        .map_err(|error| io::Error::new(io::ErrorKind::Other, error))?;
    prepare_with_plugin_hooks_reusing_lease(
        cfg,
        opts,
        hooks,
        reuse_lease,
        stage_fresh,
        reuse_bash_runtime,
    )
    .await
}

fn session_lease(
    manager: &SessionManager,
    id: &str,
    reuse_lease: Option<&SessionLease>,
) -> io::Result<SessionLease> {
    match reuse_lease.filter(|lease| lease.id() == id) {
        Some(lease) => {
            if manager.validate_active_lease(lease).is_ok() {
                Ok(lease.clone())
            } else {
                manager.acquire_lease(id).map_err(Into::into)
            }
        }
        None => manager.acquire_lease(id).map_err(Into::into),
    }
}

/// Pin OpenAI / Anthropic / compat JSON `user` (or user_title) onto session meta.
/// `user_renamed=true` blocks first-prompt seeding and AI title suggestions.
fn apply_pinned_session_display_name(meta: &mut SessionMeta, display_name: Option<&str>) {
    if let Some(title) = display_name
        .map(str::trim)
        .filter(|title| !title.is_empty())
    {
        meta.name = title.to_string();
        meta.user_renamed = true;
    }
}

impl CodingParts {
    pub(crate) fn clone_attribution_hooks(
        &self,
    ) -> (
        Option<Arc<SnapshotHook>>,
        Option<Arc<jeikcode_capabilities::session::SessionTraceHook>>,
        Option<Arc<jeikcode_capabilities::session::UsageRecordingProvider>>,
        Option<Arc<jeikcode_capabilities::compaction::OverflowCompaction>>,
    ) {
        (
            self.snapshot_hook.clone(),
            self.trace_hook.clone(),
            self.summary_usage_provider.clone(),
            self.compaction_strategy.clone(),
        )
    }

    /// The host-owned CodingPlan quota source, if any. Used at `/goal` start to
    /// size the round budget from the live request quota.
    pub(crate) fn rate_limit_source(&self) -> Option<&Arc<dyn RateLimitWindowSource>> {
        self.rate_limit_source.as_ref()
    }

    pub(crate) fn take_snapshot_persistence_uncertain(&self) -> Option<String> {
        self.snapshot_persistence_status
            .as_ref()
            .and_then(SnapshotPersistenceStatus::take_uncertain_commit)
    }

    pub(crate) fn take_cost_persistence_warning(&self) -> Option<String> {
        self.snapshot_persistence_status
            .as_ref()
            .and_then(SnapshotPersistenceStatus::take_cost_warning)
    }

    pub(crate) fn snapshot_persistence_status(&self) -> Option<SnapshotPersistenceStatus> {
        self.snapshot_persistence_status.clone()
    }

    pub(crate) fn snapshot_hook(&self) -> Option<Arc<SnapshotHook>> {
        self.snapshot_hook.clone()
    }

    #[cfg(test)]
    pub(crate) fn report_snapshot_persistence_uncertain(&mut self, message: impl Into<String>) {
        self.snapshot_persistence_status
            .as_ref()
            .expect("persistent test parts must have a snapshot status")
            .report_uncertain_commit(message);
    }

    /// Make a prepared fresh session durable and catalog-visible. This is the
    /// session transition's persistence commit point; preparation and assembly
    /// deliberately leave the catalog untouched.
    pub(crate) fn publish_staged_session(&mut self) -> io::Result<()> {
        self.publish_staged_session_with_first_input(None)
            .map(|_| ())
    }

    /// Commit a staged fresh/draft session on first real user Submit.
    ///
    /// When `first_user_input` is non-empty and the title is not already pinned
    /// (`user_renamed`, e.g. OpenAI/Anthropic JSON `user`), seeds a provisional
    /// title from the raw user text (never wrap boilerplate) and sets
    /// `message_count = 1` so the session appears in pickers mid-turn. AI
    /// session naming may later replace that provisional title; pinned API
    /// titles never change.
    pub(crate) fn publish_staged_session_with_first_input(
        &mut self,
        first_user_input: Option<&str>,
    ) -> io::Result<Option<String>> {
        let Some(binding) = self.session.as_mut() else {
            return Ok(None);
        };
        let Some(meta) = binding.staged_fresh.as_ref() else {
            return Ok(None);
        };
        let mut meta = meta.clone();
        let mut snapshot = SessionSnapshot::new(Vec::new());
        let mut presentation = PresentationFile::default();
        let mut seeded_title = None;

        if let Some(raw) = first_user_input
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            // Persist the raw user turn so catalog/message_count > 0 immediately.
            // turn_start inflight / turn_complete overwrite with the full
            // (possibly wrap-expanded) conversation for the model.
            let mut first_msg = Message::user(raw);
            first_msg.display_text = Some(raw.to_string());
            snapshot = SessionSnapshot::new(vec![first_msg]);
            presentation.entries.push(PresentationEntry {
                anchor: DisplayAnchor::AtStart,
                role: PresentationRole::User,
                text: raw.to_string(),
            });
            meta.message_count = 1;
            if !meta.user_renamed {
                if let Some(title) = crate::session_title::provisional_title_from_user_input(raw) {
                    meta.name = title.clone();
                    seeded_title = Some(title);
                }
            }
        }

        binding
            .manager
            .commit_native_import(&binding.lease, Some(&snapshot), Some(&presentation), &meta)
            .map_err(io::Error::from)?;
        binding.staged_fresh = None;
        Ok(seeded_title)
    }

    pub(crate) fn has_staged_fresh_session(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|binding| binding.staged_fresh.is_some())
    }

    /// Carry session-scoped runtime decisions across a capability-graph rebuild.
    /// Fresh/resume/project switches deliberately keep their newly prepared stores.
    pub(crate) fn inherit_runtime_continuity(&mut self, previous: &CodingParts) {
        debug_assert!(
            Arc::ptr_eq(&self.bash_runtime, &previous.bash_runtime),
            "same-runtime reprepare must reuse BashRuntimeState while rebuilding tools"
        );
        self.plan_mode = Arc::clone(&previous.plan_mode);
        self.bypass_mode = Arc::clone(&previous.bypass_mode);
        self.accept_edits = Arc::clone(&previous.accept_edits);
        self.approval = Arc::clone(&previous.approval);
        self.mcp_plan_grants = Arc::clone(&previous.mcp_plan_grants);
        self.write_approval_grants = Arc::clone(&previous.write_approval_grants);
        self.bash_workspace_grants = Arc::clone(&previous.bash_workspace_grants);
        self.sensitive_path_grants = Arc::clone(&previous.sensitive_path_grants);
    }

    /// Preserve the exact current conversation across a sessionless provider reassembly.
    pub(crate) fn set_runtime_resume(&mut self, snapshot: SessionSnapshot) {
        self.runtime_resume = Some(snapshot);
    }

    pub(crate) fn runtime_resume_snapshot(&self) -> Option<SessionSnapshot> {
        self.runtime_resume.clone()
    }
    /// Mount the full toolset. The first call creates one updatable catalog shared
    /// by every reassembly of these parts; later calls republish the complete current
    /// set so model-dependent tools (notably `read_file`) stay fresh.
    fn mount(&mut self) -> MountedTools {
        let names = self.selected_tool_names();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();

        if let (Some(mounted), Some(publisher)) =
            (&self.mounted_tools, &self.mounted_tools_publisher)
        {
            publisher.publish(&self.registry, &refs);
            return mounted.clone();
        }

        let (mounted, publisher) = self.registry.mount_updatable(&refs);
        let mcp_registries: Vec<_> = self
            .mcp_registry
            .iter()
            .chain(self.session_mcp_registry.iter())
            .cloned()
            .collect();
        if !mcp_registries.is_empty() {
            let tool_registry = self.registry.clone();
            let base_names = self.tool_names.clone();
            let mcp_tool_names = Arc::clone(&self.mcp_tool_names);
            let catalog_publisher = publisher.clone();
            let publish_lock = Arc::clone(&self.mcp_publish_lock);
            let publication_enabled = Arc::clone(&self.mcp_publication_enabled);
            let catalog_ready = self.mcp_catalog_ready.clone();
            tokio::spawn(async move {
                // Project and session registries become one model-visible catalog.
                // Wait for both scopes to reach an initial terminal state so a
                // session-scoped browser tool never disappears from turn one.
                let waits = mcp_registries.iter().map(|registry| async move {
                    if registry.initial_connections_complete() {
                        return true;
                    }
                    tokio::select! {
                        _ = registry.wait_until_initial_connections_done() => true,
                        _ = registry.wait_for_cancellation() => false,
                    }
                });
                if futures::future::join_all(waits)
                    .await
                    .into_iter()
                    .all(|ready| ready)
                {
                    publish_ready_mcp_tools(
                        mcp_registries,
                        tool_registry,
                        base_names,
                        mcp_tool_names,
                        catalog_publisher,
                        publish_lock,
                        publication_enabled,
                    )
                    .await;
                    catalog_ready.send_replace(true);
                }
            });
        }
        self.mounted_tools = Some(mounted.clone());
        self.mounted_tools_publisher = Some(publisher);
        mounted
    }

    fn selected_tool_names(&self) -> Vec<String> {
        let mut names = self.tool_names.clone();
        let dynamic = match self.mcp_tool_names.read() {
            Ok(names) => names,
            Err(poisoned) => poisoned.into_inner(),
        };
        names.extend(dynamic.iter().cloned());
        names
    }

    /// Readiness receiver for non-interactive surfaces whose first turn should
    /// include the catalog reconciled before their caller-owned timeout.
    pub(crate) fn mcp_readiness_receiver(&self) -> tokio::sync::watch::Receiver<bool> {
        self.mcp_catalog_ready.subscribe()
    }

    pub(crate) fn mounted_tools(&self) -> Option<&MountedTools> {
        self.mounted_tools.as_ref()
    }

    pub(crate) fn runtime_resume(&self) -> Option<&SessionSnapshot> {
        self.runtime_resume.as_ref()
    }

    pub(crate) fn baseline_system_blocks(&self, cfg: &CodingAgentConfig) -> Vec<String> {
        crate::persona::coding_persona_ordered_system_blocks(
            &cfg.model,
            cfg.preferred_language,
            self.todo_enabled,
            self.request_user_input_enabled,
            self.review_provider.is_some(),
            Some(&cfg.working_dir),
        )
    }

    /// Fail-closed cutover used before a capability reload reads mutable MCP
    /// config/trust/auth state. Once disabled, this scope's late connection events
    /// cannot republish tools even if the replacement candidate fails.
    pub(crate) async fn withdraw_mcp_tools(&mut self) {
        self.mcp_publication_enabled
            .store(false, std::sync::atomic::Ordering::Release);
        if self._mcp_work_guard.owns_registry {
            if let Some(registry) = &self.mcp_registry {
                registry.cancel_pending_work();
            }
        }
        let _publish_guard = self.mcp_publish_lock.lock().await;
        match self.mcp_tool_names.write() {
            Ok(mut names) => names.clear(),
            Err(poisoned) => poisoned.into_inner().clear(),
        }
        if let Some(publisher) = &self.mounted_tools_publisher {
            let refs: Vec<&str> = self.tool_names.iter().map(String::as_str).collect();
            publisher.publish(&self.registry, &refs);
        }
    }

    pub(crate) async fn mcp_statuses(
        &self,
    ) -> Vec<(String, jeikcode_capabilities::mcp::ServerStatus)> {
        let mut statuses = Vec::new();
        if let Some(registry) = &self.mcp_registry {
            statuses.extend(registry.server_statuses().await);
        }
        if let Some(registry) = &self.session_mcp_registry {
            statuses.extend(registry.server_statuses().await);
        }
        statuses.sort_by(|left, right| left.0.cmp(&right.0));
        statuses.dedup_by(|left, right| left.0 == right.0);
        statuses
    }

    pub(crate) fn mcp_tools_for_server(&self, server: &str) -> Vec<String> {
        let names = match self.mcp_tool_names.read() {
            Ok(names) => names,
            Err(poisoned) => poisoned.into_inner(),
        };
        let published: std::collections::HashSet<&str> = names.iter().map(String::as_str).collect();
        self.mcp_registry
            .iter()
            .chain(self.session_mcp_registry.iter())
            .flat_map(|registry| registry.tool_aliases_for_server(server))
            .filter(|alias| published.contains(alias.as_str()))
            .collect()
    }

    /// Register an EXTRA driver-contributed tool into the kernel toolset, so it is
    /// both resolvable during a turn AND exposed to the model (added to `tool_names`,
    /// which [`mount`](Self::mount) reads). The `registry` / `tool_names` fields are
    /// crate-private — this is the supported seam for the runtime to inject
    /// a tool the always-on capability set doesn't include.
    ///
    /// Idempotent on name: re-registering the same name (e.g. on a respawn that
    /// re-injects `schedule_wakeup`) replaces the tool in the registry
    /// and does NOT duplicate the name, keeping the mounted tool list (a cache prefix)
    /// byte-stable across respawns.
    ///
    /// Call BEFORE [`assemble`] (it snapshots the toolset via `mount`). The runtime
    /// uses this for its kernel-side `schedule_wakeup` (`/loop`).
    pub fn register_extra_tool(&mut self, tool: Arc<dyn jeikcode_kernel::tool::Tool>) {
        let name = tool.name().to_string();
        if !self.tool_names.iter().any(|n| n == &name) {
            self.tool_names.push(name);
        }
        self.registry.register(tool);
    }
}

async fn publish_ready_mcp_tools(
    mcp_registries: Vec<Arc<McpRegistry>>,
    mut tool_registry: ToolRegistry,
    base_names: Vec<String>,
    mcp_tool_names: Arc<std::sync::RwLock<Vec<String>>>,
    catalog_publisher: MountedToolsPublisher,
    publish_lock: Arc<tokio::sync::Mutex<()>>,
    publication_enabled: Arc<std::sync::atomic::AtomicBool>,
) {
    if !publication_enabled.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }
    // Discovery is network I/O. Keep it outside the publication lock so a
    // fail-closed withdrawal is never delayed by an MCP server timeout.
    let mut adapters: Vec<Arc<dyn jeikcode_kernel::tool::Tool>> = Vec::new();
    let mut aliases = std::collections::HashSet::new();
    for mcp_registry in mcp_registries {
        let tool_infos = tokio::select! {
            tools = mcp_registry.list_all_tools_cached() => tools,
            _ = mcp_registry.wait_for_cancellation() => return,
        };
        for info in tool_infos {
            match jeikcode_capabilities::mcp::McpToolAdapter::new(mcp_registry.clone(), info) {
                Ok(adapter) if aliases.insert(adapter.full_name().to_string()) => {
                    adapters.push(Arc::new(adapter) as Arc<dyn jeikcode_kernel::tool::Tool>);
                }
                Ok(adapter) => {
                    eprintln!(
                        "[mcp] cross-scope tool alias collision skipped: {}",
                        adapter.full_name()
                    );
                }
                Err(error) => eprintln!("[mcp] tool publication skipped: {error}"),
            }
        }
    }
    // Serialize only the in-memory commit. Re-check after locking because a
    // capability reload may have revoked this publication while discovery ran.
    let _publish_guard = publish_lock.lock().await;
    if !publication_enabled.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }
    let discovered = mcp::register_mcp_tools(&mut tool_registry, adapters);
    match mcp_tool_names.write() {
        Ok(mut names) => *names = discovered.clone(),
        Err(poisoned) => *poisoned.into_inner() = discovered.clone(),
    }
    let mut selected = base_names;
    selected.extend(discovered);
    let refs: Vec<&str> = selected.iter().map(String::as_str).collect();
    catalog_publisher.publish(&tool_registry, &refs);
}

/// Phase 2 — composition: parts + provider → a runnable [`Agent`].
///
/// A session-bound assemble ALWAYS picks up the session's latest on-disk snapshot
/// (the SnapshotHook persisted one every turn), so calling it again on the SAME
/// parts with a new provider IS the respawn (B2 model swap / reload): approval
/// grants, hook state, session identity, AND the conversation all carry over. A
/// plain re-`assemble` can never rewind a live session — the one respawn footgun
/// the design review flagged. Errors:
/// - a snapshot that exists but can't be read or has an unsupported version
///   (continuing would silently fresh-start the SAME session id and corrupt its
///   transcript/snapshot — the exact "silent fresh start" the Resume contract
///   forbids);
/// - only an explicitly staged fresh session may have no aggregate yet; every
///   resume/reassemble requires metadata, snapshot, and presentation together.
///
/// CONCURRENCY CONTRACT: at most ONE live agent per `CodingParts` — await the old
/// `AgentHandle.task` (after `Shutdown`) before re-assembling. The session hooks
/// hold per-turn state and write per-session files; two live agents on the same
/// parts would interleave both.
pub fn assemble(
    parts: &mut CodingParts,
    cfg: &CodingAgentConfig,
    provider: Arc<dyn LlmProvider>,
) -> io::Result<Agent> {
    // Model swap (e.g. `/model`) routes here via the runtime WITHOUT re-running `prepare`,
    // so re-register `read_file` with the CURRENT model's vision capability — otherwise the
    // PREPARE-time flag goes stale and a text-only model could receive a base64 image (or a
    // VL model none). `register` overwrites by name, so this idempotently refreshes the one
    // tool whose behavior depends on the model. Same model-swap-refresh pattern as the
    // `review_provider` slot below.
    parts
        .supports_vision
        .store(cfg.supports_vision, std::sync::atomic::Ordering::Release);
    parts
        .context_window
        .store(cfg.context_window, std::sync::atomic::Ordering::Release);
    parts.registry.register(Arc::new(
        ReadFileTool::new(cfg.supports_vision)
            .with_shared_vision(Arc::clone(&parts.supports_vision))
            .with_shared_context_window(Arc::clone(&parts.context_window))
            .with_shared_compaction_config(Arc::clone(&parts.shared_compaction_config)),
    ));

    // Runtime model switch: the primary provider lives in a stable hot-swap slot.
    // A normal `/model` reassembly replaces the inner provider immediately; a
    // mid-turn switch queues it and the next kernel `chat_stream` applies it,
    // keeping the SAME conversation/context. The wrapper itself is reused across
    // respawns so a queued switch is not lost by a transient reassembly.
    let provider: Arc<dyn LlmProvider> = match parts.primary_provider_swap.clone() {
        Some(swap) => {
            // A full reassembly is an explicit authority: it clears any stale
            // queued next-round switch and installs this provider immediately.
            swap.replace_now_with_options(provider, &cfg.model, Some(cfg.chat_options.clone()));
            swap
        }
        None => {
            let swap = Arc::new(crate::provider_swap::SwappableProvider::new_with_options(
                provider,
                &cfg.model,
                Some(cfg.chat_options.clone()),
            ));
            parts.primary_provider_swap = Some(swap.clone());
            swap
        }
    };

    // Session-bound: reload the complete canonical aggregate. Only a fresh
    // runtime intentionally staged in memory is allowed to assemble before its
    // first aggregate publication.
    if let Some(b) = &mut parts.session {
        match b.manager.load_native_session(&b.id) {
            Ok(loaded) => {
                let mut snap = loaded.snapshot;
                check_snapshot_version(&snap)?;
                reconcile_coding_persona(
                    &mut snap,
                    cfg,
                    parts.todo_enabled,
                    parts.request_user_input_enabled,
                    parts.review_provider.is_some(),
                );
                b.resume = Some(snap);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && b.staged_fresh.is_some() => {}
            Err(e) => return Err(e.into()),
        }
    }

    // A telemetry-metering decorator over the host provider. Calls made OUTSIDE the host
    // agent loop — the tier-2 overflow summary AND the `code_review` sub-agent's rounds —
    // never reach the turn-level TelemetryHook (which fires on this loop's on_request /
    // on_model_response), so without this their token spend is invisible. The host loop's
    // PRIMARY provider stays bare below: the TelemetryHook already meters it, and wrapping
    // it too would double-count. `None` ⇒ telemetry off ⇒ the bare provider (zero overhead).
    let (out_of_loop_provider, summary_usage_handle): (
        Arc<dyn LlmProvider>,
        Option<Arc<jeikcode_capabilities::session::UsageRecordingProvider>>,
    ) = match &parts.session {
        Some(session) => {
            let mut recorder = jeikcode_capabilities::session::DetachedUsageRecorder::new(
                session.manager.clone(),
                &session.id,
                &cfg.provider_name,
                &cfg.model,
                cfg.pricing,
            );
            if let Some(status) = parts.snapshot_persistence_status() {
                recorder = recorder.with_persistence_status(status);
            }
            let usage_provider =
                Arc::new(jeikcode_capabilities::session::UsageRecordingProvider::new(
                    provider.clone(),
                    recorder,
                ));
            (usage_provider.clone(), Some(usage_provider))
        }
        None => (provider.clone(), None),
    };
    parts.summary_usage_provider = summary_usage_handle;
    let metered_provider: Arc<dyn LlmProvider> = match &cfg.telemetry {
        Some(tel) => Arc::new(crate::telemetry::MeteredProvider::new(
            out_of_loop_provider.clone(),
            tel.clone(),
            cfg.provider_type.as_str(),
            &cfg.base_url,
            &cfg.model,
            parts.session.as_ref().map(|b| b.id.as_str()),
        )),
        None => out_of_loop_provider.clone(),
    };

    // Fill the `code_review` tool's provider slot (the tool was built in `prepare` before
    // the provider existed). Hand it the METERED provider so the reviewer's LLM rounds emit
    // LlmChat token telemetry — the review sub-agent runs its own kernel loop with no
    // TelemetryHook of its own. A model-swap respawn re-runs assemble and updates it, so the
    // reviewer always uses the current (metered) provider.
    if let Some(slot) = &parts.review_provider {
        // Tag the reviewer's rounds with surface="code_review". The sub-agent shares the
        // HOST session_id, so without this its LlmChat events are indistinguishable from
        // the primary loop's — the tag lets telemetry attribute review token spend.
        let review_provider: Arc<dyn LlmProvider> = match &cfg.telemetry {
            Some(tel) => Arc::new(
                crate::telemetry::MeteredProvider::new(
                    out_of_loop_provider.clone(),
                    tel.clone(),
                    cfg.provider_type.as_str(),
                    &cfg.base_url,
                    &cfg.model,
                    parts.session.as_ref().map(|b| b.id.as_str()),
                )
                .with_surface("code_review"),
            ),
            None => out_of_loop_provider.clone(),
        };
        if let Ok(mut g) = slot.write() {
            *g = Some(review_provider);
        }
    }

    if let Some(slot) = &parts.subagent_provider {
        let sub_provider: Arc<dyn LlmProvider> = match &cfg.telemetry {
            Some(tel) => Arc::new(
                crate::telemetry::MeteredProvider::new(
                    out_of_loop_provider.clone(),
                    tel.clone(),
                    cfg.provider_type.as_str(),
                    &cfg.base_url,
                    &cfg.model,
                    parts.session.as_ref().map(|b| b.id.as_str()),
                )
                .with_surface("subagent"),
            ),
            None => out_of_loop_provider.clone(),
        };
        if let Ok(mut g) = slot.write() {
            *g = Some(sub_provider);
        }
    }

    // Tier-2 overflow summary uses the same metered provider so its summary LLM call is
    // likewise counted.
    let summary_provider = metered_provider;

    // When a session is present, wire the artifact store into ReadFileTool so the model
    // can retrieve large outputs via `artifact://<artifact_id>`, and prepare the middleware
    // that intercepts oversized tool results and spills them to disk. No session → no artifact I/O.
    let artifact_store: Option<Arc<ArtifactStore>> = parts.session.as_ref().and_then(|b| {
        b.manager
            .artifacts_dir(&b.id)
            .ok()
            .map(|dir| Arc::new(ArtifactStore::new(dir)))
    });
    parts.registry.register(Arc::new(
        ReadFileTool::new(cfg.supports_vision)
            .with_shared_vision(Arc::clone(&parts.supports_vision))
            .with_shared_context_window(Arc::clone(&parts.context_window))
            .with_shared_compaction_config(Arc::clone(&parts.shared_compaction_config))
            .with_optional_artifact_store(artifact_store.clone()),
    ));
    parts.registry.register(Arc::new(
        jeikcode_capabilities::tools::GrepTool::new()
            .with_optional_artifact_store(artifact_store.clone())
            .with_shared_context_window(Arc::clone(&parts.context_window)),
    ));

    // Must pass cfg.working_dir: the live/WebUI path never std::env::set_current_dir,
    // so falling back to process cwd leaves Block 1 stuck on the launch directory
    // after a path-picker /cd (tools follow the new workspace, the model does not).
    let system_blocks = crate::persona::coding_persona_ordered_system_blocks(
        &cfg.model,
        cfg.preferred_language,
        parts.todo_enabled,
        parts.request_user_input_enabled,
        parts.review_provider.is_some(),
        Some(&cfg.working_dir),
    );
    let mut builder = Agent::builder()
        .provider(provider)
        .tools(parts.mount())
        .personas(system_blocks)
        // Repair model-produced arguments before any observer or policy gate reads them.
        // Approval must inspect the same bytes that the tool executes.
        .middleware(Arc::new(RepairToolArgsMiddleware));
    if let Some(trace_hook) = &parts.trace_hook {
        // 开始计量工具耗时、切换间隔与脱敏目标摘要：置于修复后、策略与审批门前以捕获所有调用。
        builder = builder.middleware(Arc::new(trace_hook.start_middleware()));
    }
    // Tool telemetry is the first observation middleware. It never rewrites or blocks.
    // Its `before` always stamps the call, including a call that approval later denies.
    if let Some(tel) = &cfg.telemetry {
        builder = builder.middleware(Arc::new(crate::telemetry::ToolTelemetryMiddleware::new(
            tel.clone(),
            cfg.provider_type.as_str(),
            &cfg.base_url,
            &cfg.model,
            parts.session.as_ref().map(|b| b.id.as_str()),
        )));
        // Turn-level TelemetryHook (observation-only: on_request + on_model_response →
        // one LlmChat per round). Built HERE, not in `prepare`, so a /login or /model
        // swap (which re-runs assemble only) re-attributes every subsequent round to the
        // CURRENT model + provider_host instead of the value frozen at prepare. Vendor =
        // the configured `provider_type` (the exact vocabulary telemetry's
        // `resolve_provider_host` keys on). It mutates nothing, so chain order is moot.
        builder = builder.hook(Arc::new(crate::telemetry::TelemetryHook::new(
            tel.clone(),
            cfg.provider_type.as_str(),
            &cfg.base_url,
            &cfg.model,
            parts.session.as_ref().map(|b| b.id.as_str()),
        )));
    }
    let datalog = DatalogHook::new(
        &cfg.working_dir,
        &cfg.datalog,
        &cfg.model,
        cfg.context_window,
    )
    .map(Arc::new);
    let rate_limit_hook: Arc<dyn LifecycleHooks> = match &parts.rate_limit_source {
        Some(source) => Arc::new(crate::rate_limit::RateLimitHook::with_source(
            cfg.base_url.clone(),
            source.clone(),
        )),
        None => Arc::new(crate::rate_limit::RateLimitHook::new(cfg.base_url.clone())),
    };
    let mut builder = builder
        // Hard per-turn user boundary. Register before every middleware that can `Allow`
        // and bypass downstream approval gates.
        .middleware(parts.turn_execution_policy.clone())
        // Plan-mode gate BEFORE approval: while active it blocks mutating (Risky)
        // tools outright, so there's no point prompting the user to approve a write
        // plan mode forbids. Read-only when inactive — zero cost off the plan path.
        .middleware(Arc::new(crate::plan_mode::PlanModeGate::new(
            parts.plan_mode.clone(),
            parts.mcp_plan_grants.clone(),
        )))
        // Rate-limit hook: on a 429 it decides wait-vs-pause from CodingPlan usage windows.
        // Built HERE (not in `prepare`) — like TelemetryHook — so a /model swap (which re-runs
        // assemble only) re-captures the CURRENT provider's base_url. That base_url is the gate
        // that keeps a user's external-model 429 from being mislabelled as a CodingPlan quota;
        // a prepare-frozen base_url would defeat it after a model switch.
        .hook(rate_limit_hook)
        // Sensitive-path read gate: read tools are Safe (skip approval), so without this an
        // agent could silently read ~/.ssh / .env / creds and leak them to the provider.
        // Acts ONLY on Safe tools touching a sensitive path → one approval round-trip.
        .middleware(Arc::new(SensitivePathGate::with_store(
            parts.shared_cwd.clone(),
            parts.sensitive_path_grants.clone(),
        )));
    // CC external hooks (PreToolUse gate). Runs AFTER the hard PlanMode/SensitivePath gates
    // (which must stay un-bypassable by a hook `allow`) but BEFORE every auto-approve
    // convenience gate — OpenFileWorkspaceGate and especially WriteApprovalGate, which
    // auto-`Allow`s in-workspace writes and would short-circuit the chain before a hook ever
    // sees the call (so a PreToolUse hook on edit/write would silently never run). This
    // matches Claude Code, where a PreToolUse hook IS the permission entry point: its
    // `updatedInput` rewrite lands before WriteApprovalGate inspects the path and before the
    // user sees approval (so the approved bytes are what run), `allow` short-circuits the
    // whole approval chain, and `deny` blocks. Registered only when hooks exist (else zero
    // middleware overhead).
    if let Some(cc) = &parts.cc_external_hooks {
        builder = builder.middleware(cc.clone());
    }
    let mut builder = builder
        // Workspace-aware, per-path approval for the file-mutation tools (v1 granularity):
        // in-workspace non-sensitive writes auto-approve; sensitive writes always re-prompt
        // (never remembered); out-of-workspace writes prompt with a PER-PATH "Always". Owns
        // write-tool approval, so it must sit BEFORE the generic approval gate (its `Allow`
        // short-circuits the prompt). Reads the SAME live cwd handle, so /cd moves the boundary.
        .middleware(Arc::new(
            WriteApprovalGate::with_store(
                parts.shared_cwd.clone(),
                parts.write_approval_grants.clone(),
            )
            .with_accept_edits(parts.accept_edits.clone()),
        ))
        // Workspace-aware approval for DESTRUCTIVE bash (rm/mv/cp/dd/redirect…) whose target
        // lands OUTSIDE the workspace: prompt with a per-directory "Always", mirroring
        // WriteApprovalGate for the write tools. In-workspace destructive bash is unchanged
        // (single-file rm stays Safe→runs; recursive rm still reaches ApprovalMiddleware).
        // BEFORE the generic approval gate so its `Allow` short-circuits the prompt; reads the
        // SAME live cwd handle, so /cd moves the boundary. Mode-independent (accept-edits is for
        // edits only); full Auto bypasses it via the driver auto-answering.
        .middleware(Arc::new(BashWorkspaceGate::with_store(
            parts.shared_cwd.clone(),
            parts.bash_workspace_grants.clone(),
        )))
        // Approval AFTER the CC PreToolUse gate + the write/open auto-approve gates — every
        // arg-rewrite (CC `updatedInput`) has already applied, so the user approves the exact
        // bytes that run.
        .middleware(parts.approval.clone())
        // LIVE cwd handle (not the immutable pin): /cd mutates parts.shared_cwd.
        .working_dir_shared(parts.shared_cwd.clone())
        .task_coordinator(Arc::clone(&parts.task_coordinator))
        .chat_options(cfg.chat_options.clone())
        // Cache-friendly task-boundary stub + hard-overflow recovery ladder (stub→truncate
        // →drain+LLM-summary). Stubs old tool results once utilization crosses the threshold
        // (kept full below it); the overflow tiers fire only on a typed overflow error.
        .compaction({
            let mut strategy = cfg.build_compaction_strategy(summary_provider);
            // Session-bound runtimes archive every drained span VERBATIM into the
            // session's artifact store (watchdog-governed), so the summary can point a
            // successor at `artifact://<id>` for exact code/errors/tool output.
            if let Some(binding) = &parts.session {
                if let Ok(dir) = binding.manager.artifacts_dir(&binding.id) {
                    strategy = strategy.with_archive(Arc::new(
                        jeikcode_capabilities::tools::output_artifact::ArtifactStore::new(dir),
                    ));
                }
                if let Ok(pre_path) = binding.manager.precompact_path(&binding.id) {
                    strategy = strategy.with_precompute_path(pre_path);
                }
                strategy = strategy.with_session_id(&binding.id);
            }
            strategy = strategy
                .with_compaction_config(Arc::clone(&parts.shared_compaction_config))
                .with_bash_runtime(Arc::clone(&parts.bash_runtime));
            let strategy = Arc::new(strategy);
            parts.compaction_strategy = Some(Arc::clone(&strategy));
            strategy
        })
        .compaction_config(Arc::clone(&parts.shared_compaction_config))
        .timeouts(cfg.timeouts)
        .first_token_timeout_retries(cfg.first_token_timeout_retries)
        .max_continuations(cfg.max_continuations)
        // Ctrl-C semantics: false = UNDO (default), true = PRESERVE the interrupted turn.
        .keep_interrupted_context(cfg.keep_interrupted_context);
    if let Some(threshold) = cfg.compact_threshold_option() {
        builder = builder.compact_threshold(threshold);
    }
    if let Some(policy) = cfg.tool_loop_policy {
        builder = builder.tool_loop_policy(policy);
    }
    // Coarse round-cap backstop: the repetition guards catch exact loops quickly, while this
    // also bounds varying-call runaways. `0` leaves the neutral kernel fuse unwired.
    if cfg.max_rounds != 0 {
        builder = builder.max_rounds(cfg.max_rounds);
    }
    builder = builder.round_cap_checkpoint(cfg.round_cap_checkpoint);
    // Approval liveness: `Some(d)` ⇒ fail-closed after `d` (headless); `None` ⇒ PARK until
    // answered (interactive — a present human must not be auto-denied). The kernel defaults
    // to unbounded when `.request_timeout` is never set, so None = park.
    if let Some(d) = cfg.request_timeout {
        builder = builder.request_timeout(d);
    }
    // Live Block 1/2 reconciliation (init.yaml / rules.yaml mtime + working_dir).
    // Wired here rather than `prepare` so a /model swap (assemble-only) rebuilds
    // the hook against the current model, and a /cd reprepare picks up the new cwd.
    builder = builder.hook(Arc::new(crate::CodingPersonaHook::new(
        &cfg.model,
        cfg.preferred_language,
        parts.todo_enabled,
        parts.request_user_input_enabled,
        parts.review_provider.is_some(),
        cfg.working_dir.clone(),
        None,
    )));
    for h in &parts.hooks {
        builder = builder.hook(h.clone());
    }
    // Plan-mode reminder AFTER StatusReminderHook (in `parts.hooks`) so PLAN MODE
    // is the last tail on the real user query. Pairs with the gate: the gate blocks
    // mutating TOOLS; this keeps the model from writing the implementation inline.
    builder = builder.hook(Arc::new(crate::plan_mode::PlanModeReminderHook::new(
        parts.plan_mode.clone(),
    )));
    if let Some(datalog) = datalog {
        // Register last in both chains: the lifecycle observer sees the final prompt/request
        // after product hooks, and the tool observer sees the final middleware-transformed
        // result. The same writer owns correlation for both without owning runtime state.
        builder = builder
            .hook(datalog.clone())
            .middleware(datalog as Arc<dyn ToolMiddleware>);
    }
    if let Some(checkpoint) = &parts.compaction_checkpoint {
        builder = builder.compaction_checkpoint(checkpoint.clone());
    }
    if let Some(b) = &parts.session {
        builder = builder.session_id(&b.id);
        // Share the parent's `x-jeikcode-session-id` / `x-session-id` with the subagent tier providers so a
        // `task` fan-out's children run within the SAME gateway window as the main
        // conversation — otherwise each session-less child is a distinct window and GLM-5.2's
        // multi-window guard serializes the strong-tier subtasks. (Single-model users already
        // reuse the host provider, which the kernel binds with this id, so they're unaffected.)
        if let Some(cell) = &cfg.subagent_fast_provider {
            cell.set_session_id(&b.id);
        }
        if let Some(cell) = &cfg.subagent_capable_provider {
            cell.set_session_id(&b.id);
        }
        if let Some(registry) = cfg.subagent_config.as_deref() {
            if let Some((fast_key, capable_key)) =
                crate::subagent_tiers::resolve_tier_keys(registry, &cfg.model)
            {
                let install_recorder = |cell: &Arc<crate::config::TierProvider>, key: &str| {
                    // `key` is a model-selection id (design §14.2); resolve it the
                    // same way the tier provider was built so usage attribution
                    // (model name + pricing) matches.
                    if let Ok(resolved) = registry.resolve_model(Some(key)) {
                        let pricing = crate::resolve_resolved_pricing(&resolved);
                        let mut recorder =
                            jeikcode_capabilities::session::DetachedUsageRecorder::new(
                                b.manager.clone(),
                                &b.id,
                                key,
                                &resolved.model,
                                pricing,
                            );
                        if let Some(status) = parts.snapshot_persistence_status() {
                            recorder = recorder.with_persistence_status(status);
                        }
                        cell.set_usage_recorder(recorder);
                    }
                };
                if let Some(cell) = &cfg.subagent_fast_provider {
                    install_recorder(cell, &fast_key);
                }
                if let Some(cell) = &cfg.subagent_capable_provider {
                    install_recorder(cell, &capable_key);
                }
            }
        }
        if let Some(snap) = &b.resume {
            builder = builder.resume(snap.clone());
        }
    } else if let Some(mut snapshot) = parts.runtime_resume.as_ref().cloned() {
        reconcile_coding_persona(
            &mut snapshot,
            cfg,
            parts.todo_enabled,
            parts.request_user_input_enabled,
            parts.review_provider.is_some(),
        );
        builder = builder.resume(snapshot);
    }
    // Artifact spill middleware: intercepts oversized tool results and saves them to disk so
    // the conversation only carries a preview + handle. Only wired when a session is present
    // (no session = no on-disk store; the fetch_output tool is not registered either).
    // Compression thresholds: `None` → window-adaptive 4-tier defaults (`16/24/32/40 KiB`
    // P0.2 工具出口预算：`general_fold_bytes` 按窗口连续缩放（16~42 KiB），`bash`/`grep` 保留旧版
    // `16/20 KiB` 双档；`Shared` 窗口句柄确保运行期热切模型立即生效，仅保留 env 显式覆盖优先。
    // 多模态工具图统一扫描与比例压缩中间件必须在产物折叠之前执行，避免内联 data:image 被当作超大文本误折叠进产物文件。
    builder = builder.middleware(Arc::new(
        jeikcode_capabilities::tools::ToolImagePipelineMiddleware::new(Arc::clone(
            &parts.shared_compaction_config,
        )),
    ));
    if let Some(store) = artifact_store {
        let mut mw = ArtifactMiddleware::new(store)
            .with_shared_context_window(Arc::clone(&parts.context_window))
            .with_no_fold_tools(cfg.tool_output_no_fold_tools.clone());
        if let Some(threshold) = cfg.tool_output_max_bytes {
            mw = mw.with_threshold_bytes(threshold);
        }
        if let Some(terminal_threshold) = cfg.tool_output_terminal_max_bytes {
            mw = mw.with_terminal_threshold_bytes(terminal_threshold);
        }
        builder = builder.middleware(Arc::new(mw));
    }
    // After artifact folding so a wander reminder is not trimmed off a large
    // grep/glob/read_file payload. Per-session meter lives on this shared handle.
    builder = builder.middleware(parts.code_tools_first.clone());
    if let Some(trace_hook) = &parts.trace_hook {
        // 落在产物折叠之后：汇总原始结果字节数、截断标志、审批等待耗时与最终结果。
        builder = builder.middleware(Arc::new(trace_hook.end_middleware()));
    }
    let agent = builder.build();
    // Commit model attribution only after every fallible assembly step has
    // succeeded. ReassembleProvider stops the old agent before entering here,
    // so no accepted turn can observe a half-switched attribution.
    if let Some(snapshot_hook) = &parts.snapshot_hook {
        snapshot_hook.set_model_attribution(&cfg.provider_name, &cfg.model, cfg.pricing);
    }
    if let Some(trace_hook) = &parts.trace_hook {
        trace_hook.set_model_attribution(&cfg.provider_name, &cfg.model);
    }
    Ok(agent)
}

const JEIKCODE_PERSONA_PREFIX: &str =
    "You are JeikCode, an AI coding agent by JeikCode running the ";
const MODEL_CHANGE_CONTEXT_PREFIX: &str = "=== MODEL CHANGE ===";

fn persona_model(text: &str) -> Option<&str> {
    // Legacy snapshots / custom persona templates that still name the model in the prose.
    // New personas deliberately carry no model marker; the model is tracked in
    // `SessionSnapshot::model` instead.
    if let Some(rest) = text.strip_prefix(JEIKCODE_PERSONA_PREFIX) {
        return rest.split_once(" model.").map(|(model, _)| model);
    }
    if let Some(pos) = text.find(" running the ") {
        let rest = &text[pos + " running the ".len()..];
        return rest.split_once(" model.").map(|(model, _)| model);
    }
    None
}

fn is_persona_block_1(message: &Message) -> bool {
    if message.role != Role::System {
        return false;
    }
    message.text.starts_with("<environment>")
        || message.text.starts_with(JEIKCODE_PERSONA_PREFIX)
        || message.text.starts_with("You are JeikCode")
        || (message.text.contains(" running the ")
            && message.text.contains(" model.")
            && (message.text.contains("## PRECEDENCE:") || message.text.contains("## WORKFLOW:")))
}

fn is_persona_block_2(message: &Message) -> bool {
    if message.role != Role::System {
        return false;
    }
    message.text.starts_with("<environment>")
        || message.text.starts_with("<system_rules>")
        || message
            .text
            .starts_with("<workflow_and_execution_discipline>")
        || message
            .text
            .starts_with(crate::persona::CRITICAL_PRECEDENCE_NOTICE)
        || message.text.starts_with("⚡ CRITICAL PRECEDENCE")
        || message.text.starts_with("# WORKFLOW & DISCIPLINE")
        || (message.text.contains("## WORKFLOW:") && !is_persona_block_1(message))
}

fn is_persona_block_3(message: &Message) -> bool {
    if message.role != Role::System {
        return false;
    }
    message.text.starts_with("<command_execution>") || message.text.starts_with("<todo_rules>")
}

fn is_persona_block_4(message: &Message) -> bool {
    if message.role != Role::System {
        return false;
    }
    message.text.starts_with("<explore_strategy>")
}

fn is_persona_message(message: &Message) -> bool {
    is_persona_block_1(message)
        || is_persona_block_2(message)
        || is_persona_block_3(message)
        || is_persona_block_4(message)
}

/// Legacy drivers persist conversation history without the separately supplied
/// system prompt. A v2 resume must restore that prompt, while a model switch must
/// replace the old model identity instead of retaining or duplicating it.
fn reconcile_coding_persona(
    snapshot: &mut SessionSnapshot,
    cfg: &CodingAgentConfig,
    todo_enabled: bool,
    request_user_input_enabled: bool,
    review_enabled: bool,
) {
    let mut expected = crate::persona::coding_persona_ordered_system_blocks(
        &cfg.model,
        cfg.preferred_language,
        todo_enabled,
        request_user_input_enabled,
        review_enabled,
        Some(&cfg.working_dir),
    );
    let is_persona = |message: &Message| is_persona_message(message);
    let is_model_change = |message: &Message| {
        message.role == Role::System && message.text.starts_with(MODEL_CHANGE_CONTEXT_PREFIX)
    };
    let previous_model = snapshot.model.clone().or_else(|| {
        snapshot
            .messages
            .iter()
            .find(|message| is_persona_block_1(message))
            .and_then(|message| persona_model(&message.text))
            .map(str::to_owned)
    });
    snapshot.model = Some(cfg.model.clone());
    let existing_transition = snapshot.messages.iter().find_map(|m| {
        if m.role == Role::System {
            if let Some(idx) = m.text.find(MODEL_CHANGE_CONTEXT_PREFIX) {
                return Some(m.text[idx..].to_string());
            }
        }
        None
    });

    if let Some(block_1) = expected.first_mut() {
        if let Some(previous_model) = previous_model
            .as_ref()
            .filter(|previous| *previous != &cfg.model)
        {
            *block_1 = format!(
                "{block_1}\n\n{MODEL_CHANGE_CONTEXT_PREFIX}\nThe active model changed from {previous_model} to {model}. From this point onward, {model} is the current model. Treat any earlier assistant claim about its model identity as historical context, not the current runtime identity.",
                model = cfg.model
            );
        } else if let Some(retained) = &existing_transition {
            *block_1 = format!("{block_1}\n\n{retained}");
        }
    }

    expected.retain(|block| !block.is_empty());

    let lead_sys = snapshot
        .messages
        .iter()
        .take_while(|m| m.role == Role::System)
        .count();
    let is_legacy_unmanaged = |m: &Message| {
        m.text == "SESSION CONTEXT"
            || m.text.starts_with("=== SESSION CONTEXT")
            || m.text.starts_with("=== SESSION BASELINE")
    };
    let current_managed: Vec<&str> = snapshot.messages[..lead_sys]
        .iter()
        .filter(|m| !is_legacy_unmanaged(m))
        .map(|m| m.text.as_str())
        .collect();
    let expected_refs: Vec<&str> = expected.iter().map(String::as_str).collect();

    let already_current = current_managed == expected_refs
        && snapshot
            .messages
            .iter()
            .skip(lead_sys)
            .all(|message| !is_persona(message))
        && snapshot
            .messages
            .iter()
            .filter(|message| is_model_change(message))
            .count()
            <= 1;
    if already_current {
        return;
    }

    let legacy_tail: Vec<Message> = snapshot.messages[..lead_sys]
        .iter()
        .filter(|m| is_legacy_unmanaged(m))
        .cloned()
        .collect();
    let mut tail = snapshot.messages.split_off(lead_sys);
    tail.retain(|message| !is_persona(message) && !is_model_change(message));
    snapshot.messages.clear();
    snapshot
        .messages
        .extend(expected.into_iter().map(Message::system));
    snapshot.messages.extend(legacy_tail);
    snapshot.messages.extend(tail);
    snapshot.cache_epoch = snapshot.cache_epoch.saturating_add(1);
}

/// A snapshot from another kernel version must NOT be silently re-bound to its
/// session id: the kernel's forward-compat seam would start EMPTY, and the session
/// hooks would then overwrite the (newer-format) snapshot and append duplicate
/// turn_ids into the existing transcript.
fn check_snapshot_version(snap: &SessionSnapshot) -> io::Result<()> {
    if snap.version != jeikcode_kernel::message::SNAPSHOT_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "session snapshot version {} unsupported (this kernel supports {}); \
                 refusing to rebind the session id to an empty conversation",
                snap.version,
                jeikcode_kernel::message::SNAPSHOT_VERSION
            ),
        ));
    }
    Ok(())
}

/// env `JEIKCODE_SUBAGENT` gate: default OFF while subagents are experimental.
/// Only `1`/`true`/`yes`/`on` (case-insensitive) mounts the tool; unset, empty,
/// unrecognized, and explicit false values leave it unavailable to the model.
pub fn subagent_enabled_from_env(var: Option<&str>) -> bool {
    var.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// Resolve the live `task` subagent knobs. The legacy `timeout_secs` field is deliberately
/// ignored: child liveness is owned by provider idle timeouts, the round cap, and cancellation.
pub fn subagent_runtime_knobs(
    cfg: &jeikcode_config::config::SubAgentConfig,
    max_rounds_env: Option<&str>,
) -> (usize, u32) {
    let max_rounds = max_rounds_env
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(cfg.max_rounds);
    (cfg.max_concurrent, max_rounds)
}

pub use jeikcode_kernel::message::WORKSPACE_MIGRATED_ORIGIN;

fn build_workspace_migration_reminder() -> Message {
    let body = "The user has switched this session to a new working directory. System prompts, \
        project instructions, and related context blocks may have been updated. Treat these \
        updated context blocks as established ground truth without repeatedly re-confirming \
        whether a directory switch occurred, and follow the new workspace rules and environment \
        for all subsequent tasks.";
    let mut msg = Message::synthetic_user(jeikcode_capabilities::reminder::system_reminder(body));
    msg.internal_origin = Some(WORKSPACE_MIGRATED_ORIGIN.to_string());
    msg
}

fn is_stray_workspace_prefix_message(message: &Message) -> bool {
    const SYSTEM_HEADERS: &[&str] = &[
        "<environment>",
        "<system_rules>",
        "<command_execution>",
        "<explore_strategy>",
        "=== SESSION BASELINE",
        "=== SESSION CONTEXT",
    ];
    const FROZEN_USER_HEADERS: &[&str] = &[
        jeikcode_capabilities::skills::render::CATALOG_HEADER,
        crate::mcp_instructions::MCP_INSTRUCTIONS_HEADER,
        jeikcode_capabilities::memory::MEMORY_HEADER,
        jeikcode_capabilities::session::instructions::INSTRUCTIONS_HEADER,
        jeikcode_capabilities::session::instructions::USER_PREFERENCES_HEADER,
        "<user_prompt",
        "=== AVAILABLE SKILLS",
        "=== MCP SERVER INSTRUCTIONS",
        "=== MEMORY ===",
        "=== AUTHORITATIVE PROJECT INSTRUCTIONS",
        "=== SESSION BASELINE",
        "=== SESSION CONTEXT",
    ];
    if message.role == Role::System {
        return SYSTEM_HEADERS.iter().any(|h| message.text.starts_with(h))
            || FROZEN_USER_HEADERS
                .iter()
                .any(|h| message.text.starts_with(h));
    }
    if message.role == Role::User && message.synthetic && message.internal_origin.is_none() {
        return FROZEN_USER_HEADERS
            .iter()
            .any(|h| message.text.starts_with(h));
    }
    false
}

/// 复制或移动会话（含跨工作区迁移）后，一次性把 `.snapshot` 内依赖工作目录与会话 ID 的
/// 全部提示词与作用域前缀收敛为目标工作区状态，确保落盘快照与下次恢复/对话完全一致：
/// 1. 清理误落在首条真实用户消息之后的残留旧前缀系统/合成消息；
/// 2. 重建前导系统消息（`<environment>`、`<system_rules>` 及目标工作区 system 提示词，无 `Git branch:`）；
/// 3. 重建冻结合成前缀（`<available_skills>`、`<mcp_server_instructions>`、`<memory>`、
///    `<project_instructions>`/`AGENTS.md`、`<user_preferences>` 与 `<user_prompt>`）；
/// 4. 将用户消息 `<system-reminder>` 中的 `Current session ID:` 替换为 `dest_session_id`；
/// 5. 仅当确实切换到新目录（`dir_changed == true`）且会话已有历史对话时，在上下文尾部追加透明的
///    `<system-reminder>` 迁移提醒，供后续对话在现有/下一轮用户消息块中感知环境已切换，
///    同目录复制/移动不插入，避免幽灵提醒。
#[allow(clippy::too_many_arguments)]
pub async fn reconcile_forked_snapshot_for_workspace(
    snapshot: &mut SessionSnapshot,
    dest_dir: &std::path::Path,
    dest_session_id: &str,
    dir_changed: bool,
    model: &str,
    preferred_language: Option<jeikcode_config::locale::Locale>,
    todo_configured: bool,
    plugin_skill_dirs: &[(PathBuf, String)],
    dest_mcp_registry: Option<&Arc<McpRegistry>>,
    extra_system_append: Option<&str>,
) {
    if snapshot.messages.is_empty() {
        return;
    }

    let todo_enabled = crate::persona::todo_switch_enabled_for(todo_configured);
    let request_user_input_enabled = crate::persona::request_user_input_switch_enabled();
    let review_enabled = false;

    let mut convo = jeikcode_kernel::message::Conversation {
        messages: std::mem::take(&mut snapshot.messages),
        cache_epoch: snapshot.cache_epoch,
        compaction_baseline_tokens: snapshot.compaction_baseline_tokens,
    };

    let has_dialogue_history = convo
        .messages
        .iter()
        .any(|m| !m.synthetic && matches!(m.role, Role::User | Role::Assistant));

    let lead_system_end = convo
        .messages
        .iter()
        .take_while(|m| m.role == Role::System)
        .count();
    let first_real_user = convo
        .messages
        .iter()
        .position(|m| m.role == Role::User && !m.synthetic);
    let prefix_end = first_real_user.unwrap_or(convo.messages.len());
    let has_workspace_prefix = lead_system_end > 0
        || convo.messages[..prefix_end]
            .iter()
            .any(is_stray_workspace_prefix_message);

    if dir_changed || has_workspace_prefix {
        // 1. 清理非前导系统消息或误落到首条真实用户消息之后的旧工作区冻结块，
        //    避免后续 `reconcile_frozen_user_block` 只扫描前缀而漏删尾部幽灵块。
        let mut idx = 0usize;
        convo.messages.retain(|msg| {
            let cur = idx;
            idx += 1;
            if msg.role == Role::System
                && cur >= lead_system_end
                && is_stray_workspace_prefix_message(msg)
            {
                return false;
            }
            if first_real_user.is_some_and(|u_idx| cur > u_idx)
                && is_stray_workspace_prefix_message(msg)
            {
                return false;
            }
            true
        });

        // 2. 重建前导 Role::System（含 <environment> 新工作目录、系统规则与目标工作区 system 提示词）。
        let mut system_blocks = crate::persona::coding_persona_ordered_system_blocks(
            model,
            preferred_language,
            todo_enabled,
            request_user_input_enabled,
            review_enabled,
            Some(dest_dir),
        );
        let existing_transition = convo.messages.iter().find_map(|m| {
            if m.role == Role::System {
                if let Some(pos) = m.text.find("=== MODEL CHANGE ===") {
                    return Some(m.text[pos..].to_string());
                }
            }
            None
        });
        if let (Some(block_1), Some(transition)) = (system_blocks.first_mut(), existing_transition)
        {
            block_1.push_str("\n\n");
            block_1.push_str(&transition);
        }
        convo.reconcile_leading_system_blocks(&system_blocks);

        // 3. 按规范顺序调用各生产 Hook 重建冻结用户前缀块。
        let home = jeikcode_config::util::real_home_dir().unwrap_or_else(|| PathBuf::from("."));
        let skill_dirs = runtime_skill_dirs(&home, dest_dir);
        let mut skills = SkillRegistry::load(&skill_dirs);
        for (dir, ns) in plugin_skill_dirs {
            skills.load_dir(dir, Some(ns));
        }
        skills.retain_enabled(&jeikcode_capabilities::skills::controls::load_disabled(
            dest_dir,
        ));
        let skill_hook = SkillCatalogHook::new(skills.render_catalog());
        skill_hook.session_start(&mut convo, true).await;

        let mcp_hook = if let Some(reg) = dest_mcp_registry {
            let mounted = Arc::new(std::sync::RwLock::new(reg.connected_tool_aliases()));
            McpInstructionsHook::new(vec![Arc::clone(reg)], mounted)
        } else {
            McpInstructionsHook::new(Vec::new(), Arc::new(std::sync::RwLock::new(Vec::new())))
        };
        mcp_hook.session_start(&mut convo, true).await;

        let memory_hook = MemoryHook::for_project(dest_dir);
        memory_hook.refresh_in_place(&mut convo);

        let ctx_hook = SessionContextHook::new(dest_dir)
            .with_extra_append(extra_system_append.map(ToOwned::to_owned));
        ctx_hook.session_start(&mut convo, true).await;

        let custom_user_hook = crate::custom_prompts::CustomUserPromptsHook::new(dest_dir);
        custom_user_hook.session_start(&mut convo, true).await;
    }

    // 4. 统一替换残留/继承的 Current session ID（包含任意合成/真实用户消息及 <system-reminder>）。
    let status_hook = StatusReminderHook::new().with_session_id(dest_session_id);
    status_hook.session_start(&mut convo, true).await;
    let sid_prefix = jeikcode_capabilities::session::status_reminder::SESSION_ID_PREFIX;
    for msg in &mut convo.messages {
        if (msg.role == Role::User || msg.synthetic || msg.text.contains("<system-reminder>"))
            && msg.text.contains(sid_prefix)
        {
            let updated = jeikcode_capabilities::session::rewrite_session_id_in_text(
                &msg.text,
                dest_session_id,
            );
            if updated != msg.text {
                msg.text = updated;
            }
        }
    }

    // 5. 跨目录复制或移动且存在历史对话时，在上下文尾部挂入透明合成 user 迁移提醒；
    //    若末尾已有未消费的同类迁移提醒（连续跨目录迁移未发新消息），就地替换而非叠加。
    if dir_changed && has_dialogue_history {
        while convo.messages.last().is_some_and(|m| {
            m.synthetic && m.internal_origin.as_deref() == Some(WORKSPACE_MIGRATED_ORIGIN)
        }) {
            convo.messages.pop();
        }
        convo.messages.push(build_workspace_migration_reminder());
    }

    snapshot.messages = convo.messages;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CodingAgentConfig;

    fn agent_config(model: &str) -> CodingAgentConfig {
        CodingAgentConfig::new("", "", model, ".")
    }

    struct TestMcpTool;

    struct SubagentEnvGuard(Option<std::ffi::OsString>);

    impl Drop for SubagentEnvGuard {
        fn drop(&mut self) {
            match &self.0 {
                Some(value) => std::env::set_var("JEIKCODE_SUBAGENT", value),
                None => std::env::remove_var("JEIKCODE_SUBAGENT"),
            }
        }
    }

    #[async_trait::async_trait]
    impl jeikcode_kernel::tool::Tool for TestMcpTool {
        fn name(&self) -> &str {
            "mcp__test__echo"
        }

        fn description(&self) -> &str {
            "test MCP tool"
        }

        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }

        async fn execute(
            &self,
            _args: &str,
            _ctx: &jeikcode_kernel::tool::ToolContext,
        ) -> jeikcode_kernel::tool::ToolResult {
            jeikcode_kernel::tool::ToolResult {
                call_id: String::new(),
                content: "ok".into(),
                is_error: false,
                images: Vec::new(),
                exit_status: None,
                background_meta: None,
            }
        }
    }

    #[test]
    fn subagent_env_gate() {
        use super::subagent_enabled_from_env as g;
        // Default OFF: only an explicit opt-in mounts the experimental tool.
        assert!(!g(None));
        assert!(!g(Some("")));
        assert!(!g(Some("unexpected")));
        assert!(g(Some("1")));
        assert!(g(Some("true")));
        assert!(g(Some("yes")));
        assert!(g(Some("on")));
        assert!(g(Some(" TRUE ")));
        assert!(!g(Some("0")));
        assert!(!g(Some("false")));
        assert!(!g(Some("off")));
    }

    #[test]
    fn subagent_runtime_knobs_ignore_legacy_timeout_and_keep_zero_as_unbounded() {
        use super::subagent_runtime_knobs;
        use jeikcode_config::config::SubAgentConfig;
        let cfg = SubAgentConfig {
            max_concurrent: 0,
            timeout_secs: 5,
            ..SubAgentConfig::default()
        };
        let (mc, rounds) = subagent_runtime_knobs(&cfg, None);
        assert_eq!(mc, 0, "zero is passed through and means unbounded");
        assert_eq!(rounds, 300);
    }

    #[test]
    fn subagent_runtime_knobs_default_config_is_unbounded() {
        use super::subagent_runtime_knobs;
        use jeikcode_config::config::SubAgentConfig;
        let (mc, rounds) = subagent_runtime_knobs(&SubAgentConfig::default(), None);
        assert_eq!(mc, 0, "default is unbounded — a fan-out never queues");
        assert_eq!(rounds, 300, "default child round high-water is 300");
    }

    #[test]
    fn subagent_round_limit_supports_override_and_explicit_unbounded() {
        use super::subagent_runtime_knobs;
        use jeikcode_config::config::SubAgentConfig;
        let cfg = SubAgentConfig {
            max_rounds: 350,
            ..SubAgentConfig::default()
        };
        assert_eq!(subagent_runtime_knobs(&cfg, None).1, 350);
        assert_eq!(subagent_runtime_knobs(&cfg, Some(" 500 ")).1, 500);
        assert_eq!(
            subagent_runtime_knobs(&cfg, Some("0")).1,
            0,
            "zero is an intentional unbounded override"
        );
        assert_eq!(subagent_runtime_knobs(&cfg, Some("bad")).1, 350);
    }

    #[test]
    #[serial_test::serial(jeikcode_home)]
    fn reconcile_persona_embeds_config_working_dir_not_process_cwd() {
        let home = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let prompts = home.path().join("prompts");
        std::fs::create_dir_all(&prompts).unwrap();

        let process_cwd = std::env::current_dir().expect("process cwd");
        let switched = std::path::PathBuf::from("E:/switched-workspace");
        assert_ne!(
            jeikcode_capabilities::pathnorm::to_display(&process_cwd),
            jeikcode_capabilities::pathnorm::to_display(&switched),
            "test requires the config cwd to differ from process cwd"
        );

        let mut cfg = agent_config("test-model");
        cfg.working_dir = switched;
        let mut snapshot = SessionSnapshot::new(vec![Message::system("SESSION CONTEXT")]);
        reconcile_coding_persona(&mut snapshot, &cfg, true, true, true);

        let block_1 = &snapshot.messages[0].text;
        assert!(
            block_1.contains("Project working directory: `E:/switched-workspace`")
                || block_1.contains("Project working directory: E:/switched-workspace"),
            "Block 1 must embed cfg.working_dir after a workspace switch:\n{block_1}"
        );
        let process_display = jeikcode_capabilities::pathnorm::to_display(&process_cwd);
        assert!(
            !block_1.contains(&format!("Project working directory: {process_display}")),
            "Block 1 must not fall back to process cwd {process_display}:\n{block_1}"
        );
    }

    #[test]
    fn resume_adds_persona_before_legacy_session_context() {
        let mut snapshot = SessionSnapshot::new(vec![Message::system("SESSION CONTEXT")]);

        reconcile_coding_persona(
            &mut snapshot,
            &agent_config("deepseek-v4-flash"),
            true,
            true,
            true,
        );

        assert!(snapshot.messages[0].text.starts_with("<environment>"));
        assert!(!snapshot.messages[0].text.contains("jeikcode:model"));
        assert_eq!(snapshot.model.as_deref(), Some("deepseek-v4-flash"));
        // Four persona blocks precede the legacy session context: <environment>,
        // <system_rules>, <command_execution>, <explore_strategy>.
        assert_eq!(snapshot.messages[4].text, "SESSION CONTEXT");
        assert_eq!(snapshot.cache_epoch, 1);
    }

    #[test]
    fn provider_reassemble_keeps_the_prepared_todo_capability_gate() {
        let mut snapshot = SessionSnapshot::new(vec![Message::system("SESSION CONTEXT")]);
        let cfg = agent_config("deepseek-v4-flash");

        reconcile_coding_persona(&mut snapshot, &cfg, false, true, true);

        // todo disabled → <todo_rules> is not materialized at all (no empty system block).
        assert!(snapshot
            .messages
            .iter()
            .all(|m| !m.text.starts_with("<todo_rules>")));
        assert!(snapshot
            .messages
            .iter()
            .all(|m| m.role != Role::System || !m.text.is_empty()));
        assert!(!snapshot.messages[0].text.contains("jeikcode:model"));
        assert_eq!(snapshot.model.as_deref(), Some("deepseek-v4-flash"));
    }

    #[test]
    #[serial_test::serial(offline_verdict)]
    fn model_switch_replaces_persona_without_duplication() {
        jeikcode_config::config::offline::reset_offline_verdict_for_test();
        // Remove JEIKCODE_REQUEST_USER_INPUT so the persona is deterministic regardless
        // of what other tests may have set concurrently (we hold the serial lock, so this
        // is safe — no other test in this serial group can observe the removal).
        let _rui_guard = std::env::remove_var("JEIKCODE_REQUEST_USER_INPUT");
        let (b1, b2, b3, b4) = crate::persona::coding_persona_blocks(
            "old-model",
            crate::persona::todo_switch_enabled(),
            crate::persona::request_user_input_switch_enabled(),
        );
        let mut snapshot = SessionSnapshot::new(vec![
            Message::system(b1),
            Message::system(b2),
            Message::system(b3),
            Message::system(b4),
            Message::system("SESSION CONTEXT"),
        ]);
        snapshot.model = Some("old-model".into());

        reconcile_coding_persona(
            &mut snapshot,
            &agent_config("deepseek-v4-flash"),
            true,
            true,
            true,
        );

        let personas = snapshot
            .messages
            .iter()
            .filter(|message| is_persona_message(message))
            .count();
        assert_eq!(personas, 4, "four persona blocks must be present");
        assert!(!snapshot.messages[0].text.contains("jeikcode:model"));
        assert!(snapshot.messages[0]
            .text
            .contains(MODEL_CHANGE_CONTEXT_PREFIX));
        assert!(snapshot.messages[0].text.contains("old-model"));
        assert!(snapshot.messages[0].text.contains("deepseek-v4-flash"));
        assert_eq!(snapshot.messages[4].text, "SESSION CONTEXT");
        assert_eq!(snapshot.cache_epoch, 1);
    }

    #[test]
    #[serial_test::serial(offline_verdict)]
    fn repeated_model_switch_keeps_one_current_transition_boundary() {
        jeikcode_config::config::offline::reset_offline_verdict_for_test();
        let _rui_guard = std::env::remove_var("JEIKCODE_REQUEST_USER_INPUT");
        let (b1, b2, b3, b4) = crate::persona::coding_persona_blocks(
            "model-a",
            crate::persona::todo_switch_enabled(),
            crate::persona::request_user_input_switch_enabled(),
        );
        let mut snapshot = SessionSnapshot::new(vec![
            Message::system(b1),
            Message::system(b2),
            Message::system(b3),
            Message::system(b4),
            Message::user("what model are you?"),
            Message::assistant("I am model-a", vec![]),
        ]);
        snapshot.model = Some("model-a".into());

        reconcile_coding_persona(&mut snapshot, &agent_config("model-b"), true, true, true);
        reconcile_coding_persona(&mut snapshot, &agent_config("model-c"), true, true, true);

        assert!(snapshot.messages[0]
            .text
            .contains(MODEL_CHANGE_CONTEXT_PREFIX));
        assert!(snapshot.messages[0].text.contains("model-b"));
        assert!(snapshot.messages[0].text.contains("model-c"));
        assert!(!snapshot.messages[0].text.contains("model-a"));
    }

    #[test]
    #[serial_test::serial(offline_verdict)]
    fn current_persona_keeps_snapshot_byte_stable() {
        jeikcode_config::config::offline::reset_offline_verdict_for_test();
        // Remove JEIKCODE_REQUEST_USER_INPUT so the persona is stable for both builds of
        // the persona string (captured and reconciled).  We hold the serial lock, so this
        // is safe.
        let _rui_guard = std::env::remove_var("JEIKCODE_REQUEST_USER_INPUT");
        let cfg = agent_config("deepseek-v4-flash");
        let (b1, b2, b3, b4) = crate::persona::coding_persona_blocks_with_context(
            "deepseek-v4-flash",
            cfg.preferred_language,
            crate::persona::todo_switch_enabled(),
            crate::persona::request_user_input_switch_enabled(),
            true,
            Some(&cfg.working_dir),
        );
        let mut snapshot = SessionSnapshot::new(vec![
            Message::system(b1.clone()),
            Message::system(b2.clone()),
            Message::system(b3.clone()),
            Message::system(b4.clone()),
            Message::system("SESSION CONTEXT"),
        ]);

        reconcile_coding_persona(&mut snapshot, &cfg, true, true, true);

        assert_eq!(snapshot.messages[0].text, b1);
        assert_eq!(snapshot.messages[1].text, b2);
        assert_eq!(snapshot.messages[2].text, b3);
        assert_eq!(snapshot.messages[3].text, b4);
        assert_eq!(snapshot.messages[4].text, "SESSION CONTEXT");
        assert_eq!(snapshot.cache_epoch, 0);
    }

    #[test]
    #[serial_test::serial(offline_verdict)]
    fn language_switch_refreshes_persona_without_model_change_boundary() {
        use jeikcode_config::locale::Locale;

        jeikcode_config::config::offline::reset_offline_verdict_for_test();
        let _rui_guard = std::env::remove_var("JEIKCODE_REQUEST_USER_INPUT");
        let mut snapshot = SessionSnapshot::new(vec![Message::system("old persona")]);
        let mut cfg = agent_config("model-a");
        cfg.preferred_language = Some(Locale::ZhCn);

        reconcile_coding_persona(&mut snapshot, &cfg, true, true, true);

        assert!(!snapshot.messages[0].text.contains("jeikcode:model"));
        assert!(!snapshot
            .messages
            .iter()
            .any(|message| message.text.starts_with(MODEL_CHANGE_CONTEXT_PREFIX)));
        assert_eq!(snapshot.model.as_deref(), Some("model-a"));
        assert_eq!(snapshot.cache_epoch, 1);
    }

    #[test]
    #[serial_test::serial(offline_verdict)]
    fn language_switch_preserves_existing_model_change_boundary() {
        use jeikcode_config::locale::Locale;

        jeikcode_config::config::offline::reset_offline_verdict_for_test();
        let _rui_guard = std::env::remove_var("JEIKCODE_REQUEST_USER_INPUT");
        let mut snapshot = SessionSnapshot::new(vec![
            Message::system(coding_persona(
                "model-a",
                crate::persona::todo_switch_enabled(),
                crate::persona::request_user_input_switch_enabled(),
            )),
            Message::assistant("I am model-a", vec![]),
        ]);
        snapshot.model = Some("model-a".into());
        reconcile_coding_persona(&mut snapshot, &agent_config("model-b"), true, true, true);
        let mut cfg = agent_config("model-b");
        cfg.preferred_language = Some(Locale::ZhCn);

        reconcile_coding_persona(&mut snapshot, &cfg, true, true, true);

        assert!(!snapshot.messages[0].text.contains("jeikcode:model"));
        assert!(snapshot.messages[0]
            .text
            .contains(MODEL_CHANGE_CONTEXT_PREFIX));
        assert!(snapshot.messages[0].text.contains("model-a"));
        assert!(snapshot.messages[0].text.contains("model-b"));
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn prepare_does_not_wait_for_mcp_network_readiness() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        #[cfg(unix)]
        let (command, args) = ("sh", vec!["-c", "sleep 5"]);
        #[cfg(windows)]
        let (command, args) = ("cmd", vec!["/C", "ping -n 6 127.0.0.1 >NUL"]);
        std::fs::write(
            home.path().join("mcp.json"),
            serde_json::to_vec(&serde_json::json!({
                "mcpServers": {
                    "never-ready": {
                        "command": command,
                        "args": args,
                        "timeout_ms": 5000
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let opts = PrepareOptions {
            session: SessionMode::Fresh,
            skill_dirs: None,
            plugin_skill_dirs: Vec::new(),
            shared_mcp_registry: None,
            mcp: false,
            memory: false,
            web: false,
            review: false,
            request_user_input: true,
            rate_limit_source: None,
            ..Default::default()
        };

        let prepared =
            tokio::time::timeout(std::time::Duration::from_millis(250), prepare(&cfg, opts)).await;

        assert!(
            prepared.is_ok(),
            "MCP readiness must not block the session candidate prepare path"
        );
        assert!(prepared.unwrap().is_ok());
    }

    #[tokio::test]
    async fn cold_shared_registry_does_not_publish_empty_catalog_as_ready() {
        let project = tempfile::tempdir().unwrap();
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let shared = Arc::new(McpRegistry::new());
        let mut opts = io_free_opts();
        opts.mcp = true;
        opts.shared_mcp_registry = Some(shared);

        let mut parts = prepare(&cfg, opts).await.unwrap();
        let mut readiness = parts.mcp_readiness_receiver();
        let _mounted = parts.mount();
        tokio::task::yield_now().await;

        assert!(
            !*readiness.borrow_and_update(),
            "an empty preliminary publication must not report MCP readiness"
        );
    }

    #[tokio::test]
    async fn dropping_runtime_parts_does_not_cancel_shared_registry() {
        let project = tempfile::tempdir().unwrap();
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let shared = Arc::new(McpRegistry::new());
        let mut opts = io_free_opts();
        opts.mcp = true;
        opts.shared_mcp_registry = Some(shared.clone());

        let parts = prepare(&cfg, opts).await.unwrap();
        drop(parts);

        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(20),
                shared.wait_for_cancellation(),
            )
            .await
            .is_err(),
            "a short-lived runtime must not cancel its daemon-owned shared registry"
        );
    }

    #[tokio::test]
    async fn capability_reload_withdraws_old_mcp_tools_fail_closed() {
        let project = tempfile::tempdir().unwrap();
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let mut parts = prepare(&cfg, io_free_opts()).await.unwrap();
        parts.registry.register(Arc::new(TestMcpTool));
        parts
            .mcp_tool_names
            .write()
            .unwrap()
            .push("mcp__test__echo".into());
        let mounted = parts.mount();
        assert!(mounted.get("mcp__test__echo").is_some());

        parts.withdraw_mcp_tools().await;

        assert!(mounted.get("mcp__test__echo").is_none());
        assert!(parts.mcp_tool_names.read().unwrap().is_empty());
    }

    #[tokio::test]
    async fn mcp_tools_for_server_uses_exact_alias_ownership() {
        let project = tempfile::tempdir().unwrap();
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let mut parts = prepare(&cfg, io_free_opts()).await.unwrap();
        let registry = Arc::new(McpRegistry::new());
        let info = jeikcode_capabilities::mcp::McpToolInfo {
            server_name: "docs space".into(),
            tool_name: "read.file".into(),
            description: String::new(),
            input_schema: serde_json::json!({}),
            read_only: false,
        };
        let adapter =
            jeikcode_capabilities::mcp::McpToolAdapter::new(registry.clone(), info).unwrap();
        let alias = jeikcode_kernel::tool::Tool::name(&adapter).to_string();
        parts.mcp_registry = Some(registry);
        parts.mcp_tool_names.write().unwrap().push(alias.clone());

        assert_eq!(parts.mcp_tools_for_server("docs space"), vec![alias]);
        assert!(parts.mcp_tools_for_server("docs-space").is_empty());
    }

    /// `prepare` with all optional capabilities OFF — keeps the call I/O-free (no MCP
    /// connect, no session/skill/home scans) so the test only exercises CC-hook wiring.
    fn io_free_opts() -> PrepareOptions {
        PrepareOptions {
            session: SessionMode::Disabled,
            skill_dirs: Some(vec![]),
            plugin_skill_dirs: Vec::new(),
            shared_mcp_registry: None,
            mcp: false,
            memory: false,
            web: false,
            review: false,
            request_user_input: true,
            rate_limit_source: None,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn driver_can_disable_request_user_input_at_mount_boundary() {
        let project = tempfile::tempdir().unwrap();
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let mut opts = io_free_opts();
        opts.request_user_input = false;
        let parts = prepare(&cfg, opts).await.unwrap();

        assert!(!parts
            .selected_tool_names()
            .iter()
            .any(|name| name == "request_user_input"));
        assert!(!parts.request_user_input_enabled);
    }

    #[tokio::test]
    async fn production_prepare_does_not_expose_jeikcode_tools() {
        let project = tempfile::tempdir().unwrap();
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let parts = prepare(&cfg, io_free_opts()).await.unwrap();
        let names = parts.selected_tool_names();

        for unexpected in ["jeikcode_repo", "jeikcode_pr", "jeikcode_issue"] {
            assert!(
                !names.iter().any(|name| name == unexpected),
                "production tool catalog must not expose {unexpected}: {names:?}"
            );
        }
    }

    async fn resume_prepare_error(cfg: &CodingAgentConfig, id: &str) -> io::Error {
        let mut opts = io_free_opts();
        opts.session = SessionMode::Resume(id.to_string());
        match prepare(cfg, opts).await {
            Ok(_) => panic!("resume must reject invalid native aggregate for {id}"),
            Err(error) => error,
        }
    }

    fn session_store_error(
        error: &io::Error,
    ) -> &jeikcode_capabilities::session::SessionStoreError {
        error
            .get_ref()
            .and_then(|source| {
                source.downcast_ref::<jeikcode_capabilities::session::SessionStoreError>()
            })
            .expect("prepare error must preserve the session store cause")
    }

    fn persist_native_session(
        manager: &SessionManager,
        id: &str,
        working_dir: &std::path::Path,
        snapshot: &SessionSnapshot,
    ) {
        let lease = manager.acquire_lease(id).unwrap();
        let mut meta = SessionMeta::new(id, working_dir.to_string_lossy(), 1);
        meta.owner = StorageOwner::Native;
        meta.message_count = u32::try_from(snapshot.messages.len()).unwrap();
        manager
            .commit_native_import(
                &lease,
                Some(snapshot),
                Some(&PresentationFile::default()),
                &meta,
            )
            .unwrap();
    }

    async fn external_snapshot_prepare_error(
        cfg: &CodingAgentConfig,
        id: &str,
        snapshot: SessionSnapshot,
    ) -> io::Error {
        let mut opts = io_free_opts();
        opts.session = SessionMode::ExternalSnapshot {
            id: id.to_string(),
            snapshot,
        };
        match prepare(cfg, opts).await {
            Ok(_) => panic!("external snapshot must reject invalid native aggregate for {id}"),
            Err(error) => error,
        }
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn resume_requires_a_complete_native_session_aggregate() {
        use jeikcode_capabilities::session::SessionStoreError;

        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let manager = SessionManager::for_project(project.path());
        let snapshot = SessionSnapshot::new(vec![Message::user("persisted")]);
        let presentation = PresentationFile::default();

        manager.save_snapshot("missing-meta", &snapshot).unwrap();
        manager
            .write_presentation("missing-meta", &presentation)
            .unwrap();
        let error = resume_prepare_error(&cfg, "missing-meta").await;
        assert!(matches!(
            session_store_error(&error),
            SessionStoreError::NotFound { path }
                if path == &manager.meta_path("missing-meta").unwrap()
        ));

        let mut missing_snapshot =
            SessionMeta::new("missing-snapshot", project.path().to_string_lossy(), 1);
        missing_snapshot.owner = StorageOwner::Native;
        manager.write_meta(&missing_snapshot).unwrap();
        manager
            .write_presentation("missing-snapshot", &presentation)
            .unwrap();
        let error = resume_prepare_error(&cfg, "missing-snapshot").await;
        assert!(matches!(
            session_store_error(&error),
            SessionStoreError::NotFound { path }
                if path == &manager.snapshot_path("missing-snapshot").unwrap()
        ));

        let mut missing_presentation =
            SessionMeta::new("missing-presentation", project.path().to_string_lossy(), 1);
        missing_presentation.owner = StorageOwner::Native;
        manager.write_meta(&missing_presentation).unwrap();
        manager
            .save_snapshot("missing-presentation", &snapshot)
            .unwrap();
        let error = resume_prepare_error(&cfg, "missing-presentation").await;
        assert!(matches!(
            session_store_error(&error),
            SessionStoreError::NotFound { path }
                if path == &manager.presentation_path("missing-presentation").unwrap()
        ));

        for (id, owner) in [
            ("unconfirmed-owner", StorageOwner::Unconfirmed),
            ("legacy-owner", StorageOwner::Legacy),
        ] {
            manager.save_snapshot(id, &snapshot).unwrap();
            manager.write_presentation(id, &presentation).unwrap();
            let mut meta = SessionMeta::new(id, project.path().to_string_lossy(), 1);
            meta.owner = owner.clone();
            manager.write_meta(&meta).unwrap();

            let error = resume_prepare_error(&cfg, id).await;
            assert!(matches!(
                session_store_error(&error),
                SessionStoreError::OwnershipConflict {
                    id: actual_id,
                    owner: actual_owner,
                    operation: "load native session",
                } if actual_id == id && actual_owner == &owner
            ));
        }
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn session_bound_reassemble_rejects_an_incomplete_native_aggregate() {
        use jeikcode_capabilities::session::SessionStoreError;

        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let manager = SessionManager::for_project(project.path());
        let id = "incomplete-reassemble";
        let snapshot = SessionSnapshot::new(vec![Message::user("persisted")]);
        persist_native_session(&manager, id, project.path(), &snapshot);

        let mut opts = io_free_opts();
        opts.session = SessionMode::Resume(id.into());
        let mut parts = prepare(&cfg, opts).await.unwrap();
        let provider: Arc<dyn LlmProvider> = Arc::new(CannedProvider);
        drop(assemble(&mut parts, &cfg, provider.clone()).unwrap());
        std::fs::remove_file(manager.presentation_path(id).unwrap()).unwrap();

        let error = match assemble(&mut parts, &cfg, provider) {
            Ok(_) => panic!("reassemble must reject an incomplete native aggregate"),
            Err(error) => error,
        };
        assert!(matches!(
            session_store_error(&error),
            SessionStoreError::NotFound { path }
                if path == &manager.presentation_path(id).unwrap()
        ));
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn external_snapshot_requires_a_complete_native_session_aggregate() {
        use jeikcode_capabilities::session::SessionStoreError;

        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let manager = SessionManager::for_project(project.path());

        let error = external_snapshot_prepare_error(
            &cfg,
            "missing-native",
            SessionSnapshot::new(vec![Message::user("external")]),
        )
        .await;
        assert!(matches!(
            session_store_error(&error),
            SessionStoreError::NotFound { path }
                if path == &manager.meta_path("missing-native").unwrap()
        ));
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn external_snapshot_must_match_the_canonical_native_snapshot() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let manager = SessionManager::for_project(project.path());
        let id = "divergent-external";
        let canonical = SessionSnapshot::new(vec![Message::user("canonical")]);
        persist_native_session(&manager, id, project.path(), &canonical);

        let error = external_snapshot_prepare_error(
            &cfg,
            id,
            SessionSnapshot::new(vec![Message::user("stale external")]),
        )
        .await;
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error
            .to_string()
            .contains("does not match the canonical native snapshot"));
        assert_eq!(manager.load_snapshot(id).unwrap(), canonical);
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn external_snapshot_accepts_a_matching_complete_native_aggregate() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let manager = SessionManager::for_project(project.path());
        let id = "matching-external";
        let canonical = SessionSnapshot::new(vec![Message::user("canonical")]);
        persist_native_session(&manager, id, project.path(), &canonical);

        let mut opts = io_free_opts();
        opts.session = SessionMode::ExternalSnapshot {
            id: id.into(),
            snapshot: canonical.clone(),
        };
        let parts = prepare(&cfg, opts).await.unwrap();
        assert_eq!(parts.session.unwrap().resume.as_ref(), Some(&canonical));
    }

    #[tokio::test]
    async fn capability_reprepare_inherits_runtime_continuity_handles() {
        let project = tempfile::tempdir().unwrap();
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let previous = prepare(&cfg, io_free_opts()).await.unwrap();
        previous
            .plan_mode
            .store(true, std::sync::atomic::Ordering::Release);
        previous.write_approval_grants.grant("edit_file");

        let mut candidate = prepare_with_plugin_hook_source_reusing_lease(
            &cfg,
            io_free_opts(),
            &crate::StaticPluginHookSource::default(),
            None,
            true,
            Some(Arc::clone(&previous.bash_runtime)),
        )
        .await
        .unwrap();
        assert!(!Arc::ptr_eq(&candidate.approval, &previous.approval));
        assert!(!Arc::ptr_eq(
            &candidate.write_approval_grants,
            &previous.write_approval_grants,
        ));

        candidate.inherit_runtime_continuity(&previous);

        assert!(Arc::ptr_eq(&candidate.approval, &previous.approval));
        assert!(Arc::ptr_eq(
            &candidate.mcp_plan_grants,
            &previous.mcp_plan_grants,
        ));
        assert!(Arc::ptr_eq(
            &candidate.write_approval_grants,
            &previous.write_approval_grants,
        ));
        assert!(Arc::ptr_eq(
            &candidate.bash_workspace_grants,
            &previous.bash_workspace_grants,
        ));
        assert!(Arc::ptr_eq(
            &candidate.sensitive_path_grants,
            &previous.sensitive_path_grants,
        ));
        assert!(candidate
            .plan_mode
            .load(std::sync::atomic::Ordering::Acquire));
        assert!(candidate.write_approval_grants.is_granted("edit_file"));
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn prepare_injects_checkpoint_only_for_persistent_sessions() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());

        let mut persistent = io_free_opts();
        persistent.session = SessionMode::Fresh;
        let parts = prepare(&cfg, persistent).await.unwrap();
        assert!(parts.compaction_checkpoint.is_some());
        let binding = parts.session.as_ref().unwrap();
        assert_eq!(
            binding.manager.read_meta(&binding.id).unwrap().owner,
            StorageOwner::Native
        );
        assert!(binding.manager.load_snapshot(&binding.id).is_ok());

        let ephemeral = prepare(&cfg, io_free_opts()).await.unwrap();
        assert!(ephemeral.compaction_checkpoint.is_none());
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn runtime_prepare_keeps_fresh_session_staged_until_publish() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let mut opts = io_free_opts();
        opts.session = SessionMode::Fresh;

        let mut parts =
            prepare_with_plugin_hooks_reusing_lease(&cfg, opts, Vec::new(), None, true, None)
                .await
                .unwrap();
        let binding = parts.session.as_ref().unwrap();
        assert!(binding.manager.read_meta(&binding.id).is_err());

        parts.publish_staged_session().unwrap();
        let binding = parts.session.as_ref().unwrap();
        let meta = binding.manager.read_meta(&binding.id).unwrap();
        assert_eq!(meta.owner, StorageOwner::Native);
        assert_eq!(meta.message_count, 0);
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn runtime_reprepare_reuses_injected_bash_runtime_state() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let bash_runtime = Arc::new(BashRuntimeState::new());

        let parts = prepare_with_plugin_hooks_reusing_lease(
            &cfg,
            io_free_opts(),
            Vec::new(),
            None,
            false,
            Some(Arc::clone(&bash_runtime)),
        )
        .await
        .unwrap();

        assert!(Arc::ptr_eq(&parts.bash_runtime, &bash_runtime));
    }

    /// Regression guard: two sessions in one process must NOT share a Bash registry.
    /// A shared registry let one session's Stop cancel the other session's foreground
    /// command (`[task was canceled by bash kill tool]`).
    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn distinct_prepares_isolate_bash_runtime_state_per_session() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let mut opts = io_free_opts();
        opts.session = SessionMode::Fresh;

        let a = prepare_with_plugin_hooks_reusing_lease(
            &cfg,
            opts.clone(),
            Vec::new(),
            None,
            true,
            None,
        )
        .await
        .unwrap();
        let b = prepare_with_plugin_hooks_reusing_lease(&cfg, opts, Vec::new(), None, true, None)
            .await
            .unwrap();

        assert!(
            !Arc::ptr_eq(&a.bash_runtime, &b.bash_runtime),
            "each runtime must own its own BashRuntimeState"
        );
        let a_sid = a
            .session
            .as_ref()
            .expect("fresh session binding")
            .id
            .clone();
        let b_sid = b
            .session
            .as_ref()
            .expect("fresh session binding")
            .id
            .clone();
        assert_ne!(a_sid, b_sid);
        assert_eq!(a.bash_runtime.session_id().as_deref(), Some(a_sid.as_str()));
        assert_eq!(b.bash_runtime.session_id().as_deref(), Some(b_sid.as_str()));
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn first_submit_seeds_provisional_title_and_message_count() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let mut opts = io_free_opts();
        opts.session = SessionMode::Fresh;

        let mut parts =
            prepare_with_plugin_hooks_reusing_lease(&cfg, opts, Vec::new(), None, true, None)
                .await
                .unwrap();
        let seeded = parts
            .publish_staged_session_with_first_input(Some("修复登录错误\n第二行"))
            .unwrap();
        assert_eq!(seeded.as_deref(), Some("修复登录错误"));
        let binding = parts.session.as_ref().unwrap();
        let meta = binding.manager.read_meta(&binding.id).unwrap();
        assert_eq!(meta.name, "修复登录错误");
        assert!(!meta.user_renamed);
        assert!(!meta.ai_named);
        assert_eq!(meta.message_count, 1);
        let snap = binding.manager.load_snapshot(&binding.id).unwrap();
        assert_eq!(snap.messages.len(), 1);
        assert_eq!(snap.messages[0].text, "修复登录错误\n第二行");
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn pinned_protocol_user_title_survives_first_submit_seed() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let mut cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        cfg.session_display_name = Some("alice_a".into());
        let mut opts = io_free_opts();
        opts.session = SessionMode::Draft {
            id: "draft-alice".into(),
        };

        let mut parts =
            prepare_with_plugin_hooks_reusing_lease(&cfg, opts, Vec::new(), None, true, None)
                .await
                .unwrap();
        let seeded = parts
            .publish_staged_session_with_first_input(Some("should not become title"))
            .unwrap();
        assert_eq!(seeded, None);
        let binding = parts.session.as_ref().unwrap();
        let meta = binding.manager.read_meta(&binding.id).unwrap();
        assert_eq!(meta.name, "alice_a");
        assert!(meta.user_renamed);
        assert_eq!(meta.message_count, 1);
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn prepare_rejects_a_second_binding_until_the_first_drops() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let snapshot = SessionSnapshot::new(vec![Message::user("persisted")]);
        let manager = SessionManager::for_project(project.path());
        persist_native_session(&manager, "same-session", project.path(), &snapshot);
        let opts = || {
            let mut opts = io_free_opts();
            opts.session = SessionMode::ExternalSnapshot {
                id: "same-session".into(),
                snapshot: snapshot.clone(),
            };
            opts
        };

        let first = prepare(&cfg, opts()).await.unwrap();
        let error = match prepare(&cfg, opts()).await {
            Ok(_) => panic!("a second binding must not own the same session"),
            Err(error) => error,
        };
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(matches!(
            error
                .get_ref()
                .and_then(|source| source.downcast_ref::<
                    jeikcode_capabilities::session::SessionStoreError,
                >()),
            Some(jeikcode_capabilities::session::SessionStoreError::SessionInUse {
                id,
                ..
            }) if id == "same-session"
        ));

        drop(first);
        prepare(&cfg, opts()).await.unwrap();
    }

    /// `prepare` loads a project `.hooks.json` and exposes the runner via
    /// `cc_external_hooks` (the handle `assemble` registers as a ToolMiddleware) AND
    /// pushes it onto the lifecycle `hooks`. With no hooks file, neither is registered —
    /// the zero-overhead common path. JEIKCODE_HOME is pinned to an empty temp dir so the
    /// user-level lookup can't pick up a real `~/.jeikcode/hooks.json` on the dev box.
    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn prepare_wires_cc_external_hooks_only_when_present() {
        let home = tempfile::tempdir().unwrap(); // empty → no user-level hooks
                                                 // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());

        // No project hooks → nothing wired.
        let bare = tempfile::tempdir().unwrap();
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", bare.path());
        let parts = prepare(&cfg, io_free_opts()).await.unwrap();
        assert!(
            parts.cc_external_hooks.is_none(),
            "no hooks.json ⇒ nothing registered"
        );
        let baseline_hooks = parts.hooks.len();

        // Project .hooks.json present → wired as the middleware handle AND a lifecycle hook.
        let proj = tempfile::tempdir().unwrap();
        std::fs::write(
            proj.path().join(".hooks.json"),
            r#"{"hooks":{"a":{"event":"PreToolUse","matcher":"bash","command":"echo hi"}}}"#,
        )
        .unwrap();
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", proj.path());
        let parts = prepare(&cfg, io_free_opts()).await.unwrap();
        assert!(
            parts.cc_external_hooks.is_some(),
            "project .hooks.json ⇒ wired"
        );
        assert_eq!(
            parts.hooks.len(),
            baseline_hooks + 1,
            "the CC runner is also pushed onto the lifecycle hook chain"
        );
    }

    /// A canned provider that reports usage then ends — enough for a telemetry
    /// decorator to fold a `TokenUsage` and emit one `LlmChat`.
    struct CannedProvider;
    #[async_trait::async_trait]
    impl LlmProvider for CannedProvider {
        fn model_name(&self) -> &str {
            "m"
        }
        async fn chat_stream(
            &self,
            _: &[Message],
            _: &[jeikcode_kernel::tool::ToolDef],
            _: &jeikcode_kernel::provider::ChatOptions,
        ) -> Result<
            futures::stream::BoxStream<'static, jeikcode_kernel::stream::StreamEvent>,
            jeikcode_kernel::stream::ProviderError,
        > {
            use jeikcode_kernel::stream::{StreamEvent, TokenUsage};
            let evs = vec![
                StreamEvent::TextDelta("looks good".into()),
                StreamEvent::Usage(TokenUsage {
                    prompt: 500,
                    completion: 30,
                    cached: 0,
                }),
                StreamEvent::Done { truncated: false },
            ];
            Ok(Box::pin(futures::stream::iter(evs)))
        }
    }

    /// Ensure the `code_review` tool is not mounted and review_provider slot is None.
    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn code_review_tool_is_unmounted() {
        let home = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());

        let proj = tempfile::tempdir().unwrap();
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", proj.path());

        let mut opts = io_free_opts();
        opts.review = true;
        let parts = prepare(&cfg, opts).await.unwrap();

        assert!(
            parts.review_provider.is_none(),
            "review slot must be None when tool is unmounted"
        );
    }

    /// Default sessions must not advertise the experimental `task` tool; an explicit
    /// env opt-in preserves the full dispatch path for stability testing.
    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    #[serial_test::serial(jeikcode_subagent_env)]
    async fn task_tool_is_opt_in_at_the_mount_boundary() {
        let home = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let _env = SubagentEnvGuard(std::env::var_os("JEIKCODE_SUBAGENT"));
        let proj = tempfile::tempdir().unwrap();
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", proj.path());

        std::env::remove_var("JEIKCODE_SUBAGENT");
        let mut parts = prepare(&cfg, io_free_opts()).await.unwrap();
        assert!(!parts.tool_names.contains(&"task".to_string()));
        assert!(parts.subagent_provider.is_none());
        let mounted = parts.mount();
        assert!(mounted.get("task").is_none());
        assert!(mounted.defs().iter().all(|def| def.name != "task"));

        std::env::set_var("JEIKCODE_SUBAGENT", "1");
        let mut opted_in = prepare(&cfg, io_free_opts()).await.unwrap();
        assert!(opted_in.tool_names.contains(&"task".to_string()));
        assert!(opted_in.subagent_provider.is_some());
        let mounted = opted_in.mount();
        assert!(mounted.get("task").is_some());
        assert!(mounted.defs().iter().any(|def| def.name == "task"));
    }

    /// Ensure subagent registries mount `code_explore` in explore and worker profiles.
    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    #[serial_test::serial(jeikcode_subagent_env)]
    async fn subagent_registry_mounts_code_explore() {
        let home = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let _env = SubagentEnvGuard(std::env::var_os("JEIKCODE_SUBAGENT"));
        std::env::set_var("JEIKCODE_SUBAGENT", "1");

        let proj = tempfile::tempdir().unwrap();
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", proj.path());

        let parts = prepare(&cfg, io_free_opts()).await.unwrap();
        assert!(
            parts.tool_names.contains(&"task".to_string()),
            "task tool must be registered in primary parts"
        );
        assert!(
            parts.subagent_provider.is_some(),
            "subagent provider slot must be present when subagent is enabled"
        );

        let bash_runtime = Arc::new(BashRuntimeState::child_isolated());
        let mut child_reg = ToolRegistry::new();
        register_coding_tools_with_vision_and_bash_state(&mut child_reg, false, bash_runtime);
        let codeintel_mode =
            jeikcode_capabilities::codeintel::CodeIntelMode::from_env_or_config(None, None);
        jeikcode_capabilities::codeintel::register_codeintel_tools_with_mode(
            &mut child_reg,
            &codeintel_mode,
        );

        let explore = child_reg.mount(&["read", "code_explore", "grep", "glob"]);
        let explore_defs = explore.defs();
        let defs: Vec<&str> = explore_defs.iter().map(|d| d.name.as_str()).collect();
        assert!(
            defs.contains(&"code_explore"),
            "explore subagent must have code_explore"
        );
        assert!(defs.contains(&"read"), "explore subagent must have read");
        assert!(defs.contains(&"grep"), "explore subagent must have grep");
        assert!(defs.contains(&"glob"), "explore subagent must have glob");

        // Mounted tools carry the REAL streamlined schema (glob 5 params, grep 9 params incl. priority, without require_prior_success):
        // `include_ignored` reaches subagents, while removed `include_sensitive`,
        // `include_logs`, and read-only `require_prior_success` stay absent from the advertised schema.
        for name in ["grep", "glob"] {
            let def = explore_defs
                .iter()
                .find(|d| d.name == name)
                .unwrap_or_else(|| panic!("{name} def missing"));
            let props = &def.parameters["properties"];
            assert!(
                props.get("include_ignored").is_some(),
                "{name} must expose include_ignored to subagents"
            );
            assert!(
                props.get("include_sensitive").is_none(),
                "{name} schema must not re-expose removed include_sensitive"
            );
            assert!(
                props.get("include_logs").is_none(),
                "{name} schema must not expose merged include_logs"
            );
            assert!(
                props.get("require_prior_success").is_none(),
                "{name} schema must not expose require_prior_success"
            );
            let expected_len = if name == "grep" { 9 } else { 5 };
            assert_eq!(
                props.as_object().map(|m| m.len()),
                Some(expected_len),
                "{name} must expose streamlined parameter count"
            );
        }

        let worker = child_reg.mount(&[
            "read",
            "code_explore",
            "edit",
            "write",
            "run_command",
            "grep",
            "glob",
        ]);
        let worker_mounted_defs = worker.defs();
        let worker_defs: Vec<&str> = worker_mounted_defs
            .iter()
            .map(|d| d.name.as_str())
            .collect();
        assert!(
            worker_defs.contains(&"code_explore"),
            "worker subagent must have code_explore"
        );
        assert!(
            worker_defs.contains(&"edit"),
            "worker subagent must have edit"
        );
        assert!(
            worker_defs.contains(&"write"),
            "worker subagent must have write"
        );
    }

    /// A `/login` or `/model` swap updates `cfg.model` and re-runs `assemble` ONLY
    /// (never `prepare`). The primary turn-level `TelemetryHook` must therefore be
    /// (re)built at `assemble` so its `LlmChat` envelope reports the CURRENTLY active
    /// model — not the value frozen at `prepare`. Regression guard for the v2 bug where
    /// a session that launched with no resolvable provider (model="" + the openai host
    /// default `api.openai.com`) kept mis-attributing every real post-login round.
    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn primary_telemetry_hook_tracks_model_swapped_at_assemble() {
        use jeikcode_kernel::agent::AutoRespond;
        let home = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());

        let (tel, captured) = jeikcode_telemetry::Telemetry::in_memory("test".into());
        let proj = tempfile::tempdir().unwrap();
        // Launched in onboarding mode: no resolvable provider ⇒ empty model at prepare.
        let mut cfg = CodingAgentConfig::new("k", "http://localhost", "", proj.path());
        cfg.telemetry = Some(tel);

        let mut parts = prepare(&cfg, io_free_opts()).await.unwrap();

        // /login resolves the real provider: cfg picks up the model, assemble re-runs.
        cfg.model = "swapped-model".to_string();
        let provider: Arc<dyn LlmProvider> = Arc::new(CannedProvider);
        let agent = assemble(&mut parts, &cfg, provider).unwrap();

        let _ = agent.run_to_completion("hi", AutoRespond::AllowAll).await;

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let records = captured.lock().await;
        let chat = records
            .iter()
            .find(|r| matches!(r.event, jeikcode_telemetry::Event::LlmChat { .. }))
            .expect("the primary turn must emit one LlmChat");
        assert_eq!(
            chat.envelope.model.as_deref(),
            Some("swapped-model"),
            "primary TelemetryHook must report the model active at assemble, not the prepare-time one"
        );
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn primary_runtime_mounts_configured_datalog_at_assemble() {
        use jeikcode_kernel::agent::AutoRespond;

        let home = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let project = tempfile::tempdir().unwrap();
        let datalog_root = home.path().join("custom-datalog");
        let mut cfg =
            CodingAgentConfig::new("k", "http://localhost", "logged-model", project.path());
        cfg.datalog.enabled = true;
        cfg.datalog.dir = Some(datalog_root.display().to_string());

        let mut parts = prepare(&cfg, io_free_opts()).await.unwrap();
        let provider: Arc<dyn LlmProvider> = Arc::new(CannedProvider);
        let agent = assemble(&mut parts, &cfg, provider).unwrap();
        let _ = agent
            .run_to_completion("record this turn", AutoRespond::AllowAll)
            .await;

        let project_dir = std::fs::read_dir(&datalog_root)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let files: Vec<_> = std::fs::read_dir(project_dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        let markdown = files
            .iter()
            .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("md"))
            .expect("turn markdown");
        let jsonl = files
            .iter()
            .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("jsonl"))
            .expect("per-round request jsonl");
        assert!(std::fs::read_to_string(markdown)
            .unwrap()
            .contains("**Response:**\nlooks good"));
        let request = std::fs::read_to_string(jsonl).unwrap();
        assert!(request.contains("\"model\":\"logged-model\""));
        assert!(request.contains("record this turn"));
    }

    #[tokio::test]
    #[serial_test::serial(jeikcode_home)]
    async fn snapshot_cost_attribution_tracks_model_swapped_at_assemble() {
        use jeikcode_kernel::agent::AutoRespond;

        let home = tempfile::tempdir().unwrap();
        // 线程级 home 覆盖（不再全局写 env）；并行测试互不干扰，且满足“解析一次”契约。
        let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
        let project = tempfile::tempdir().unwrap();
        let mut cfg = CodingAgentConfig::new("k", "http://localhost", "model-a", project.path());
        cfg.provider_name = "provider-a".into();

        let mut opts = io_free_opts();
        opts.session = SessionMode::Fresh;
        let mut parts = prepare(&cfg, opts).await.unwrap();
        let binding = parts.session.as_ref().unwrap();
        let manager = binding.manager.clone();
        let session_id = binding.id.clone();

        let provider: Arc<dyn LlmProvider> = Arc::new(CannedProvider);
        let first = assemble(&mut parts, &cfg, provider.clone()).unwrap();
        parts.publish_staged_session().unwrap();
        let _ = first
            .run_to_completion("first", AutoRespond::AllowAll)
            .await;

        cfg.provider_name = "provider-b".into();
        cfg.model = "model-b".into();
        let second = assemble(&mut parts, &cfg, provider).unwrap();
        let _ = second
            .run_to_completion("second", AutoRespond::AllowAll)
            .await;

        let report = jeikcode_capabilities::session::aggregate_session_cost(
            &manager.read_meta(&session_id).unwrap(),
        );
        assert_eq!(report.models.len(), 2);
        assert_eq!(report.models[0].provider_id, "provider-a");
        assert_eq!(report.models[0].model_id, "model-a");
        assert_eq!(report.models[1].provider_id, "provider-b");
        assert_eq!(report.models[1].model_id, "model-b");
    }

    /// Helper: run `prepare` with `opts.web = web_enabled` (all other optional capabilities
    /// OFF so the call is I/O-free) and return the registered tool names.
    async fn tool_names_for_test(web_enabled: bool) -> Vec<String> {
        let project = tempfile::tempdir().unwrap();
        let cfg = CodingAgentConfig::new("k", "http://localhost", "m", project.path());
        let mut opts = io_free_opts();
        opts.web = web_enabled;
        let parts = prepare(&cfg, opts).await.unwrap();
        parts.tool_names.clone()
    }

    /// Offline mode must drop `web_fetch` and `web_search` from the coding-path tool
    /// registry even when `opts.web` is `true` (the normal production setting).
    #[tokio::test]
    #[serial_test::serial(offline_verdict)]
    async fn offline_removes_web_tools_from_coding_registry() {
        use jeikcode_config::config::offline::{
            reset_offline_verdict_for_test, seed_offline_verdict, OfflineMode,
        };
        reset_offline_verdict_for_test();
        seed_offline_verdict(OfflineMode::On, None);

        let names = tool_names_for_test(true).await;
        assert!(
            !names.contains(&"web_fetch".to_string()),
            "web_fetch must be absent when offline; got: {names:?}"
        );
        assert!(
            !names.contains(&"web_search".to_string()),
            "web_search must be absent when offline; got: {names:?}"
        );

        reset_offline_verdict_for_test();
    }

    /// When online (the default), `opts.web = true` must still register both web tools
    /// (0-intrusion: behaviour is byte-identical to before this feature).
    #[tokio::test]
    #[serial_test::serial(offline_verdict)]
    async fn online_keeps_web_tools() {
        use jeikcode_config::config::offline::{
            reset_offline_verdict_for_test, seed_offline_verdict, OfflineMode,
        };
        reset_offline_verdict_for_test();
        seed_offline_verdict(OfflineMode::Off, None);

        let names = tool_names_for_test(true).await;
        assert!(
            names.contains(&"web_fetch".to_string()),
            "web_fetch must be present when online; got: {names:?}"
        );
        assert!(
            names.contains(&"web_search".to_string()),
            "web_search must be present when online; got: {names:?}"
        );

        reset_offline_verdict_for_test();
    }

    /// Unit-test the artifact wiring as `assemble` would build it:
    /// big tool result → preview+handle stored → read(path="artifact://...") retrieves full bytes.
    #[tokio::test]
    async fn artifact_wiring_store_middleware_and_read_roundtrip() {
        use jeikcode_capabilities::tools::{ArtifactMiddleware, ArtifactStore, ReadFileTool};
        use jeikcode_kernel::middleware::ToolMiddleware;
        use jeikcode_kernel::tool::Tool as _;
        use jeikcode_kernel::tool::{ToolContext, ToolResult};
        use tokio_util::sync::CancellationToken;

        let artifacts_tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(ArtifactStore::new(artifacts_tmp.path()));
        let mw = ArtifactMiddleware::new(store.clone());
        let reader = ReadFileTool::new(false).with_artifact_store(store.clone());

        // (a) a big result gets spilled and the content is replaced with a preview+handle
        let mut big = String::new();
        for i in 1..=1000 {
            big.push_str(&format!("Line {i}: dummy text for artifact payload\n"));
        }
        let mut result = ToolResult {
            call_id: "t1".into(),
            content: big.clone(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut result, None).await;
        assert!(
            result.content.len() < big.len(),
            "middleware must shorten the content"
        );
        assert!(
            result.content.contains("read(path=\"artifact://"),
            "middleware must embed read artifact hint"
        );

        // (b) artifact file exists on disk
        let id = jeikcode_capabilities::tools::artifact_id(big.as_bytes());
        let artifact_path = artifacts_tmp.path().join(&id);
        assert!(
            artifact_path.exists(),
            "artifact file must be present at {artifact_path:?}"
        );

        // (c) read retrieves the full bytes with line numbers
        let ctx = ToolContext {
            working_dir: artifacts_tmp.path().to_path_buf(),
            cancel: CancellationToken::new(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            requester: None,
        };
        let read_result = reader
            .execute(
                &format!("{{\"path\":\"artifact://{id}\",\"offset\":1,\"limit\":1000}}"),
                &ctx,
            )
            .await;
        assert!(
            !read_result.is_error,
            "read artifact must succeed: {}",
            read_result.content
        );
        assert!(
            read_result.content.contains("Line 1: dummy text"),
            "read content must start with the original content"
        );
        assert!(
            read_result.content.contains("1→Line 1: dummy text"),
            "read content must include line numbers"
        );
    }

    #[tokio::test]
    async fn reconcile_forked_snapshot_updates_all_workspace_scopes_and_migration_reminder() {
        let tmp = tempfile::tempdir().unwrap();
        let dir_a = tmp.path().join("proj-alpha");
        let dir_b = tmp.path().join("proj-beta");
        let dir_c = tmp.path().join("proj-gamma-no-agents");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::create_dir_all(&dir_c).unwrap();

        std::fs::write(dir_a.join("AGENTS.md"), "alpha-agent-rule").unwrap();
        std::fs::write(dir_b.join("AGENTS.md"), "beta-agent-rule").unwrap();

        std::fs::create_dir_all(dir_a.join(".jeikcode/skills/skill-alpha")).unwrap();
        std::fs::write(
            dir_a.join(".jeikcode/skills/skill-alpha/SKILL.md"),
            "---\nname: skill-alpha\ndescription: alpha skill\n---\nalpha body",
        )
        .unwrap();
        std::fs::create_dir_all(dir_b.join(".jeikcode/skills/skill-beta")).unwrap();
        std::fs::write(
            dir_b.join(".jeikcode/skills/skill-beta/SKILL.md"),
            "---\nname: skill-beta\ndescription: beta skill\n---\nbeta body",
        )
        .unwrap();

        let mem_a = jeikcode_capabilities::memory::MemoryStore::project(&dir_a);
        mem_a.append("alpha-secret-memory").unwrap();
        let mem_b = jeikcode_capabilities::memory::MemoryStore::project(&dir_b);
        mem_b.append("beta-project-memory").unwrap();

        std::fs::create_dir_all(dir_a.join(".jeikcode/prompts")).unwrap();
        std::fs::write(
            dir_a.join(".jeikcode/prompts/alpha_sys.md"),
            "alpha-workspace-system-prompt",
        )
        .unwrap();
        std::fs::write(
            dir_a.join(".jeikcode/prompts/alpha_usr.md"),
            "alpha-workspace-user-prompt",
        )
        .unwrap();
        std::fs::write(
            dir_a.join(".jeikcode/prompts/order.json"),
            serde_json::json!({
                "version": 1,
                "blocks": [
                    { "id": "ws-a-sys", "label": "alpha_sys", "role": "system", "kind": "custom", "enabled": true },
                    { "id": "ws-a-usr", "label": "alpha_usr", "role": "user", "kind": "custom", "enabled": true }
                ]
            })
            .to_string(),
        )
        .unwrap();

        std::fs::create_dir_all(dir_b.join(".jeikcode/prompts")).unwrap();
        std::fs::write(
            dir_b.join(".jeikcode/prompts/beta_sys.md"),
            "beta-workspace-system-prompt",
        )
        .unwrap();
        std::fs::write(
            dir_b.join(".jeikcode/prompts/beta_usr.md"),
            "beta-workspace-user-prompt",
        )
        .unwrap();
        std::fs::write(
            dir_b.join(".jeikcode/prompts/order.json"),
            serde_json::json!({
                "version": 1,
                "blocks": [
                    { "id": "ws-b-sys", "label": "beta_sys", "role": "system", "kind": "custom", "enabled": true },
                    { "id": "ws-b-usr", "label": "beta_usr", "role": "user", "kind": "custom", "enabled": true }
                ]
            })
            .to_string(),
        )
        .unwrap();

        let mut snapshot = SessionSnapshot::new(vec![
            Message::system("<environment>\n- Project working directory: `C:/old-alpha`.\n</environment>"),
            Message::system("alpha-workspace-system-prompt"),
            Message::synthetic_user("<available_skills>\n- skills:skill-alpha\n</available_skills>"),
            Message::synthetic_user("<mcp_server_instructions>\nold alpha mcp guide\n</mcp_server_instructions>"),
            Message::synthetic_user("<memory>\n# proj-alpha\n- alpha-secret-memory\n</memory>"),
            Message::synthetic_user("<project_instructions>\nalpha-agent-rule\n</project_instructions>"),
            Message::synthetic_user("<user_prompt name=\"alpha_usr\">\nalpha-workspace-user-prompt\n</user_prompt>"),
            Message::user("first task\n\n<system-reminder>\nCurrent session ID: ancestor-000\n</system-reminder>"),
            Message::assistant("done in alpha", Vec::new()),
        ]);

        // 1. 跨目录迁移到 B
        reconcile_forked_snapshot_for_workspace(
            &mut snapshot,
            &dir_b,
            "sid-beta-1",
            true,
            "deepseek-chat",
            None,
            true,
            &[],
            None,
            None,
        )
        .await;

        let joined_sys: String = snapshot
            .messages
            .iter()
            .filter(|m| m.role == Role::System)
            .map(|m| m.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let disp_b = jeikcode_capabilities::pathnorm::to_display(&dir_b);
        assert!(joined_sys.contains(&disp_b));
        assert!(joined_sys.contains("beta-workspace-system-prompt"));
        assert!(!joined_sys.contains("alpha-workspace-system-prompt"));
        assert!(!joined_sys.contains("C:/old-alpha"));

        let joined_syn: String = snapshot
            .messages
            .iter()
            .filter(|m| m.role == Role::User && m.synthetic)
            .map(|m| m.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined_syn.contains("skill-beta"));
        assert!(!joined_syn.contains("skill-alpha"));
        assert!(!joined_syn.contains("old alpha mcp guide"));
        assert!(joined_syn.contains("beta-project-memory"));
        assert!(!joined_syn.contains("alpha-secret-memory"));
        assert!(joined_syn.contains("beta-agent-rule"));
        assert!(!joined_syn.contains("alpha-agent-rule"));
        assert!(joined_syn.contains("beta-workspace-user-prompt"));
        assert!(!joined_syn.contains("alpha-workspace-user-prompt"));

        let first_real = snapshot
            .messages
            .iter()
            .find(|m| m.role == Role::User && !m.synthetic)
            .unwrap();
        assert!(!first_real.text.contains("ancestor-000"));
        assert!(first_real.text.contains("Current session ID: sid-beta-1"));

        let last = snapshot.messages.last().unwrap();
        assert_eq!(last.role, Role::User);
        assert!(last.synthetic);
        assert_eq!(
            last.internal_origin.as_deref(),
            Some(WORKSPACE_MIGRATED_ORIGIN)
        );
        assert!(last.text.starts_with("<system-reminder>"));
        assert!(last
            .text
            .contains("The user has switched this session to a new working directory."));
        assert!(!last.text.contains(&disp_b));
        assert!(!last.text.contains("sid-beta-1"));

        // 2. 尚未发新消息前再次迁移到无 AGENTS.md 的 C：替换唯一迁移提醒并清空旧 AGENTS/prompts
        reconcile_forked_snapshot_for_workspace(
            &mut snapshot,
            &dir_c,
            "sid-gamma-2",
            true,
            "deepseek-chat",
            None,
            true,
            &[],
            None,
            None,
        )
        .await;
        let migration_count = snapshot
            .messages
            .iter()
            .filter(|m| m.internal_origin.as_deref() == Some(WORKSPACE_MIGRATED_ORIGIN))
            .count();
        assert_eq!(
            migration_count, 1,
            "consecutive migrations before next turn keep single reminder"
        );
        assert!(!snapshot
            .messages
            .iter()
            .any(|m| m.text.contains("beta-agent-rule")));
        assert!(!snapshot
            .messages
            .iter()
            .any(|m| m.text.contains("beta-workspace-user-prompt")));
        let tail_after = snapshot.messages.last().unwrap();
        assert!(tail_after
            .text
            .contains("The user has switched this session to a new working directory."));
        assert!(!tail_after.text.contains("sid-gamma-2"));

        // 3. 同目录复制/移动（dir_changed = false）不新增任何幽灵迁移提醒
        let before_same = snapshot.messages.len();
        reconcile_forked_snapshot_for_workspace(
            &mut snapshot,
            &dir_c,
            "sid-gamma-copy",
            false,
            "deepseek-chat",
            None,
            true,
            &[],
            None,
            None,
        )
        .await;
        assert_eq!(snapshot.messages.len(), before_same);
        assert!(!snapshot
            .messages
            .last()
            .unwrap()
            .text
            .contains("sid-gamma-copy"));
        let first_real_after_same = snapshot
            .messages
            .iter()
            .find(|m| m.role == Role::User && !m.synthetic)
            .unwrap();
        assert!(first_real_after_same
            .text
            .contains("Current session ID: sid-gamma-copy"));
    }

    #[test]
    fn child_isolated_bash_runtime_rejects_parent_coordinator_binding() {
        let isolated = Arc::new(BashRuntimeState::child_isolated());
        let coord = Arc::new(jeikcode_kernel::task_coordinator::TaskCoordinator::new());
        isolated.attach_coordinator(coord);
        isolated.bind_session("parent-session-should-ignore");
        assert!(isolated.coordinator().is_none());
        assert!(isolated.session_id().is_none());
    }
}
