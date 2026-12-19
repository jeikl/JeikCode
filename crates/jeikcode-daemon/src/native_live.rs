use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};

use jeikcode_coding::{
    CodingRuntime, CodingRuntimeConfig, DriverCommand, RuntimeMode, RuntimePhase, UserInput,
};
use jeikcode_kernel::message::SessionSnapshot;
use tokio::sync::Mutex;

use crate::live_hub::{HubError, LiveBinding, LiveJoin, LiveRuntimeControl, LiveViewHub};

static HUB: OnceLock<Arc<LiveViewHub>> = OnceLock::new();
static EMBEDDED_BINDING: StdMutex<Option<LiveBinding>> = StdMutex::new(None);
static EMBEDDED_SESSION_ID: StdMutex<Option<String>> = StdMutex::new(None);
static EMBEDDED_WORKING_DIR: StdMutex<Option<PathBuf>> = StdMutex::new(None);
static HEADLESS: OnceLock<Mutex<Option<HeadlessRuntime>>> = OnceLock::new();
static REMOTE_COMMAND: StdMutex<Option<tokio::sync::mpsc::UnboundedSender<String>>> =
    StdMutex::new(None);

fn embedded_controls() -> &'static StdMutex<HashMap<String, Arc<dyn LiveRuntimeControl>>> {
    static MAP: OnceLock<StdMutex<HashMap<String, Arc<dyn LiveRuntimeControl>>>> = OnceLock::new();
    MAP.get_or_init(|| StdMutex::new(HashMap::new()))
}

struct HeadlessRuntime {
    binding: LiveBinding,
    handle: jeikcode_coding::CodingRuntimeHandle,
}

fn hub() -> &'static Arc<LiveViewHub> {
    HUB.get_or_init(|| Arc::new(LiveViewHub::new()))
}

/// Current live binding projection, if a runtime is bound.
pub fn live_binding() -> Option<LiveBinding> {
    hub().binding().ok()
}

/// Live hub session currently in a turn (TUI / `--host` / `/webui` sync).
/// `GET /chat/active` unions this so the WebUI sidebar can spin for live tasks.
pub fn live_running_session_id() -> Option<String> {
    hub().running_session_id()
}

/// Session that owns the embedded live runtime execution. Unlike the current
/// projected/view session, this identity is authoritative for routing an exact
/// native request response back to the hub driver.
pub fn live_execution_session_id() -> Option<String> {
    hub().execution_session_id()
}

/// Session currently projected in the live WebUI/TUI, including while its
/// runtime is idle. Status panels must use this rather than
/// `live_running_session_id`, otherwise session-owned resources falsely appear
/// disconnected between turns.
pub fn live_view_session_id() -> Option<String> {
    hub()
        .binding()
        .ok()
        .map(|binding| binding.session_id)
        .or_else(|| {
            EMBEDDED_SESSION_ID
                .lock()
                .ok()
                .and_then(|guard| guard.clone())
        })
}

/// Registry-only embedded TUI session announcement: no LiveViewHub binding is
/// acquired. The daemon learns the TUI working dir/session for project init,
/// MCP status and provider-fingerprint comparisons while execution stays in the
/// TUI-owned CodingRuntime published in SessionRuntimeRegistry.
pub fn register_registry_embedded_session(
    session_id: String,
    working_dir: PathBuf,
    provider_fingerprint: Option<String>,
) {
    *EMBEDDED_SESSION_ID
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(session_id.clone());
    *EMBEDDED_WORKING_DIR
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(working_dir.clone());
    crate::live_set_working_dir(working_dir.clone());
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let _ = reg.open_or_attach(session_id.clone(), working_dir);
    if let Some(fingerprint) = provider_fingerprint {
        reg.set_provider_fingerprint(&session_id, Some(fingerprint));
    }
}

pub(crate) fn embedded_working_dir() -> Option<PathBuf> {
    EMBEDDED_WORKING_DIR
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
        .or_else(|| embedded_binding().map(|binding| binding.working_dir))
}

/// Publish slash-command output into the session registry view journal without
/// requiring a single LiveViewHub foreground binding.
pub fn publish_command_output_for_session(session_id: &str, working_dir: &Path, text: String) {
    publish_view_event_for_session(
        session_id,
        working_dir,
        jeikcode_coding::session_runtime_registry::SessionViewEvent::CommandOutput(text),
    );
}

fn headless() -> &'static Mutex<Option<HeadlessRuntime>> {
    HEADLESS.get_or_init(|| Mutex::new(None))
}

/// Build the replay seed for an embedded TUI runtime that is already mid-turn
/// (or parked on an interactive request). Reads the L2 registry's in-turn
/// journal so late-joining WebUI views can reconstruct the active turn.
///
/// Stale `Request` events are filtered out except for the latest still-pending
/// request when the runtime is in `WaitingApproval` (so old approval prompts
/// never resurface after TUI already answered them).
pub fn embedded_replay_from_registry(
    session_id: &str,
) -> (Vec<crate::live_hub::LiveViewEvent>, bool) {
    use jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry;
    use jeikcode_coding::RuntimePhase;
    let reg = SessionRuntimeRegistry::global();
    let key = session_id.to_string();
    let events = reg.replay_events(&key);
    let handle = reg.handle(&key);
    let phase = handle.as_ref().map(|handle| handle.status().phase);
    let current_instance = handle
        .as_ref()
        .map(|handle| handle.instance_id().to_string());
    let busy = matches!(
        phase,
        Some(RuntimePhase::InTurn | RuntimePhase::WaitingApproval | RuntimePhase::Reconfiguring)
    );
    let waiting_request = matches!(phase, Some(RuntimePhase::WaitingApproval));
    let last_request_idx = events.iter().enumerate().rev().find_map(|(idx, ev)| {
        ev.runtime
            .as_ref()
            .is_some_and(|event| matches!(event, jeikcode_coding::CodingRuntimeEvent::Request(_)))
            .then_some(idx)
    });
    let mut replay = Vec::with_capacity(events.len());
    for (idx, ev) in events.into_iter().enumerate() {
        let jeikcode_coding::session_runtime_registry::SequencedSessionEvent {
            runtime_instance_id,
            generation: _,
            sequence: _,
            activity: _,
            session_id: _,
            runtime,
            view,
        } = ev;
        if let (Some(current), Some(event_instance)) =
            (current_instance.as_deref(), runtime_instance_id.as_deref())
        {
            if current != event_instance {
                continue;
            }
        }
        let live = if let Some(view) = view {
            crate::live_hub::live_view_from_session_view(view)
        } else if let Some(runtime) = runtime {
            if matches!(&runtime, jeikcode_coding::CodingRuntimeEvent::Request(_))
                && (!waiting_request || Some(idx) != last_request_idx)
            {
                continue;
            }
            crate::live_hub::LiveViewEvent::Runtime(runtime)
        } else {
            continue;
        };
        replay.push(live);
    }
    (replay, busy)
}

pub fn register_embedded_runtime(
    session_id: String,
    working_dir: PathBuf,
    provider: String,
    provider_fingerprint: String,
    snapshot: SessionSnapshot,
    control: Arc<dyn LiveRuntimeControl>,
) -> Result<LiveBinding, HubError> {
    register_embedded_runtime_inner(
        session_id,
        working_dir,
        provider,
        provider_fingerprint,
        snapshot,
        control,
        None,
    )
}

/// Register an embedded runtime that is already executing a turn, seeding the
/// hub replay buffer with `initial_replay` from the registry journal.
pub fn register_embedded_runtime_with_replay(
    session_id: String,
    working_dir: PathBuf,
    provider: String,
    provider_fingerprint: String,
    snapshot: SessionSnapshot,
    control: Arc<dyn LiveRuntimeControl>,
    initial_replay: Vec<crate::live_hub::LiveViewEvent>,
    turn_active: bool,
) -> Result<LiveBinding, HubError> {
    register_embedded_runtime_inner(
        session_id,
        working_dir,
        provider,
        provider_fingerprint,
        snapshot,
        control,
        Some((initial_replay, turn_active)),
    )
}

fn register_embedded_runtime_inner(
    session_id: String,
    working_dir: PathBuf,
    provider: String,
    provider_fingerprint: String,
    snapshot: SessionSnapshot,
    control: Arc<dyn LiveRuntimeControl>,
    active_replay: Option<(Vec<crate::live_hub::LiveViewEvent>, bool)>,
) -> Result<LiveBinding, HubError> {
    let headless_owner = headless()
        .try_lock()
        .map_err(|_| HubError::RuntimeUnavailable)?;
    if headless_owner.is_some() {
        return Err(HubError::RuntimeUnavailable);
    }
    let control_for_lookup = Arc::clone(&control);
    let binding = match active_replay {
        Some((initial_replay, turn_active)) => hub().bind_with_provider_with_replay(
            session_id,
            working_dir,
            provider,
            provider_fingerprint,
            snapshot,
            control,
            initial_replay,
            turn_active,
        )?,
        None => hub().bind_with_provider(
            session_id,
            working_dir,
            provider,
            provider_fingerprint,
            snapshot,
            control,
        )?,
    };
    embedded_controls()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(binding.session_id.clone(), Arc::clone(&control_for_lookup));
    if let Some(handle) = control_for_lookup.handle() {
        publish_unique_runtime(
            &binding.session_id,
            binding.working_dir.clone(),
            handle,
            Some(binding.provider_fingerprint.clone()),
        );
    }
    *EMBEDDED_BINDING
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(binding.clone());
    // Seed the daemon's project state to the shared TUI's working dir so the webui footer
    // + session list match it. A no-op if the server hasn't started yet (DAEMON_PROJECT is
    // None) — that case is covered by `init_project_state` reading the embedded binding at
    // startup; this call handles an ALREADY-running (persistent) daemon, where the embed
    // happens after init. `/cd` keeps it current afterward via the same `live_set_working_dir`.
    crate::live_set_working_dir(binding.working_dir.clone());
    Ok(binding)
}

pub fn embedded_binding() -> Option<LiveBinding> {
    EMBEDDED_BINDING
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

pub fn unregister_embedded_runtime(binding: &LiveBinding) -> Result<(), HubError> {
    hub().unbind(binding)?;
    let mut embedded = EMBEDDED_BINDING
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if embedded
        .as_ref()
        .is_some_and(|current| current.id == binding.id)
    {
        embedded_controls()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&binding.session_id);
        *embedded = None;
        *REMOTE_COMMAND
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
    }
    Ok(())
}

pub fn register_remote_command_sink() -> tokio::sync::mpsc::UnboundedReceiver<String> {
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    *REMOTE_COMMAND
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(sender);
    receiver
}

pub fn send_remote_command(command: String) -> bool {
    REMOTE_COMMAND
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
        .is_some_and(|sender| sender.send(command).is_ok())
}

/// True when `/live` should follow `SessionRuntimeRegistry` instead of the
/// single LiveHub binding (OpenCode multi-view: hub may be on A while client watches B).
static SESSION_DRAFTS: OnceLock<StdMutex<HashMap<String, PathBuf>>> = OnceLock::new();

fn session_drafts() -> &'static StdMutex<HashMap<String, PathBuf>> {
    SESSION_DRAFTS.get_or_init(|| StdMutex::new(HashMap::new()))
}

/// Remember a `/sessions` draft id that has no catalog row yet.
pub fn register_session_draft(session_id: String, working_dir: PathBuf) {
    session_drafts()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(session_id, working_dir);
}

pub fn take_session_draft(session_id: &str) -> Option<PathBuf> {
    session_drafts()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(session_id)
}

pub fn is_session_draft(session_id: &str) -> bool {
    session_drafts()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(session_id)
}

/// Peek a draft's working directory without consuming the draft registration.
pub fn session_draft_working_dir(session_id: &str) -> Option<PathBuf> {
    session_drafts()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(session_id)
        .cloned()
}

/// Snapshot all staged `/sessions` drafts `(session_id, working_dir)` for project purge matching.
pub fn all_session_drafts() -> Vec<(String, PathBuf)> {
    session_drafts()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

static SESSION_DRAFT_PROVIDERS: OnceLock<StdMutex<HashMap<String, String>>> = OnceLock::new();

fn session_draft_providers() -> &'static StdMutex<HashMap<String, String>> {
    SESSION_DRAFT_PROVIDERS.get_or_init(|| StdMutex::new(HashMap::new()))
}

pub fn set_session_draft_provider(session_id: String, provider: String) {
    session_draft_providers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(session_id, provider);
}

pub fn get_session_draft_provider(session_id: &str) -> Option<String> {
    session_draft_providers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(session_id)
        .cloned()
}

pub fn take_session_draft_provider(session_id: &str) -> Option<String> {
    session_draft_providers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(session_id)
}

static SESSION_DRAFT_EFFORTS: OnceLock<StdMutex<HashMap<String, (Option<String>, Option<u32>)>>> =
    OnceLock::new();

fn session_draft_efforts() -> &'static StdMutex<HashMap<String, (Option<String>, Option<u32>)>> {
    SESSION_DRAFT_EFFORTS.get_or_init(|| StdMutex::new(HashMap::new()))
}

/// 暂存尚未首发落盘的草稿会话思考强度，避免落盘前被后续建模/重装冲回默认。
pub fn set_session_draft_effort(
    session_id: String,
    effort: Option<String>,
    thinking_budget: Option<u32>,
) {
    session_draft_efforts()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(session_id, (effort, thinking_budget));
}

pub fn get_session_draft_effort(session_id: &str) -> Option<(Option<String>, Option<u32>)> {
    session_draft_efforts()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(session_id)
        .cloned()
}

pub fn take_session_draft_effort(session_id: &str) -> Option<(Option<String>, Option<u32>)> {
    session_draft_efforts()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(session_id)
}

pub(crate) fn runtime_start_is_session_in_use(error: &jeikcode_coding::RuntimeStartError) -> bool {
    matches!(
        error,
        jeikcode_coding::RuntimeStartError::SessionInUse { .. }
    ) || error.to_string().contains("already in use")
}

/// How a chat view should join `session_id`'s unique in-process runtime.
///
/// Views are observers: they never take a second storage lease. If any client
/// already runs this session, later clients attach and submit/steer on that
/// handle so streaming, stop, and approvals fan out to every observer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UniqueRuntimePlan {
    Observe,
    Spawn,
}

pub(crate) fn unique_runtime_plan(has_existing_handle: bool) -> UniqueRuntimePlan {
    if has_existing_handle {
        UniqueRuntimePlan::Observe
    } else {
        UniqueRuntimePlan::Spawn
    }
}

fn publish_unique_runtime(
    session_id: &str,
    working_dir: PathBuf,
    handle: jeikcode_coding::CodingRuntimeHandle,
    fingerprint: Option<String>,
) {
    let key = session_id.to_string();
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let _ = reg.open_or_attach(key.clone(), working_dir);
    let _ = reg.bind_handle(&key, handle, None);
    if fingerprint.is_some() {
        reg.set_provider_fingerprint(&key, fingerprint);
    }
}

/// True when this process's unique CodingRuntime for `requested` is the
/// TUI/embedded execution runtime — independent of which session the hub VIEW
/// currently projects.
pub(crate) fn hub_owns_session(
    requested: &str,
    execution_session_id: Option<&str>,
    embedded_session_id: Option<&str>,
) -> bool {
    execution_session_id == Some(requested) || embedded_session_id == Some(requested)
}

fn handle_from_embedded_control(session_id: &str) -> Option<jeikcode_coding::CodingRuntimeHandle> {
    let control = {
        let guard = embedded_controls()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        guard.get(session_id).cloned()
    }?;
    let handle = control.handle()?;
    let dir = hub()
        .execution_working_dir()
        .or_else(|| embedded_binding().map(|binding| binding.working_dir))
        .unwrap_or_else(|| PathBuf::from("."));
    let fingerprint = embedded_binding()
        .filter(|binding| binding.session_id == session_id)
        .map(|binding| binding.provider_fingerprint);
    publish_unique_runtime(session_id, dir, handle.clone(), fingerprint);
    Some(handle)
}

fn cache_hub_execution_handle(session_id: &str, handle: jeikcode_coding::CodingRuntimeHandle) {
    let dir = hub()
        .execution_working_dir()
        .unwrap_or_else(|| PathBuf::from("."));
    // Prefer the execution-session fingerprint. After a view-only switch the
    // current VIEW identity may be another session and must not overwrite this
    // runner's cached provider.
    let cached_fp = if hub().execution_session_id().as_deref() == Some(session_id) {
        hub()
            .binding()
            .ok()
            .filter(|binding| binding.session_id == session_id)
            .map(|binding| binding.provider_fingerprint)
            .or_else(|| {
                embedded_binding()
                    .filter(|binding| binding.session_id == session_id)
                    .map(|binding| binding.provider_fingerprint)
            })
    } else {
        embedded_binding()
            .filter(|binding| binding.session_id == session_id)
            .map(|binding| binding.provider_fingerprint)
    };
    publish_unique_runtime(session_id, dir, handle, cached_fp);
}

/// In-process handle of the unique runtime for `session_id`, if any view
/// already owns it. Does not spawn and does not acquire a lease.
pub fn existing_runner_handle(session_id: &str) -> Option<jeikcode_coding::CodingRuntimeHandle> {
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    if let Some(handle) = reg.handle(&session_id.to_string()) {
        if !handle.is_stopped() {
            return Some(handle);
        }
    }
    if let Some(handle) = handle_from_embedded_control(session_id) {
        if !handle.is_stopped() {
            return Some(handle);
        }
    }
    let execution = hub().execution_session_id();
    let embedded = embedded_binding();
    if hub_owns_session(
        session_id,
        execution.as_deref(),
        embedded.as_ref().map(|binding| binding.session_id.as_str()),
    ) {
        if let Ok(handle) = hub().execution_handle() {
            cache_hub_execution_handle(session_id, handle.clone());
            return Some(handle);
        }
    }
    None
}

/// Attach an in-process owner of `session_id` to the registry. Does not spawn
/// and does not acquire a lease.
fn try_attach_existing_runner(session_id: &str, working_dir: &Path) -> bool {
    let _ = working_dir;
    existing_runner_handle(session_id).is_some()
}

pub async fn wait_for_existing_runner_handle(
    session_id: &str,
) -> Option<jeikcode_coding::CodingRuntimeHandle> {
    // Deferred TUI runtimes publish the handle once Starting → Ready, which
    // can take several seconds (provider/MCP bootstrap). A 1s poll used to
    // time out and falsely report the session as occupied while the shared
    // runtime was still coming up.
    for _ in 0..200 {
        if let Some(handle) = existing_runner_handle(session_id) {
            return Some(handle);
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    None
}

/// Publish a shared runtime handle into the L2 registry so every view (TUI,
/// WebUI `/chat`, `/live`) discovers the same runtime instead of taking a
/// second storage lease.
pub fn register_runtime_handle(
    session_id: &str,
    working_dir: &Path,
    handle: jeikcode_coding::CodingRuntimeHandle,
) {
    let key = session_id.to_string();
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let _ = reg.open_or_attach(key.clone(), working_dir.to_path_buf());
    let _ = reg.bind_handle(&key, handle, None);
}

/// Publish a session view-coordination event to every observer: via the bound
/// live hub when it owns this session (which dual-writes the registry), else
/// directly into the L2 registry journal.
pub fn publish_view_event_for_session(
    session_id: &str,
    working_dir: &Path,
    event: jeikcode_coding::session_runtime_registry::SessionViewEvent,
) {
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let _ = reg.open_or_attach(session_id.to_string(), working_dir.to_path_buf());
    if let Ok(binding) = hub().binding() {
        if binding.session_id == session_id {
            let live = crate::live_hub::live_view_from_session_view(event.clone());
            if hub().publish_view_event(&binding, live).is_ok() {
                return;
            }
        }
    }
    if let jeikcode_coding::session_runtime_registry::SessionViewEvent::RequestResolved {
        request_id,
        ..
    } = &event
    {
        crate::publish_global(crate::GlobalWireEvent::ReviewResolved {
            session_id: session_id.to_string(),
            approval_id: None,
            request_id: Some(*request_id),
        });
    }
    let _ = reg.push_view_event(&session_id.to_string(), event);
}

/// Spawn (or attach) a CodingRuntime into the L2 registry without claiming the
/// LiveHub binding — used when the hub/TUI is already bound to another session.
pub async fn ensure_registry_runner(
    working_dir: PathBuf,
    provider_name: String,
    mode: RuntimeMode,
    session_id: String,
) -> Result<(), String> {
    if try_attach_existing_runner(&session_id, &working_dir) {
        return Ok(());
    }

    let config =
        jeikcode_config::config::Config::load(&jeikcode_config::config::Config::default_path())
            .map_err(|error| error.to_string())?;
    if !config.selection_exists(&provider_name) {
        return Err(format!("provider {provider_name:?} not found"));
    }
    let provider_fingerprint =
        session_provider_fingerprint(&config, &provider_name, &working_dir, Some(&session_id))?;
    let runtime_config: CodingRuntimeConfig = crate::live_api::session_live_runtime_config(
        &config,
        &provider_name,
        &working_dir,
        Some(&session_id),
    );

    let (session_mode, consumes_draft_effort) =
        if let Ok(snapshot) = load_snapshot(&working_dir, &session_id) {
            let _ = take_session_draft(&session_id);
            let _ = take_session_draft_provider(&session_id);
            let _ = take_session_draft_effort(&session_id);
            (
                jeikcode_coding::SessionMode::ExternalSnapshot {
                    id: session_id.clone(),
                    snapshot,
                },
                true,
            )
        } else {
            // Keep the draft registration until catalog persist. Taking it here
            // made `/live` fall back to the hub's empty view-only snapshot after
            // the first Submit, wiping the WebUI canvas on reconnect.
            // 首轮落盘前选好的思考档位暂存在草稿槽中：随 Draft 模式带入 staged meta，
            // 首次提交写 meta 时即可持久化，而不是回退到模型默认值。
            let (reasoning_effort, thinking_budget) =
                get_session_draft_effort(&session_id).unwrap_or((None, None));
            (
                jeikcode_coding::SessionMode::Draft {
                    id: session_id.clone(),
                    reasoning_effort,
                    thinking_budget,
                },
                false,
            )
        };

    let (runtime, _) =
        match crate::start_native_runtime_with_session(runtime_config, session_mode).await {
            Ok(runtime) => {
                if !consumes_draft_effort {
                    // 已随 staged meta 接管，清理草稿槽避免残留。
                    let _ = take_session_draft_effort(&session_id);
                }
                runtime
            }
            Err(error) if runtime_start_is_session_in_use(&error) => {
                if wait_for_existing_runner_handle(&session_id).await.is_some() {
                    return Ok(());
                }
                return Err(format!(
                    "waiting for the unique session runtime to accept observers: {error}"
                ));
            }
            Err(error) => return Err(error.to_string()),
        };
    let CodingRuntime {
        handle,
        mut events,
        task,
        ..
    } = runtime;
    handle
        .set_mode(mode)
        .await
        .map_err(|error| format!("failed to set registry runner mode: {error}"))?;
    let _ = handle
        .wait_mcp_ready(jeikcode_capabilities::mcp::FIRST_TURN_SOFT_WAIT)
        .await;

    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let _ = reg.open_or_attach(session_id.clone(), working_dir.clone());
    if !reg.bind_handle(&session_id, handle.clone(), None) {
        let _ = handle.shutdown().await;
        let _ = task.await;
        return Err(format!(
            "session {session_id} already owns another live runtime"
        ));
    }
    let forward_runtime_instance_id = handle.instance_id().to_string();
    // Cache the freshly bound provider identity so a follow-up `/live/message`
    // can detect a stale-bound request without reaching into runtime config.
    reg.set_provider_fingerprint(&session_id, Some(provider_fingerprint.clone()));

    let forward_id = session_id.clone();
    let forward_dir = working_dir;
    tokio::spawn(async move {
        let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
        let _ = reg.open_or_attach(forward_id.clone(), forward_dir.clone());
        while let Some(envelope) = events.recv().await {
            if let jeikcode_coding::CodingRuntimeEvent::SessionNameSuggested { name } =
                &envelope.event
            {
                let bucket =
                    jeikcode_capabilities::session::SessionManager::project_hash(&forward_dir);
                if crate::legacy_convert::apply_ai_catalog_name_in_project(
                    &bucket,
                    &forward_id,
                    name,
                )
                .is_ok_and(|applied| applied)
                {
                    crate::publish_session_upsert_in_bucket(&bucket, &forward_id);
                }
            }
            let _ = reg.push_runtime_event_for_runtime(
                &forward_id,
                &forward_runtime_instance_id,
                envelope.generation,
                envelope.event,
            );
        }
        let _ = task.await;
    });
    Ok(())
}

pub fn prefer_registry_live_stream(requested_session_id: &str) -> bool {
    let key = requested_session_id.to_string();
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    match hub().execution_view_info() {
        Some((execution_id, snapshot_empty)) => prefer_registry_decision(
            requested_session_id,
            is_session_draft(requested_session_id),
            Some(execution_id.as_str()),
            snapshot_empty,
            reg.handle(&key).is_some(),
            reg.lookup(&key).is_some(),
        ),
        None => prefer_registry_decision(
            requested_session_id,
            is_session_draft(requested_session_id),
            None,
            true,
            reg.handle(&key).is_some(),
            reg.lookup(&key).is_some(),
        ),
    }
}

/// Observe / submit against a session that is not the bound execution runtime
/// via the registry, never by rebinding or erroring the embedded runtime.
pub fn should_use_registry_for_session(session_id: &str) -> bool {
    if is_session_draft(session_id) {
        return true;
    }
    // Hub VIEW identity is not ownership. Compare against the execution session
    // (not the stale embedded LiveBinding copy, which is not updated by
    // switch_view_only).
    if hub().execution_session_id().as_deref() == Some(session_id) {
        return false;
    }
    prefer_registry_live_stream(session_id)
}

/// Route `/live?session_id=` to the registry when the hub identity was only
/// view-switched onto this session (empty projection) while a registry runner
/// owns the real transcript. Hub stream stays preferred for the bound
/// execution session once it has a non-empty snapshot.
pub(crate) fn prefer_registry_decision(
    requested: &str,
    is_draft: bool,
    hub_session_id: Option<&str>,
    hub_snapshot_empty: bool,
    registry_has_runner: bool,
    registry_has_entry: bool,
) -> bool {
    if is_draft {
        return true;
    }
    match hub_session_id {
        Some(hub_sid) if hub_sid == requested => registry_has_runner && hub_snapshot_empty,
        Some(_) => true,
        None => registry_has_runner || registry_has_entry,
    }
}

/// Snapshot for a registry-backed live view (memory first, then disk catalog).
pub fn registry_session_snapshot(
    working_dir: &Path,
    session_id: &str,
) -> Result<SessionSnapshot, String> {
    if let Some(snap) = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global()
        .snapshot(&session_id.to_string())
    {
        return Ok(snap);
    }
    match load_snapshot(working_dir, session_id) {
        Ok(snapshot) => Ok(snapshot),
        Err(_) if is_session_draft(session_id) => Ok(SessionSnapshot::new(Vec::new())),
        Err(error) => Err(error),
    }
}

/// Submit to a session owned by the L2 registry (TUI background / non-hub view).
pub async fn submit_via_registry(
    session_id: &str,
    mut runtime_input: UserInput,
    echo_input: UserInput,
    client_input_id: Option<String>,
) -> Result<jeikcode_coding::SubmitReceipt, String> {
    // 身份契约：客户端关联键即落盘消息 id（与 hub 路径保持一致）。
    if runtime_input.id.is_none() {
        runtime_input.id = client_input_id.clone();
    }
    let handle = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global()
        .handle(&session_id.to_string())
        .ok_or_else(|| format!("session {session_id} has no live registry handle for submit"))?;
    let receipt = handle
        .submit(runtime_input)
        .await
        .map_err(|error| format!("registry submit failed: {error}"))?;
    let working_dir = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global()
        .lookup(&session_id.to_string())
        .map(|e| e.working_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    publish_view_event_for_session(
        session_id,
        &working_dir,
        jeikcode_coding::session_runtime_registry::SessionViewEvent::InputAccepted {
            input: echo_input,
            client_input_id,
        },
    );
    Ok(receipt)
}

/// Cancel the turn for a registry-owned session.
pub fn cancel_via_registry(session_id: &str) -> Result<(), String> {
    jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global()
        .cancel(&session_id.to_string())
        .map_err(|error| error.to_string())
}

/// Whether a **bound** live-runtime turn still occupies `session_id`.
///
/// `/chat/stop` uses this to answer `released` truthfully: the compat registry can
/// already be idle (or the runtime cancel is still winding down) while a native
/// runtime turn keeps the session occupied. View-only rows (`Starting` without a
/// bound handle) are not occupancy and deliberately do not count.
pub fn live_turn_running(session_id: &str) -> bool {
    jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global()
        .live_turn_session_ids()
        .iter()
        .any(|key| key.as_str() == session_id)
}

/// Deliver a Respond for a pending request on a registry-owned session.
pub fn resolve_via_registry(
    session_id: &str,
    id: jeikcode_kernel::event::RequestId,
    value: serde_json::Value,
    kind: &str,
) -> Result<(), String> {
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    reg.resolve_request(&session_id.to_string(), id, value)
        .map_err(|error| error.to_string())?;
    let working_dir = reg
        .lookup(&session_id.to_string())
        .map(|e| e.working_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    publish_view_event_for_session(
        session_id,
        &working_dir,
        jeikcode_coding::session_runtime_registry::SessionViewEvent::RequestResolved {
            request_id: id,
            kind: kind.to_string(),
        },
    );
    Ok(())
}

/// Deliver an exact response to a registry-owned runtime and wait until the
/// runtime accepts that request id before projecting it as resolved. This is
/// the approval-safe counterpart to [`resolve_via_registry`]: callers must not
/// report success merely because a command was enqueued while the runtime has
/// already timed out or advanced to another pending request.
pub async fn resolve_via_registry_confirmed(
    session_id: &str,
    runtime_instance_id: &str,
    generation: u64,
    id: jeikcode_kernel::event::RequestId,
    value: serde_json::Value,
    kind: &str,
) -> Result<(), String> {
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let key = session_id.to_string();
    if !reg.pending_request_matches(&key, runtime_instance_id, generation, id, kind) {
        return Err(format!(
            "session {session_id} no longer has the exact pending {kind} request"
        ));
    }
    let handle = reg
        .handle_for_runtime_instance(&key, runtime_instance_id)
        .ok_or_else(|| {
            format!("session {session_id} no longer owns runtime instance {runtime_instance_id}")
        })?;
    handle
        .respond_for_generation(jeikcode_coding::RuntimeGeneration(generation), id, value)
        .await
        .map_err(|error| format!("registry response rejected: {error}"))?;
    let resolved = jeikcode_coding::session_runtime_registry::SessionViewEvent::RequestResolved {
        request_id: id,
        kind: kind.to_string(),
    };
    if !reg.push_view_event_for_runtime(&key, runtime_instance_id, generation, resolved.clone()) {
        return Err(format!(
            "session {session_id} runtime changed before response confirmation"
        ));
    }
    if let Ok(binding) = hub().binding() {
        if binding.session_id == session_id {
            let live = crate::live_hub::live_view_from_session_view(resolved);
            let _ = hub().publish_view_event(&binding, live);
        }
    }
    Ok(())
}

/// Respond to the latest pending request on a registry session.
pub fn resolve_pending_kind_via_registry(
    session_id: &str,
    kind: &str,
    value: serde_json::Value,
) -> Result<u64, String> {
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let id = reg
        .pending_request_id(&session_id.to_string())
        .ok_or_else(|| format!("session {session_id} has no pending {kind} request"))?;
    resolve_via_registry(session_id, id, value, kind)?;
    Ok(id)
}

/// Dual-write execution observations onto the **execution** session's registry
/// row (never the current VIEW identity after `switch_view_only`) and bind the
/// live handle so WebUI can attach instead of spawning a second runtime.
fn dual_write_runtime_event_to_registry(
    generation: u64,
    event: jeikcode_coding::CodingRuntimeEvent,
    fallback_session_id: &str,
    fallback_working_dir: &Path,
) {
    let session_id = hub()
        .execution_session_id()
        .unwrap_or_else(|| fallback_session_id.to_string());
    let working_dir = hub()
        .execution_working_dir()
        .unwrap_or_else(|| fallback_working_dir.to_path_buf());
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let _ = reg.open_or_attach(session_id.clone(), working_dir);
    if let Ok(handle) = hub().execution_handle() {
        let runtime_instance_id = handle.instance_id().to_string();
        if reg.bind_handle(&session_id, handle, None) {
            let _ = reg.push_runtime_event_for_runtime(
                &session_id,
                &runtime_instance_id,
                generation,
                event,
            );
        }
        return;
    }
    let _ = reg.push_runtime_event(&session_id, generation, event);
}

pub fn publish(
    binding: &LiveBinding,
    event: jeikcode_coding::SequencedRuntimeEvent,
) -> Result<(), HubError> {
    let generation = event.generation;
    let cloned = event.event.clone();
    // Dual-write only after the hub accepts the observation. A stale/duplicate
    // publish (observer echoing the journal back) must not re-fanout to the
    // registry — that is the TUI/WebUI instant replay loop.
    let result = hub().publish(binding, event);
    if result.is_ok() {
        dual_write_runtime_event_to_registry(
            generation,
            cloned,
            &binding.session_id,
            &binding.working_dir,
        );
    }
    result
}

pub fn publish_unsequenced(
    binding: &LiveBinding,
    event: jeikcode_coding::CodingRuntimeEvent,
) -> Result<(), HubError> {
    let cloned = event.clone();
    let result = hub().publish_unsequenced(binding, event);
    if result.is_ok() {
        dual_write_runtime_event_to_registry(0, cloned, &binding.session_id, &binding.working_dir);
    }
    result
}

pub fn join() -> Result<LiveJoin, HubError> {
    hub().join()
}

pub fn join_for_provider(expected_session_id: Option<&str>) -> Result<LiveJoin, HubError> {
    hub().join_for_provider(expected_session_id)
}

pub fn binding() -> Result<LiveBinding, HubError> {
    hub().binding()
}

pub fn submit(input: UserInput) -> Result<(), HubError> {
    hub().submit(input)
}

pub async fn submit_confirmed(
    input: UserInput,
) -> Result<jeikcode_coding::SubmitReceipt, HubError> {
    hub().submit_confirmed(input).await
}

/// Submit `runtime_input` to the model while echoing `echo_input` to the live view
/// (see [`crate::live_hub::LiveViewHub::submit_confirmed_with_echo`]). Used by the
/// webui image path so the VL caption feeds the model but the user's original
/// message + image is what displays.
pub async fn submit_confirmed_with_echo(
    runtime_input: UserInput,
    echo_input: UserInput,
    client_input_id: Option<String>,
) -> Result<jeikcode_coding::SubmitReceipt, HubError> {
    hub()
        .submit_confirmed_with_echo(runtime_input, echo_input, client_input_id)
        .await
}

pub fn accept_local_input(input: UserInput) -> Result<(), HubError> {
    hub().accept_local_input(input)
}

pub fn respond(
    id: jeikcode_kernel::event::RequestId,
    value: serde_json::Value,
) -> Result<(), HubError> {
    hub().respond(id, value)
}

pub fn respond_pending_kind(kind: &str, value: serde_json::Value) -> Result<u64, HubError> {
    hub().respond_pending_kind(kind, value)
}

pub async fn respond_confirmed(
    id: jeikcode_kernel::event::RequestId,
    value: serde_json::Value,
) -> Result<(), HubError> {
    hub().respond_confirmed(id, value).await
}

pub async fn respond_confirmed_for_generation(
    generation: u64,
    id: jeikcode_kernel::event::RequestId,
    value: serde_json::Value,
) -> Result<(), HubError> {
    hub()
        .respond_confirmed_for_generation(generation, id, value)
        .await
}

pub async fn respond_confirmed_for_runtime(
    runtime_instance_id: &str,
    generation: u64,
    id: jeikcode_kernel::event::RequestId,
    kind: &str,
    value: serde_json::Value,
) -> Result<(), HubError> {
    hub()
        .respond_confirmed_for_runtime(runtime_instance_id, generation, id, kind, value)
        .await
}

pub async fn respond_pending_kind_confirmed(
    kind: &str,
    value: serde_json::Value,
) -> Result<u64, HubError> {
    hub().respond_pending_kind_confirmed(kind, value).await
}

pub fn cancel() -> Result<(), HubError> {
    hub().cancel()
}

pub async fn cancel_confirmed() -> Result<(), HubError> {
    hub().cancel_confirmed().await
}

pub fn dispatch(command: DriverCommand) -> Result<(), HubError> {
    hub().dispatch(command)
}

pub async fn set_mode(mode: RuntimeMode) -> Result<(), HubError> {
    hub().set_mode(mode).await
}

pub async fn reload_provider(
    expected: &LiveBinding,
    next: jeikcode_coding::CodingAgentConfig,
    provider_fingerprint: String,
) -> Result<jeikcode_coding::RuntimeGeneration, HubError> {
    hub()
        .reload_provider(expected, next, provider_fingerprint)
        .await
}

pub(crate) fn clear_hub_provider_fingerprint(expected: &LiveBinding) {
    hub().invalidate_provider_fingerprint(expected);
}

pub fn provider_fingerprint(
    config: &jeikcode_config::config::Config,
    provider_name: &str,
) -> Result<String, String> {
    use sha2::{Digest, Sha256};

    if !config.selection_exists(provider_name) {
        return Err(format!("provider {provider_name:?} not found"));
    }
    let mut normalized = config.clone();
    normalized.default_provider = provider_name.to_string();
    // Serialize through Value so map keys are canonicalized before hashing;
    // Config contains HashMaps whose iteration order differs across processes.
    let canonical = serde_json::to_value(&normalized)
        .map_err(|error| format!("serialize provider configuration failed: {error}"))?;
    let bytes = serde_json::to_vec(&canonical)
        .map_err(|error| format!("serialize provider configuration failed: {error}"))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// 在全局模型配置指纹的基础上纳入会话级 `reasoning_effort` 与 `thinking_budget` 覆写，
/// 防止同一模型下不同会话（或只改单会话档位时）发生指纹碰撞或误跳过重装。
pub(crate) fn session_provider_fingerprint(
    config: &jeikcode_config::config::Config,
    provider_name: &str,
    working_dir: &Path,
    session_id: Option<&str>,
) -> Result<String, String> {
    use sha2::{Digest, Sha256};

    let base = provider_fingerprint(config, provider_name)?;
    let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(base);
    };
    let manager = jeikcode_capabilities::session::SessionManager::for_project(working_dir);
    let (effort, budget) = match manager.read_meta(sid) {
        Ok(meta) => (meta.reasoning_effort, meta.thinking_budget),
        Err(_) => get_session_draft_effort(sid).unwrap_or((None, None)),
    };
    let request = jeikcode_capabilities::session::request_params::resolve_session_request_params(
        config,
        working_dir,
        Some(sid),
        provider_name,
    )
    .map_err(|error| format!("resolve session request params failed: {error}"))?;
    let payload = serde_json::json!({
        "base": base,
        "effort": effort,
        "thinking_budget": budget,
        "request": request,
    });
    let bytes = serde_json::to_vec(&payload)
        .map_err(|error| format!("serialize session provider fingerprint failed: {error}"))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// 在 `/undo` 或 `/compact` 直接读盘改写前，安全释放未在跑回合的非 Hub 空闲 Registry 运行时，
/// 避免文件租约冲突及旧内存快照残留。若有活跃回合正在运行，则返回 `Err(HubError::ActiveTurn)`。
pub(crate) async fn release_idle_registry_runtime_for_mutation(
    session_id: &str,
) -> Result<(), HubError> {
    let key = session_id.to_string();
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let activity = reg.handle(&key).and_then(|_| reg.activity(&key));
    if activity.as_ref().is_some_and(|a| a.is_busy()) {
        return Err(HubError::ActiveTurn);
    }
    let hub_owns = hub().execution_session_id().as_deref() == Some(session_id);
    if hub_owns && hub().turn_in_progress() {
        return Err(HubError::ActiveTurn);
    }
    if !hub_owns {
        let embedded_owned = reg
            .lookup(&key)
            .is_some_and(|entry| entry.runtime_id.is_some());
        if !embedded_owned {
            if let Some(handle) = reg.handle(&key) {
                let _ = handle.shutdown().await;
                let _ = reg.force_remove(&key);
            }
        }
    }
    Ok(())
}

/// 在磁盘快照已被外部改写（编辑/删除/截断/回溯/压缩）后，刷新空闲的 Hub/Registry 运行时：
/// 若由 Hub 持有，则重装能力并替换 Hub 快照；若仅存在于 Registry，则安全停机驱逐，使下一轮从盘重载。
pub(crate) async fn refresh_hub_snapshot_after_mutation(session_id: &str) -> Result<(), HubError> {
    let hub_owns = hub().execution_session_id().as_deref() == Some(session_id);
    if hub_owns {
        if hub().turn_in_progress() {
            return Err(HubError::ActiveTurn);
        }
        let _ = reload_capabilities().await;
        if let Ok(binding) = hub().binding() {
            if let Ok(snap) = load_snapshot(&binding.working_dir, session_id) {
                let _ = replace_snapshot(
                    &binding,
                    session_id.to_string(),
                    binding.working_dir.clone(),
                    snap,
                );
            }
        }
        return Ok(());
    }
    let key = session_id.to_string();
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    if let Some(entry) = reg.lookup(&key) {
        if reg.activity(&key).as_ref().is_some_and(|a| a.is_busy()) {
            return Err(HubError::ActiveTurn);
        }
        if let Some(handle) = reg.handle(&key) {
            if entry.runtime_id.is_some() {
                // Embedded TUI foreground runtime: keep it alive and restore the
                // mutated disk snapshot instead of shutting down the user's view.
                if let Ok(snapshot) = load_snapshot(&entry.working_dir, session_id) {
                    if let Err(error) = handle.restore_snapshot(snapshot).await {
                        tracing::warn!(
                            session_id = %session_id,
                            error = ?error,
                            "failed to restore mutated snapshot into embedded runtime"
                        );
                    }
                }
                return Ok(());
            }
            let _ = handle.shutdown().await;
            let _ = reg.force_remove(&key);
        }
    }
    Ok(())
}

pub async fn resume_session(
    session_id: String,
) -> Result<jeikcode_coding::SessionChanged, HubError> {
    let binding = hub().binding()?;
    if binding.session_id == session_id {
        // View-only switch onto a draft leaves an empty hub snapshot. Refresh
        // from registry/catalog so a later hub join is not blank.
        if let Ok(snap) = registry_session_snapshot(&binding.working_dir, &session_id) {
            if !snap.messages.is_empty() {
                let _ = hub().replace_view_snapshot_silent(snap);
            }
        }
        return Ok(jeikcode_coding::SessionChanged {
            generation: jeikcode_coding::RuntimeGeneration(binding.generation),
            session_id: Some(binding.session_id),
            working_dir: binding.working_dir,
        });
    }
    // OpenCode-style draft from POST /sessions: no catalog row yet. Switch the
    // live *view* to an empty transcript so --host/sync "新建会话" does not fail
    // and rebound to the TUI's previous session.
    if let Some(draft_dir) = session_draft_working_dir(&session_id) {
        return hub().switch_view_only(session_id, draft_dir, SessionSnapshot::new(Vec::new()));
    }
    let project_bucket =
        jeikcode_capabilities::session::SessionManager::project_hash(&binding.working_dir);
    // View-only: never take the exclusive runtime lease. Another TUI / WebUI /
    // observe client (or this process's own CodingRuntime) may already own it.
    let view = match crate::legacy_convert::load_catalog_session_view_in_project(
        &project_bucket,
        &session_id,
    ) {
        Ok(Some(view)) => view,
        _ => crate::legacy_convert::load_catalog_session_view_any_project(&session_id)
            .map_err(|error| HubError::RuntimeRejected(error.to_string()))?
            .ok_or_else(|| {
                HubError::RuntimeRejected(format!("session {session_id:?} not found in catalog"))
            })?,
    };
    let target_dir = PathBuf::from(&view.meta.working_dir);
    // OpenCode model: switching the live WebUI/TUI *view* never reconfigures the
    // bound CodingRuntime. Execution stays on its session; the hub only projects
    // another transcript. (Provider reload still refuses ActiveTurn.)
    hub().switch_view_only(session_id, target_dir, view.snapshot)
}

/// Move the bound runtime to a fresh staged session. This is the only safe way
/// for the daemon to release the current idle session's lease before deleting
/// that session from disk.
pub async fn fresh_session(
    expected: &LiveBinding,
) -> Result<crate::live_hub::FreshSessionOutcome, HubError> {
    hub().fresh_session(expected).await
}

/// How an in-process owner of `session_id` should be released before catalog delete.
///
/// ViewBinding must not appear here: switching TUI/WebUI onto a session is not
/// ownership. Only the execution runtime or a registry runner holds the lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionDeleteRelease {
    /// Session is in a turn or waiting for approval / user input.
    BlockedBusy,
    /// Bound CodingRuntime currently executes this idle session — `fresh_session`.
    FreshExecution,
    /// A non-execution idle registry runner holds the lease — shut it down.
    ShutdownRegistry,
    /// No in-process owner; catalog delete can take the lease itself.
    FilesOnly,
}

pub(crate) fn session_delete_release(
    session_id: &str,
    execution_session_id: Option<&str>,
    execution_busy: bool,
    registry_activity: Option<jeikcode_coding::session_runtime_registry::RuntimeActivity>,
) -> SessionDeleteRelease {
    use jeikcode_coding::session_runtime_registry::RuntimeActivity;
    if execution_session_id == Some(session_id) {
        if execution_busy || registry_activity.is_some_and(RuntimeActivity::is_busy) {
            return SessionDeleteRelease::BlockedBusy;
        }
        return SessionDeleteRelease::FreshExecution;
    }
    match registry_activity {
        Some(activity) if activity.is_busy() => SessionDeleteRelease::BlockedBusy,
        Some(_) => SessionDeleteRelease::ShutdownRegistry,
        None => SessionDeleteRelease::FilesOnly,
    }
}

/// Release an idle in-process owner of `session_id` so catalog delete can take
/// the exclusive lease. Busy turns stay fail-closed as [`HubError::ActiveTurn`].
///
/// A view-only switch onto this session is not enough to call `fresh_session`
/// on the bound runtime — that runtime may still be executing a different
/// session, which is what made idle WebUI deletes report SESSION_IN_USE.
pub async fn release_idle_session_for_delete(session_id: &str) -> Result<(), HubError> {
    let key = session_id.to_string();
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    // A view-only `open_or_attach` row has no handle and holds no lease.
    let activity = reg.handle(&key).and_then(|_| reg.activity(&key));
    let execution_id = hub().execution_session_id();
    let execution_busy = hub().turn_in_progress();
    match session_delete_release(
        session_id,
        execution_id.as_deref(),
        execution_busy,
        activity,
    ) {
        SessionDeleteRelease::BlockedBusy => Err(HubError::ActiveTurn),
        SessionDeleteRelease::FreshExecution => {
            if let Ok(binding) = hub().binding() {
                if binding.session_id == session_id {
                    let outcome = hub().fresh_session(&binding).await?;
                    if let Some(error) = outcome.projection_error {
                        tracing::warn!(
                            session_id,
                            replacement_session_id = ?outcome.changed.session_id,
                            error = ?error,
                            "current session was released but its live projection is still pending"
                        );
                    }
                    let _ = reg.detach(&key);
                    return Ok(());
                }
            }
            hub().fresh_execution_session().await?;
            let _ = reg.detach(&key);
            Ok(())
        }
        SessionDeleteRelease::ShutdownRegistry => {
            if let Some(handle) = reg.handle(&key) {
                let _ = handle.shutdown().await;
            }
            let _ = reg.force_remove(&key);
            Ok(())
        }
        SessionDeleteRelease::FilesOnly => Ok(()),
    }
}

/// 强制终止并摘除指定会话在内存中的活跃运行态与租约，用于项目并发快速清空前清除文件锁占用。
pub async fn force_release_session_for_purge(session_id: &str) {
    let key = session_id.to_string();
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let _ = reg.cancel(&key);
    if hub().execution_session_id().as_deref() == Some(session_id) {
        let _ = hub().cancel();
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(1200);
    loop {
        let reg_busy = reg
            .handle(&key)
            .and_then(|_| reg.activity(&key))
            .is_some_and(|a| a.is_busy());
        let hub_busy =
            hub().execution_session_id().as_deref() == Some(session_id) && hub().turn_in_progress();
        if (!reg_busy && !hub_busy) || tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    if hub().execution_session_id().as_deref() == Some(session_id) {
        if let Ok(binding) = hub().binding() {
            if binding.session_id == session_id {
                let _ = hub().fresh_session(&binding).await;
            } else {
                let _ = hub().fresh_execution_session().await;
            }
        } else {
            let _ = hub().fresh_execution_session().await;
        }
    }
    if let Some(handle) = reg.handle(&key) {
        let _ =
            tokio::time::timeout(std::time::Duration::from_millis(400), handle.shutdown()).await;
    }
    let _ = reg.force_remove(&key);
    let _ = take_session_draft(session_id);
    let _ = take_session_draft_provider(session_id);
    let _ = take_session_draft_effort(session_id);
}

pub async fn change_directory(
    working_dir: PathBuf,
) -> Result<jeikcode_coding::SessionChanged, HubError> {
    hub().change_directory(working_dir).await
}

pub async fn reload_capabilities() -> Result<jeikcode_coding::SessionChanged, HubError> {
    hub().reload_capabilities().await
}

pub fn publish_command_output(text: String) -> Result<(), HubError> {
    hub().publish_command_output(text)
}

pub fn replace_snapshot(
    binding: &LiveBinding,
    session_id: String,
    working_dir: PathBuf,
    snapshot: SessionSnapshot,
) -> Result<LiveBinding, HubError> {
    let next = hub().replace_snapshot(binding, session_id, working_dir, snapshot)?;
    let mut embedded = EMBEDDED_BINDING
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if embedded
        .as_ref()
        .is_some_and(|current| current.id == binding.id)
    {
        *embedded = Some(next.clone());
    }
    Ok(next)
}

pub fn commit_runtime_snapshot(
    binding: &LiveBinding,
    session_id: String,
    working_dir: PathBuf,
    snapshot: SessionSnapshot,
) -> Result<LiveBinding, HubError> {
    let next = hub().commit_runtime_snapshot(binding, session_id, working_dir, snapshot)?;
    let mut embedded = EMBEDDED_BINDING
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if embedded
        .as_ref()
        .is_some_and(|current| current.id == binding.id)
    {
        *embedded = Some(next.clone());
    }
    Ok(next)
}

fn load_snapshot(working_dir: &Path, session_id: &str) -> Result<SessionSnapshot, String> {
    let bucket = jeikcode_capabilities::session::SessionManager::project_hash(working_dir);
    crate::legacy_convert::load_catalog_session_view_in_project(&bucket, session_id)
        .map_err(|error| error.to_string())?
        .map(|session| session.snapshot)
        .ok_or_else(|| format!("session {session_id:?} not found"))
}

async fn bind_after_mcp_ready<T, E>(
    readiness: impl std::future::Future<Output = Result<(), E>>,
    bind: impl FnOnce() -> Result<T, String>,
) -> Result<T, String>
where
    E: std::fmt::Debug,
{
    readiness
        .await
        .map_err(|error| format!("MCP readiness wait failed: {error:?}"))?;
    bind()
}

pub async fn ensure_headless_runtime(
    working_dir: PathBuf,
    provider_name: String,
    mode: RuntimeMode,
    requested_session_id: Option<String>,
) -> Result<LiveJoin, String> {
    if let Some(binding) = embedded_binding() {
        let owner_id = hub()
            .execution_session_id()
            .unwrap_or_else(|| binding.session_id.clone());
        if requested_session_id
            .as_deref()
            .is_some_and(|requested| requested != owner_id)
        {
            return Err(format!(
                "embedded runtime is bound to session {:?}, requested {:?}",
                owner_id,
                requested_session_id.as_deref().unwrap_or_default()
            ));
        }
        return join_for_provider(requested_session_id.as_deref())
            .map_err(|error| format!("live hub join failed: {error:?}"));
    }

    let mut owner = headless().lock().await;
    let can_reuse = owner.is_some()
        && join_for_provider(requested_session_id.as_deref()).is_ok_and(|current| {
            current.binding.working_dir == working_dir
                && requested_session_id
                    .as_deref()
                    .is_none_or(|requested| requested == current.binding.session_id)
        });
    if can_reuse {
        return join_for_provider(requested_session_id.as_deref())
            .map_err(|error| format!("live hub join failed: {error:?}"));
    }

    if let Some(old) = owner.take() {
        if matches!(
            old.handle.status().phase,
            RuntimePhase::InTurn | RuntimePhase::WaitingApproval | RuntimePhase::Reconfiguring
        ) {
            *owner = Some(old);
            return Err("cannot replace an active live runtime".into());
        }
        old.handle
            .shutdown()
            .await
            .map_err(|_| "failed to stop previous live runtime".to_string())?;
        let _ = hub().unbind(&old.binding);
    }

    let config =
        jeikcode_config::config::Config::load(&jeikcode_config::config::Config::default_path())
            .map_err(|error| error.to_string())?;
    if !config.selection_exists(&provider_name) {
        return Err(format!("provider {provider_name:?} not found"));
    }
    let provider_fingerprint = session_provider_fingerprint(
        &config,
        &provider_name,
        &working_dir,
        requested_session_id.as_deref(),
    )?;
    let runtime_config: CodingRuntimeConfig = crate::live_api::session_live_runtime_config(
        &config,
        &provider_name,
        &working_dir,
        requested_session_id.as_deref(),
    );
    let (session_mode, initial_snapshot) = match requested_session_id {
        Some(id) => {
            let snapshot = load_snapshot(&working_dir, &id)?;
            (
                jeikcode_coding::SessionMode::ExternalSnapshot {
                    id,
                    snapshot: snapshot.clone(),
                },
                snapshot,
            )
        }
        None => (
            jeikcode_coding::SessionMode::Fresh,
            SessionSnapshot::new(Vec::new()),
        ),
    };
    let (runtime, _) = crate::start_native_runtime_with_session(runtime_config, session_mode)
        .await
        .map_err(|error| error.to_string())?;
    let CodingRuntime {
        handle,
        mut events,
        task,
        session,
        ..
    } = runtime;
    handle
        .set_mode(mode)
        .await
        .map_err(|error| format!("failed to set live mode: {error}"))?;

    // Soft-wait a warm MCP catalog, then bind even if tools are still
    // connecting. Late tools publish onto the next user turn instead of
    // blocking the first prompt.
    let session_id = session
        .map(|session| session.id)
        .ok_or_else(|| "live runtime started without a persistent session".to_string())?;
    let binding = bind_after_mcp_ready(
        handle.wait_mcp_ready(jeikcode_capabilities::mcp::FIRST_TURN_SOFT_WAIT),
        || {
            hub()
                .bind_with_provider(
                    session_id.clone(),
                    working_dir.clone(),
                    provider_name,
                    provider_fingerprint,
                    initial_snapshot,
                    Arc::new(handle.clone()),
                )
                .map_err(|error| format!("live hub bind failed: {error:?}"))
        },
    )
    .await?;
    let event_binding = binding.clone();
    let event_handle = handle.clone();
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            let session_change = match &event.event {
                jeikcode_coding::CodingRuntimeEvent::SessionChanged(changed) => {
                    Some((changed.session_id.clone(), changed.working_dir.clone()))
                }
                _ => None,
            };
            if let jeikcode_coding::CodingRuntimeEvent::SessionNameSuggested { name } = &event.event
            {
                let bucket = jeikcode_capabilities::session::SessionManager::project_hash(
                    &event_binding.working_dir,
                );
                if crate::legacy_convert::apply_ai_catalog_name_in_project(
                    &bucket,
                    &event_binding.session_id,
                    name,
                )
                .is_ok_and(|applied| applied)
                {
                    crate::publish_session_upsert_in_bucket(&bucket, &event_binding.session_id);
                }
            }
            match publish(&event_binding, event) {
                Ok(()) => {}
                Err(HubError::StaleEvent) => {
                    tracing::warn!("discarded stale live runtime event");
                    continue;
                }
                Err(error) => {
                    tracing::warn!("stopping live event forwarding: {error:?}");
                    break;
                }
            }
            if let Some((Some(session_id), working_dir)) = session_change {
                match event_handle.snapshot().await {
                    Ok(snapshot) => {
                        if let Err(error) = hub().commit_runtime_snapshot(
                            &event_binding,
                            session_id,
                            working_dir,
                            snapshot.as_ref().clone(),
                        ) {
                            tracing::warn!("live session snapshot commit failed: {error:?}");
                            break;
                        }
                    }
                    Err(error) => {
                        tracing::warn!("live runtime session snapshot unavailable: {error}");
                    }
                }
            }
        }
        let _ = task.await;
    });
    *owner = Some(HeadlessRuntime {
        binding: binding.clone(),
        handle: handle.clone(),
    });
    drop(owner);
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let _ = reg.open_or_attach(binding.session_id.clone(), binding.working_dir.clone());
    let _ = reg.bind_handle(&binding.session_id, handle, None);
    // Mirror the binding's provider identity into the registry so `/live/message`
    // can detect a stale bound provider on the next request without holding the
    // hub binding. The hub itself is the authority on reload — the registry
    // only caches for fast comparison.
    reg.set_provider_fingerprint(
        &binding.session_id,
        Some(binding.provider_fingerprint.clone()),
    );
    join().map_err(|error| format!("live hub join failed: {error:?}"))
}

#[cfg(test)]
mod tests {
    use super::bind_after_mcp_ready;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[tokio::test]
    async fn headless_bind_waits_for_mcp_catalog_readiness() {
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<()>();
        let (waiting_tx, waiting_rx) = tokio::sync::oneshot::channel::<()>();
        let bound = Arc::new(AtomicBool::new(false));
        let bound_in_task = Arc::clone(&bound);

        let bind_task = tokio::spawn(async move {
            bind_after_mcp_ready(
                async move {
                    waiting_tx.send(()).unwrap();
                    ready_rx.await.expect("readiness sender must stay alive");
                    Ok::<(), &'static str>(())
                },
                || {
                    bound_in_task.store(true, Ordering::Release);
                    Ok(())
                },
            )
            .await
        });

        waiting_rx.await.unwrap();
        assert!(
            !bound.load(Ordering::Acquire),
            "the live hub must remain unbound while MCP tools are unpublished"
        );

        ready_tx.send(()).unwrap();
        bind_task.await.unwrap().unwrap();
        assert!(
            bound.load(Ordering::Acquire),
            "the live hub should bind after MCP tools reach the catalog"
        );
    }

    #[test]
    fn prefer_registry_for_drafts_even_when_hub_view_matches() {
        assert!(super::prefer_registry_decision(
            "draft-1",
            true,
            Some("draft-1"),
            true,
            false,
            false,
        ));
    }

    #[test]
    fn prefer_hub_when_bound_execution_snapshot_is_non_empty() {
        assert!(!super::prefer_registry_decision(
            "sess-a",
            false,
            Some("sess-a"),
            false,
            true,
            true,
        ));
    }

    #[test]
    fn prefer_registry_when_hub_view_matches_but_projection_is_empty() {
        // switch_view_only onto a new session: hub identity == requested, snapshot
        // empty, registry runner owns the transcript.
        assert!(super::prefer_registry_decision(
            "sess-b",
            false,
            Some("sess-b"),
            true,
            true,
            true,
        ));
    }

    #[test]
    fn prefer_registry_when_hub_is_on_another_session() {
        assert!(super::prefer_registry_decision(
            "sess-b",
            false,
            Some("sess-a"),
            false,
            false,
            true,
        ));
    }

    #[test]
    fn delete_release_ignores_view_and_blocks_only_busy_execution() {
        use super::{session_delete_release, SessionDeleteRelease};
        use jeikcode_coding::session_runtime_registry::RuntimeActivity;

        // Viewing an idle catalog session is not ownership.
        assert_eq!(
            session_delete_release("view-a", Some("exec-b"), false, None),
            SessionDeleteRelease::FilesOnly
        );
        // Idle registry runner on a viewed-but-not-executing session: shut it down.
        assert_eq!(
            session_delete_release(
                "view-a",
                Some("exec-b"),
                false,
                Some(RuntimeActivity::Ready)
            ),
            SessionDeleteRelease::ShutdownRegistry
        );
        // Busy registry runner still blocks.
        assert_eq!(
            session_delete_release(
                "view-a",
                Some("exec-b"),
                false,
                Some(RuntimeActivity::Running)
            ),
            SessionDeleteRelease::BlockedBusy
        );
        // Execution session idle: fresh the bound runtime.
        assert_eq!(
            session_delete_release(
                "exec-b",
                Some("exec-b"),
                false,
                Some(RuntimeActivity::Ready)
            ),
            SessionDeleteRelease::FreshExecution
        );
        // Execution session busy: refuse even if the UI composer looks idle.
        assert_eq!(
            session_delete_release("exec-b", Some("exec-b"), true, Some(RuntimeActivity::Ready)),
            SessionDeleteRelease::BlockedBusy
        );
    }

    #[test]
    fn prefer_registry_when_hub_unbound_and_registry_has_entry() {
        assert!(super::prefer_registry_decision(
            "sess-b", false, None, true, false, true,
        ));
        assert!(!super::prefer_registry_decision(
            "sess-b", false, None, true, false, false,
        ));
    }

    #[test]
    fn hub_owns_session_follows_execution_not_the_hub_view() {
        assert!(super::hub_owns_session(
            "tui-a",
            Some("tui-a"),
            Some("tui-a")
        ));
        assert!(super::hub_owns_session("tui-a", Some("tui-a"), None));
        assert!(super::hub_owns_session("tui-a", None, Some("tui-a")));
        assert!(!super::hub_owns_session(
            "web-b",
            Some("tui-a"),
            Some("tui-a")
        ));
        assert!(!super::hub_owns_session("tui-a", None, None));
    }

    #[test]
    fn unique_runtime_plan_observes_an_existing_handle() {
        assert_eq!(
            super::unique_runtime_plan(true),
            super::UniqueRuntimePlan::Observe
        );
        assert_eq!(
            super::unique_runtime_plan(false),
            super::UniqueRuntimePlan::Spawn
        );
    }

    #[test]
    fn session_in_use_detects_prepare_wrapped_lease_error() {
        let error = jeikcode_coding::RuntimeStartError::Prepare(std::io::Error::other(
            r#"session "ed6dc9be-9d25-491f-bab3-c62a8a3ed9f4" is already in use by another runtime"#,
        ));
        assert!(super::runtime_start_is_session_in_use(&error));
        assert!(super::runtime_start_is_session_in_use(
            &jeikcode_coding::RuntimeStartError::SessionInUse {
                id: "ed6dc9be-9d25-491f-bab3-c62a8a3ed9f4".into(),
            }
        ));
    }
}
