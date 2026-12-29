//! Daemon entry points for the unified native [`jeikcode_coding::CodingRuntime`].

use jeikcode_capabilities::tools::bash_runtime::BashRuntimeState;
use jeikcode_coding::config::CodingAgentConfig;
use jeikcode_coding::parts::{PrepareOptions, SessionMode};
use jeikcode_coding::runtime::CodingRuntimeEvent;
use jeikcode_coding::CodingRuntimeConfig;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::{mpsc, watch};

pub(crate) type SharedSessionBashRuntimes = Arc<Mutex<HashMap<String, Arc<BashRuntimeState>>>>;

static DAEMON_BOOT_ID: OnceLock<String> = OnceLock::new();
static SHARED_SESSION_BASH_RUNTIMES: OnceLock<SharedSessionBashRuntimes> = OnceLock::new();
static SHARED_SESSION_BASH_LAST_TOUCH: OnceLock<Mutex<HashMap<String, std::time::Instant>>> =
    OnceLock::new();

fn shared_session_bash_last_touch() -> &'static Mutex<HashMap<String, std::time::Instant>> {
    SHARED_SESSION_BASH_LAST_TOUCH.get_or_init(|| Mutex::new(HashMap::new()))
}

fn touch_session_bash_runtime(session_id: &str) {
    if let Ok(mut map) = shared_session_bash_last_touch().try_lock() {
        map.insert(session_id.to_string(), std::time::Instant::now());
    }
}

/// 记录当前进程启动批次 `boot_id`（优先由 `start_server` 显式注入）。
///
/// 关键：同一进程里 TUI 可能先在 `start_server` 之前就创建了 runtime 并写进
/// task ledger；若这里后来用新的 UUID 覆盖，daemon 的 `/sessions/:id/tasks`
/// 对账会把仍在运行的 TUI 任务误判成旧 daemon 遗留。因此首次初始化后必须复用。
/// 宿主在创建首个 runtime 时必须通过 `daemon_boot_id()` 注入 `PrepareOptions`，
/// 让 TUI runtime 与后续进程内 `/webui` server 共享同一个 boot id。
pub(crate) fn init_daemon_boot_id(id: &str) -> String {
    let trimmed = id.trim();
    if !trimmed.is_empty() {
        let _ = DAEMON_BOOT_ID.set(trimmed.to_string());
    }
    daemon_boot_id()
}

/// 按会话创建者判定是否挂载 `request_user_input`：
/// API 端点创建的会话（`SessionOrigin::Protocol`）无论从哪个入口恢复或续聊都定死卸载；
/// 其他来源（WebUI/TUI `Manual`、新建会话、`Scheduled`）保持挂载，
/// 仍与进程级 `--yolo` / `JEIKCODE_REQUEST_USER_INPUT` 总开关叠加。
pub(crate) fn session_allows_request_user_input(
    working_dir: &std::path::Path,
    session: &SessionMode,
) -> bool {
    let session_id = match session {
        SessionMode::Resume(id) | SessionMode::ExternalSnapshot { id, .. } => id.as_str(),
        SessionMode::Draft { .. } | SessionMode::Fresh | SessionMode::Disabled => return true,
    };
    jeikcode_capabilities::session::SessionManager::for_project(working_dir)
        .read_meta(session_id)
        .map(|meta| meta.origin != jeikcode_capabilities::session::SessionOrigin::Protocol)
        .unwrap_or(true)
}

/// 构造统一的原生 runtime `PrepareOptions`，确保 TUI 初始 runtime、`/resume` 恢复 runtime
/// 与 daemon server 共享同一套 `daemon_boot_id`、`rate_limit_source` 与插件技能目录注入逻辑。
pub fn native_prepare_options(
    session: SessionMode,
    working_dir: &std::path::Path,
    mcp: bool,
    shared_mcp_registry: Option<Arc<jeikcode_capabilities::mcp::McpRegistry>>,
    reuse_bash_runtime: Option<Arc<BashRuntimeState>>,
    review: bool,
) -> PrepareOptions {
    let request_user_input = session_allows_request_user_input(working_dir, &session);
    PrepareOptions {
        request_user_input,
        session,
        skill_dirs: None,
        plugin_skill_dirs: crate::gather_plugin_skill_dirs_for(working_dir),
        mcp,
        shared_mcp_registry,
        memory: true,
        web: true,
        review,
        rate_limit_source: Some(crate::coding_plan_rate_limit_source()),
        reuse_bash_runtime,
        daemon_boot_id: Some(daemon_boot_id()),
        replay_pending_resume_prompt: true,
    }
}

/// 返回当前进程级稳定的 `boot_id`。
pub fn daemon_boot_id() -> String {
    DAEMON_BOOT_ID
        .get_or_init(|| uuid::Uuid::new_v4().to_string())
        .clone()
}

/// 进程级按 `session_id` 复用的 `BashRuntimeState` 注册表（供 `/chat`、`/v1/*`、`/live` 与 REST 任务接口共享）。
pub(crate) fn shared_session_bash_runtimes() -> &'static SharedSessionBashRuntimes {
    SHARED_SESSION_BASH_RUNTIMES.get_or_init(|| Arc::new(Mutex::new(HashMap::new())))
}

/// 获取或创建指定会话的跨回合 `BashRuntimeState`。
pub(crate) fn get_or_create_shared_bash_runtime(session_id: &str) -> Arc<BashRuntimeState> {
    touch_session_bash_runtime(session_id);
    let mut map = shared_session_bash_runtimes()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    Arc::clone(
        map.entry(session_id.to_string())
            .or_insert_with(|| Arc::new(BashRuntimeState::new())),
    )
}

/// 仅查询指定会话当前已登记的 `BashRuntimeState`（不新建）。
pub(crate) fn peek_shared_bash_runtime(session_id: &str) -> Option<Arc<BashRuntimeState>> {
    let found = shared_session_bash_runtimes()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(session_id)
        .cloned();
    if found.is_some() {
        touch_session_bash_runtime(session_id);
    }
    found
}

/// 从注册表中移除并彻底终止指定会话的所有后台进程（仅用于删除会话 / 清空项目）。
pub(crate) fn remove_and_cancel_session_bash_runtime(session_id: &str) {
    let removed = shared_session_bash_runtimes()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(session_id);
    if let Ok(mut touch) = shared_session_bash_last_touch().lock() {
        touch.remove(session_id);
    }
    if let Some(state) = removed {
        state.cancel_all_live_bash();
    }
}

/// 回收闲置且无任何活跃子进程/外部强引用的会话级 `BashRuntimeState`。
pub(crate) fn sweep_idle_session_bash_runtimes(ttl: std::time::Duration) -> usize {
    let now = std::time::Instant::now();
    let mut map = match shared_session_bash_runtimes().try_lock() {
        Ok(guard) => guard,
        Err(_) => return 0,
    };
    let mut touch = match shared_session_bash_last_touch().try_lock() {
        Ok(guard) => guard,
        Err(_) => return 0,
    };
    let expired: Vec<String> = map
        .iter()
        .filter(|(sid, state)| {
            Arc::strong_count(state) == 1
                && state.live_process_count() == 0
                && state.active_background_tasks().is_empty()
                && touch
                    .get(*sid)
                    .is_some_and(|last| now.duration_since(*last) >= ttl)
        })
        .map(|(sid, _)| sid.clone())
        .collect();
    let mut evicted = 0usize;
    for sid in expired {
        map.remove(&sid);
        touch.remove(&sid);
        evicted += 1;
    }
    if map.is_empty() && map.capacity() > 0 {
        map.shrink_to_fit();
    }
    touch.retain(|sid, _| map.contains_key(sid));
    evicted
}

/// 无阻塞采集会话级 `BashRuntimeState` 注册表计数（供 `perf_trace` 排查常驻内存）。
pub(crate) fn session_bash_runtime_stats_json(
    runtimes: &SharedSessionBashRuntimes,
) -> serde_json::Value {
    match runtimes.try_lock() {
        Ok(guard) => {
            let with_live_bash = guard
                .values()
                .filter(|state| state.live_process_count() > 0)
                .count();
            serde_json::json!({
                "total": guard.len(),
                "with_live_bash": with_live_bash,
            })
        }
        Err(_) => serde_json::Value::Null,
    }
}

/// Convert the shared runtime configuration into the native coding-agent config.
pub fn coding_config_from_runtime(cfg: &CodingRuntimeConfig) -> CodingAgentConfig {
    cfg.agent_config()
}

fn map_lease_error(
    error: jeikcode_capabilities::session::SessionStoreError,
) -> jeikcode_coding::RuntimeStartError {
    match error {
        jeikcode_capabilities::session::SessionStoreError::SessionInUse { id, .. } => {
            jeikcode_coding::RuntimeStartError::SessionInUse { id }
        }
        other => jeikcode_coding::RuntimeStartError::Prepare(std::io::Error::from(other)),
    }
}

pub async fn start_native_runtime(
    cfg: CodingRuntimeConfig,
) -> Result<(jeikcode_coding::CodingRuntime, CodingAgentConfig), jeikcode_coding::RuntimeStartError>
{
    start_native_runtime_with_session(cfg, SessionMode::Fresh).await
}

pub async fn start_native_runtime_with_session(
    cfg: CodingRuntimeConfig,
    session: SessionMode,
) -> Result<(jeikcode_coding::CodingRuntime, CodingAgentConfig), jeikcode_coding::RuntimeStartError>
{
    start_native_runtime_with_session_bootstrap(
        cfg,
        session,
        jeikcode_coding::ProviderBootstrap::Required,
        None,
    )
    .await
}

async fn start_native_runtime_with_session_bootstrap(
    cfg: CodingRuntimeConfig,
    session: SessionMode,
    bootstrap: jeikcode_coding::ProviderBootstrap,
    image_preprocessor: Option<std::sync::Arc<dyn jeikcode_coding::ImagePreprocessor>>,
) -> Result<(jeikcode_coding::CodingRuntime, CodingAgentConfig), jeikcode_coding::RuntimeStartError>
{
    let coding_cfg = coding_config_from_runtime(&cfg);
    let allow_inflight_replay = !matches!(&session, SessionMode::ExternalSnapshot { .. });
    let (session, imported_lease) = match session {
        SessionMode::Resume(id) => {
            let manager = jeikcode_capabilities::session::SessionManager::for_project(
                &coding_cfg.working_dir,
            );
            let lease = manager.acquire_lease(&id).map_err(map_lease_error)?;
            crate::legacy_convert::converge_session(&manager, &lease).map_err(|error| {
                jeikcode_coding::RuntimeStartError::Prepare(std::io::Error::other(error))
            })?;
            (SessionMode::Resume(id), Some(lease))
        }
        SessionMode::ExternalSnapshot { id, snapshot } => {
            let manager = jeikcode_capabilities::session::SessionManager::for_project(
                &coding_cfg.working_dir,
            );
            let lease = manager.acquire_lease(&id).map_err(map_lease_error)?;
            use jeikcode_capabilities::session::SessionRepo;
            let has_existing = manager.has_existing_session(&id);
            if has_existing {
                crate::legacy_convert::converge_session(&manager, &lease).map_err(|error| {
                    jeikcode_coding::RuntimeStartError::Prepare(std::io::Error::other(error))
                })?;
                // If the durable aggregate was published as session-<uuid> before
                // the API title was applied (or still looks like a placeholder),
                // pin the client `user` / default title now so auto-name cannot
                // overwrite it with the first prompt.
                if let Some(title) = cfg
                    .session_display_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                {
                    if let Ok(view) = manager.load_native_session(&id) {
                        let needs_title = !view.meta.user_renamed
                            || jeikcode_capabilities::session::SessionMeta::name_needs_fallback(
                                &view.meta.name,
                                &view.meta.id,
                            );
                        if needs_title && view.meta.name != title {
                            // `rename` sets name + user_renamed without CAS issues.
                            let _ = manager.rename(&id, title);
                        }
                    }
                    // Pin the immutable protocol key even when the display name
                    // was already correct (legacy sessions predate this field).
                    let _ = manager.update_meta(&id, |meta| {
                        if meta.protocol_key.is_none() {
                            meta.protocol_key = Some(title.to_string());
                        }
                    });
                }
            } else {
                let now = jeikcode_capabilities::session::now_ms();
                let mut meta = jeikcode_capabilities::session::SessionMeta::new(
                    &id,
                    coding_cfg.working_dir.to_string_lossy(),
                    now,
                );
                meta.owner = jeikcode_capabilities::session::StorageOwner::Native;
                // OpenAI/Anthropic compat: name new sessions from the client `user`
                // (user_title) so later requests can resume by the same title.
                if let Some(title) = cfg
                    .session_display_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                {
                    meta.name = title.to_string();
                    meta.user_renamed = true;
                    meta.protocol_key = Some(title.to_string());
                    meta.origin = jeikcode_capabilities::session::SessionOrigin::Protocol;
                }
                meta.message_count = u32::try_from(snapshot.messages.len()).map_err(|_| {
                    jeikcode_coding::RuntimeStartError::Prepare(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "external snapshot has too many messages",
                    ))
                })?;
                manager
                    .commit_native_import(
                        &lease,
                        Some(&snapshot),
                        Some(&jeikcode_capabilities::session::PresentationFile::default()),
                        &meta,
                    )
                    .map_err(|error| {
                        jeikcode_coding::RuntimeStartError::Prepare(std::io::Error::from(error))
                    })?;
            }
            (SessionMode::Resume(id), Some(lease))
        }
        other => (other, None),
    };
    let reuse_bash_runtime = match &session {
        SessionMode::Resume(id)
        | SessionMode::Draft { id, .. }
        | SessionMode::ExternalSnapshot { id, .. } => Some(get_or_create_shared_bash_runtime(id)),
        SessionMode::Fresh | SessionMode::Disabled => None,
    };
    let mut prepare = native_prepare_options(
        session,
        &cfg.working_dir,
        cfg.mcp,
        cfg.shared_mcp_registry.clone(),
        reuse_bash_runtime,
        true,
    );
    prepare.replay_pending_resume_prompt = allow_inflight_replay;
    let start = jeikcode_coding::CodingRuntimeStart {
        agent: coding_cfg.clone(),
        prepare,
        provider_factory: crate::coding_provider_factory(),
        plugin_hooks: crate::installed_plugin_hook_source(),
        // Daemon callers keep this `None` because live_api preprocesses upstream.
        // The TUI session-switch path injects the same preprocessor as its initial
        // runtime, so `/resume` does not silently lose image recognition.
        image_preprocessor,
    };
    let runtime = match imported_lease {
        Some(lease) => {
            jeikcode_coding::CodingRuntime::start_with_session_lease(start, bootstrap, lease)
                .await?
        }
        None => jeikcode_coding::CodingRuntime::start_with_bootstrap(start, bootstrap).await?,
    };
    Ok((runtime, coding_cfg))
}

/// Start a restored runtime asynchronously while immediately returning its native
/// command and event channels to the TUI session-switch path.
pub fn spawn_native_runtime_for_session_deferred(
    cfg: CodingRuntimeConfig,
    id: String,
    snapshot: jeikcode_kernel::message::SessionSnapshot,
) -> (
    mpsc::UnboundedSender<jeikcode_coding::DriverCommand>,
    mpsc::UnboundedReceiver<jeikcode_coding::SequencedRuntimeEvent>,
    watch::Receiver<jeikcode_coding::DeferredRuntimeState>,
) {
    spawn_native_runtime_for_session_deferred_with_preprocessor(cfg, id, snapshot, None)
}

/// Deferred restored-runtime constructor for drivers that own image preprocessing.
/// Daemon/live callers use [`spawn_native_runtime_for_session_deferred`]; the local
/// TUI injects its VL adapter so a session replacement preserves the initial runtime's
/// image-input behavior.
pub fn spawn_native_runtime_for_session_deferred_with_preprocessor(
    cfg: CodingRuntimeConfig,
    id: String,
    snapshot: jeikcode_kernel::message::SessionSnapshot,
    image_preprocessor: Option<std::sync::Arc<dyn jeikcode_coding::ImagePreprocessor>>,
) -> (
    mpsc::UnboundedSender<jeikcode_coding::DriverCommand>,
    mpsc::UnboundedReceiver<jeikcode_coding::SequencedRuntimeEvent>,
    watch::Receiver<jeikcode_coding::DeferredRuntimeState>,
) {
    let (control_tx, mut control_rx) = mpsc::unbounded_channel();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (state_tx, state_rx) = watch::channel(jeikcode_coding::DeferredRuntimeState::Starting);
    tokio::spawn(async move {
        let mut output_sequence = 0u64;
        let send_event =
            |event_tx: &mpsc::UnboundedSender<jeikcode_coding::SequencedRuntimeEvent>,
             output_sequence: &mut u64,
             generation: u64,
             event: CodingRuntimeEvent| {
                let result = event_tx.send(jeikcode_coding::SequencedRuntimeEvent {
                    generation,
                    sequence: *output_sequence,
                    event,
                });
                *output_sequence = output_sequence.wrapping_add(1);
                result
            };
        let working_dir = cfg.working_dir.clone();
        let session_id = id.clone();
        let bootstrap = if cfg.model.is_empty() {
            jeikcode_coding::ProviderBootstrap::Unavailable(
                jeikcode_coding::ProviderUnavailableReason::NotConfigured,
            )
        } else {
            jeikcode_coding::ProviderBootstrap::RecoverAuthentication
        };
        let session_mode = {
            let manager =
                jeikcode_capabilities::session::SessionManager::for_project(&cfg.working_dir);
            use jeikcode_capabilities::session::SessionRepo;
            let has_existing = manager.has_existing_session(&id);
            if snapshot.messages.is_empty() && !has_existing {
                // TUI/WebUI `/new` draft: do not write an empty catalog row.
                // 草稿槽中的思考档位随 Draft 模式带入 staged meta，首轮落盘即持久化。
                let (reasoning_effort, thinking_budget) =
                    crate::native_live::get_session_draft_effort(&id).unwrap_or((None, None));
                SessionMode::Draft {
                    id,
                    reasoning_effort,
                    thinking_budget,
                }
            } else {
                SessionMode::ExternalSnapshot { id, snapshot }
            }
        };
        let runtime = start_native_runtime_with_session_bootstrap(
            cfg,
            session_mode,
            bootstrap,
            image_preprocessor,
        )
        .await;
        let (runtime, _) = match runtime {
            Ok(runtime) => {
                let _ = crate::native_live::take_session_draft_effort(&session_id);
                runtime
            }
            Err(error)
                if matches!(
                    error,
                    jeikcode_coding::RuntimeStartError::SessionInUse { .. }
                ) || error.to_string().contains("already in use") =>
            {
                if let Some(handle) =
                    crate::native_live::wait_for_existing_runner_handle(&session_id).await
                {
                    state_tx
                        .send_replace(jeikcode_coding::DeferredRuntimeState::Ready(handle.clone()));
                    let reg =
                        jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
                    let _ = reg.open_or_attach(session_id.clone(), working_dir.clone());
                    let _ = reg.bind_handle(&session_id, handle.clone(), None);
                    if let Ok((_, mut rx)) = reg.subscribe(&session_id, None) {
                        loop {
                            tokio::select! {
                                control = control_rx.recv() => {
                                    match control {
                                        None | Some(jeikcode_coding::DriverCommand::Shutdown) => {
                                            return;
                                        }
                                        Some(control) => {
                                            let _ = handle.dispatch(control);
                                        }
                                    }
                                }
                                seq = rx.recv() => match seq {
                                    Ok(sequenced) => {
                                        if let Some(event) = sequenced.runtime {
                                            if send_event(
                                                &event_tx,
                                                &mut output_sequence,
                                                sequenced.generation,
                                                event,
                                            )
                                            .is_err()
                                            {
                                                return;
                                            }
                                        }
                                    }
                                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                        while let Some(control) = control_rx.recv().await {
                                            if matches!(
                                                control,
                                                jeikcode_coding::DriverCommand::Shutdown
                                            ) {
                                                return;
                                            }
                                            let _ = handle.dispatch(control);
                                        }
                                        return;
                                    }
                                },
                            }
                        }
                    }
                    while let Some(control) = control_rx.recv().await {
                        if matches!(control, jeikcode_coding::DriverCommand::Shutdown) {
                            return;
                        }
                        let _ = handle.dispatch(control);
                    }
                    return;
                }
                let message = error.to_string();
                state_tx.send_replace(jeikcode_coding::DeferredRuntimeState::Failed(
                    message.clone(),
                ));
                let _ = send_event(
                    &event_tx,
                    &mut output_sequence,
                    0,
                    CodingRuntimeEvent::Agent(jeikcode_kernel::event::AgentEvent::Error {
                        message: message.clone(),
                        http_status: None,
                        code: None,
                    }),
                );
                while let Some(control) = control_rx.recv().await {
                    if matches!(control, jeikcode_coding::DriverCommand::Shutdown) {
                        break;
                    }
                    let _ = send_event(
                        &event_tx,
                        &mut output_sequence,
                        0,
                        CodingRuntimeEvent::Agent(jeikcode_kernel::event::AgentEvent::Error {
                            message: format!("runtime unavailable: {message}"),
                            http_status: None,
                            code: None,
                        }),
                    );
                }
                return;
            }
            Err(error) => {
                let message = error.to_string();
                state_tx.send_replace(jeikcode_coding::DeferredRuntimeState::Failed(
                    message.clone(),
                ));
                let _ = send_event(
                    &event_tx,
                    &mut output_sequence,
                    0,
                    CodingRuntimeEvent::Agent(jeikcode_kernel::event::AgentEvent::Error {
                        message: message.clone(),
                        http_status: None,
                        code: None,
                    }),
                );
                while let Some(control) = control_rx.recv().await {
                    if matches!(control, jeikcode_coding::DriverCommand::Shutdown) {
                        break;
                    }
                    let _ = send_event(
                        &event_tx,
                        &mut output_sequence,
                        0,
                        CodingRuntimeEvent::Agent(jeikcode_kernel::event::AgentEvent::Error {
                            message: format!("runtime unavailable: {message}"),
                            http_status: None,
                            code: None,
                        }),
                    );
                }
                return;
            }
        };
        let jeikcode_coding::CodingRuntime {
            handle,
            mut events,
            task,
            ..
        } = runtime;
        state_tx.send_replace(jeikcode_coding::DeferredRuntimeState::Ready(handle.clone()));
        {
            let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
            let _ = reg.open_or_attach(session_id.clone(), working_dir);
            let _ = reg.bind_handle(&session_id, handle.clone(), None);
        }
        loop {
            tokio::select! {
                control = control_rx.recv() => {
                    let Some(control) = control else {
                        let _ = handle.shutdown().await;
                        break;
                    };
                    let event = match control {
                        jeikcode_coding::DriverCommand::UndoToPrompt(nth) => Some(
                            CodingRuntimeEvent::UndoFinished(handle.undo_to_prompt(nth).await),
                        ),
                        jeikcode_coding::DriverCommand::RefreshContextStats => Some(
                            CodingRuntimeEvent::ContextStatsRefreshed(handle.context_stats().await),
                        ),
                        jeikcode_coding::DriverCommand::RestoreSnapshotCorrelated {
                            snapshot,
                            correlation_id,
                        } => {
                            let result = async {
                                handle.restore_snapshot(snapshot).await?;
                                handle.snapshot().await
                            }
                            .await;
                            Some(CodingRuntimeEvent::SnapshotRestoreFinished {
                                correlation_id,
                                result,
                            })
                        }
                        jeikcode_coding::DriverCommand::ReloadProvider(next) => Some(
                            CodingRuntimeEvent::ProviderReloadFinished(
                                handle.reassemble_provider(next).await,
                            ),
                        ),
                        jeikcode_coding::DriverCommand::DeactivateProvider(reason) => Some(
                            CodingRuntimeEvent::ProviderDeactivationFinished(
                                handle.deactivate_provider(reason).await,
                            ),
                        ),
                        control => {
                            if let Err(error) = handle.dispatch(control) {
                                let _ = send_event(
                                    &event_tx,
                                    &mut output_sequence,
                                    handle.status().generation,
                                    CodingRuntimeEvent::Agent(jeikcode_kernel::event::AgentEvent::Error {
                                        message: error.to_string(),
                                        http_status: None,
                                        code: None,
                                    }),
                                );
                            }
                            None
                        }
                    };
                    if let Some(event) = event {
                        let _ = send_event(
                            &event_tx,
                            &mut output_sequence,
                            handle.status().generation,
                            event,
                        );
                    }
                }
                event = events.recv() => match event {
                    Some(event) => {
                        if send_event(
                            &event_tx,
                            &mut output_sequence,
                            event.generation,
                            event.event,
                        ).is_err() {
                            let _ = handle.shutdown().await;
                            break;
                        }
                    }
                    None => break,
                }
            }
        }
        let _ = task.await;
    });
    (control_tx, event_rx, state_rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_boot_id_is_stable_after_late_start_server_init() {
        let first = daemon_boot_id();
        let after = init_daemon_boot_id("late-daemon-boot");
        assert_eq!(
            after, first,
            "late daemon init must reuse the process boot id"
        );
        assert_eq!(daemon_boot_id(), first);
    }

    struct RecordingImagePreprocessor {
        called: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    #[async_trait::async_trait]
    impl jeikcode_coding::ImagePreprocessor for RecordingImagePreprocessor {
        async fn preprocess(
            &self,
            text: String,
            _images: Vec<jeikcode_coding::ImageContent>,
            _active_model: String,
            _supports_vision: bool,
            _session_id: Option<String>,
        ) -> (
            jeikcode_coding::UserInput,
            Option<jeikcode_coding::VisionNotice>,
        ) {
            self.called
                .store(true, std::sync::atomic::Ordering::Release);
            (
                jeikcode_coding::UserInput {
                    id: None,
                    text: format!("recognized: {text}"),
                    images: Vec::new(),
                    display_text: None,
                },
                None,
            )
        }
    }

    struct ScopedHome {
        _lock: std::sync::MutexGuard<'static, ()>,
        _dir: tempfile::TempDir,
        /// Thread-local home override instead of `set_var("JEIKCODE_HOME")`:
        /// runtime env stays constant, which is what the resolved-once config
        /// home depends on (see `Config::config_dir`).
        _home: jeikcode_config::test_util::IsolatedHome,
    }

    impl ScopedHome {
        pub(crate) fn new() -> Self {
            let lock = crate::jeikcode_home_test_lock()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let dir = tempfile::tempdir().unwrap();
            let home = jeikcode_config::test_util::IsolatedHome::at(dir.path());
            Self {
                _lock: lock,
                _dir: dir,
                _home: home,
            }
        }
    }

    #[tokio::test]
    async fn deferred_runtime_publishes_authoritative_awaiting_provider_handle() {
        let _home = ScopedHome::new();
        let working_dir = tempfile::tempdir().unwrap();
        let config = jeikcode_config::config::Config::default();
        let cfg = CodingRuntimeConfig::from_config(&config, working_dir.path(), None, false, true);
        let (control_tx, mut event_rx, mut state_rx) = spawn_native_runtime_for_session_deferred(
            cfg,
            "deferred-test".into(),
            jeikcode_kernel::message::SessionSnapshot::new(Vec::new()),
        );
        let _: &mut mpsc::UnboundedReceiver<jeikcode_coding::SequencedRuntimeEvent> = &mut event_rx;

        tokio::time::timeout(std::time::Duration::from_secs(5), state_rx.changed())
            .await
            .unwrap()
            .unwrap();
        let state = state_rx.borrow().clone();
        let jeikcode_coding::DeferredRuntimeState::Ready(handle) = state else {
            panic!("deferred runtime did not publish a ready handle");
        };
        assert_eq!(
            handle.status().phase,
            jeikcode_coding::RuntimePhase::AwaitingProvider
        );

        control_tx
            .send(jeikcode_coding::DriverCommand::Shutdown)
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), control_tx.closed())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn deferred_tui_resume_keeps_image_preprocessor() {
        let _home = ScopedHome::new();
        let working_dir = tempfile::tempdir().unwrap();
        let config = jeikcode_config::config::Config::default();
        let mut cfg =
            CodingRuntimeConfig::from_config(&config, working_dir.path(), None, false, true);
        cfg.provider_name = "main".into();
        cfg.api_key = "test".into();
        cfg.base_url = "http://127.0.0.1:9/v1".into();
        cfg.model = "glm-5.2".into();
        let called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let preprocessor = std::sync::Arc::new(RecordingImagePreprocessor {
            called: called.clone(),
        });
        let (control_tx, _event_rx, mut state_rx) =
            spawn_native_runtime_for_session_deferred_with_preprocessor(
                cfg,
                "deferred-image-test".into(),
                jeikcode_kernel::message::SessionSnapshot::new(Vec::new()),
                Some(preprocessor),
            );

        tokio::time::timeout(std::time::Duration::from_secs(5), state_rx.changed())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            *state_rx.borrow(),
            jeikcode_coding::DeferredRuntimeState::Ready(_)
        ));

        control_tx
            .send(jeikcode_coding::DriverCommand::Submit(
                jeikcode_coding::UserInput {
                    id: None,
                    text: "inspect".into(),
                    images: vec![jeikcode_coding::ImageContent {
                        media_type: "image/png".into(),
                        data: "AAAA".into(),
                        origin: None,
                    }],
                    display_text: None,
                },
            ))
            .unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !called.load(std::sync::atomic::Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("deferred resumed runtime dropped the image preprocessor");

        control_tx
            .send(jeikcode_coding::DriverCommand::Shutdown)
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), control_tx.closed())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn deferred_runtime_reports_same_session_conflict() {
        let _home = ScopedHome::new();
        let working_dir = tempfile::tempdir().unwrap();
        let config = jeikcode_config::config::Config::default();
        let cfg =
            || CodingRuntimeConfig::from_config(&config, working_dir.path(), None, false, true);
        let snapshot = || jeikcode_kernel::message::SessionSnapshot::new(Vec::new());
        let (first_tx, _first_events, mut first_state) = spawn_native_runtime_for_session_deferred(
            cfg(),
            "same-deferred-session".into(),
            snapshot(),
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), first_state.changed())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            *first_state.borrow(),
            jeikcode_coding::DeferredRuntimeState::Ready(_)
        ));

        let (second_tx, _second_events, mut second_state) =
            spawn_native_runtime_for_session_deferred(
                cfg(),
                "same-deferred-session".into(),
                snapshot(),
            );
        tokio::time::timeout(std::time::Duration::from_secs(5), second_state.changed())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                *second_state.borrow(),
                jeikcode_coding::DeferredRuntimeState::Ready(_)
            ),
            "a second view must attach the unique runtime instead of failing occupancy"
        );

        first_tx
            .send(jeikcode_coding::DriverCommand::Shutdown)
            .unwrap();
        second_tx
            .send(jeikcode_coding::DriverCommand::Shutdown)
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), first_tx.closed())
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), second_tx.closed())
            .await
            .unwrap();
    }

    #[test]
    fn native_prepare_options_disables_request_user_input_only_for_protocol_sessions() {
        use jeikcode_capabilities::session::{
            PresentationFile, SessionManager, SessionMeta, SessionOrigin, StorageOwner,
        };

        let _home = ScopedHome::new();
        let working_dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::for_project(working_dir.path());
        let wd_str = working_dir.path().to_string_lossy().to_string();

        let seed_session = |id: &str, origin: SessionOrigin| {
            let lease = manager.acquire_lease(id).unwrap();
            let mut meta = SessionMeta::new(id, wd_str.clone(), 100);
            meta.owner = StorageOwner::Native;
            meta.origin = origin;
            manager
                .commit_native_import(
                    &lease,
                    Some(&jeikcode_kernel::message::SessionSnapshot::new(Vec::new())),
                    Some(&PresentationFile::default()),
                    &meta,
                )
                .unwrap();
        };

        seed_session("sess-manual", SessionOrigin::Manual);
        seed_session("sess-protocol", SessionOrigin::Protocol);
        seed_session("sess-scheduled", SessionOrigin::Scheduled);

        let check = |session: SessionMode| {
            native_prepare_options(session, working_dir.path(), false, None, None, false)
                .request_user_input
        };

        assert!(check(SessionMode::Fresh));
        assert!(check(SessionMode::Disabled));
        assert!(check(SessionMode::Draft {
            id: "sess-draft".into(),
            reasoning_effort: None,
            thinking_budget: None,
        }));
        assert!(check(SessionMode::Resume("sess-missing".into())));
        assert!(check(SessionMode::Resume("sess-manual".into())));
        assert!(check(SessionMode::Resume("sess-scheduled".into())));
        assert!(!check(SessionMode::Resume("sess-protocol".into())));
        assert!(!check(SessionMode::ExternalSnapshot {
            id: "sess-protocol".into(),
            snapshot: jeikcode_kernel::message::SessionSnapshot::new(Vec::new()),
        }));
    }
}
