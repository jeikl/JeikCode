use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex as StdMutex, OnceLock};

use jeikcode_coding::{CodingRuntime, CodingRuntimeConfig, RuntimeMode, UserInput};
use jeikcode_kernel::message::SessionSnapshot;

use crate::live_hub::HubError;

static EMBEDDED_SESSION_ID: StdMutex<Option<String>> = StdMutex::new(None);
static EMBEDDED_WORKING_DIR: StdMutex<Option<PathBuf>> = StdMutex::new(None);
static REMOTE_COMMAND: StdMutex<Option<tokio::sync::mpsc::UnboundedSender<String>>> =
    StdMutex::new(None);

/// 当前在嵌入式 TUI / 观察者路径投影中的会话 ID。
pub fn live_view_session_id() -> Option<String> {
    EMBEDDED_SESSION_ID
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
}

/// 在仅注册表模式下向 daemon 通告嵌入式 TUI 当前会话与工作目录。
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
}

/// 将斜杠命令输出写入会话注册表视图日志，供所有观察端同步展示。
pub fn publish_command_output_for_session(session_id: &str, working_dir: &Path, text: String) {
    publish_view_event_for_session(
        session_id,
        working_dir,
        jeikcode_coding::session_runtime_registry::SessionViewEvent::CommandOutput(text),
    );
}

pub fn send_remote_command(command: String) -> bool {
    REMOTE_COMMAND
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
        .is_some_and(|sender| sender.send(command).is_ok())
}

static SESSION_DRAFTS: OnceLock<StdMutex<HashMap<String, PathBuf>>> = OnceLock::new();

fn session_drafts() -> &'static StdMutex<HashMap<String, PathBuf>> {
    SESSION_DRAFTS.get_or_init(|| StdMutex::new(HashMap::new()))
}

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

pub fn session_draft_working_dir(session_id: &str) -> Option<PathBuf> {
    session_drafts()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(session_id)
        .cloned()
}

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

/// 进程内唯一会话运行时句柄（仅从 `SessionRuntimeRegistry` 获取）。
pub fn existing_runner_handle(session_id: &str) -> Option<jeikcode_coding::CodingRuntimeHandle> {
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let handle = reg.handle(&session_id.to_string())?;
    (!handle.is_stopped()).then_some(handle)
}

pub async fn wait_for_existing_runner_handle(
    session_id: &str,
) -> Option<jeikcode_coding::CodingRuntimeHandle> {
    for _ in 0..200 {
        if let Some(handle) = existing_runner_handle(session_id) {
            return Some(handle);
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    None
}

/// 将共享运行时句柄发布到 `SessionRuntimeRegistry`。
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

/// 将视图协调事件直接写入 `SessionRuntimeRegistry` 并按需广播全局交互已解决信号。
pub fn publish_view_event_for_session(
    session_id: &str,
    working_dir: &Path,
    event: jeikcode_coding::session_runtime_registry::SessionViewEvent,
) {
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let _ = reg.open_or_attach(session_id.to_string(), working_dir.to_path_buf());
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

/// 在 `SessionRuntimeRegistry` 中启动或附着指定会话运行时。
#[allow(dead_code)]
pub async fn ensure_registry_runner(
    working_dir: PathBuf,
    provider_name: String,
    mode: RuntimeMode,
    session_id: String,
) -> Result<(), String> {
    if existing_runner_handle(&session_id).is_some() {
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
    reg.set_provider_fingerprint(&session_id, Some(provider_fingerprint));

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

/// 读取注册表视图快照（优先内存，其次磁盘目录）。
#[allow(dead_code)]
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

/// 向注册表中的会话提交输入（保持 client_input_id 与持久化消息 ID 一致）。
#[allow(dead_code)]
pub async fn submit_via_registry(
    session_id: &str,
    mut runtime_input: UserInput,
    echo_input: UserInput,
    client_input_id: Option<String>,
) -> Result<jeikcode_coding::SubmitReceipt, String> {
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

pub fn cancel_via_registry(session_id: &str) -> Result<(), String> {
    jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global()
        .cancel(&session_id.to_string())
        .map_err(|error| error.to_string())
}

pub fn live_turn_running(session_id: &str) -> bool {
    jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global()
        .live_turn_session_ids()
        .iter()
        .any(|key| key.as_str() == session_id)
}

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
    if !reg.push_view_event_for_runtime(&key, runtime_instance_id, generation, resolved) {
        return Err(format!(
            "session {session_id} runtime changed before response confirmation"
        ));
    }
    Ok(())
}

fn resolved_model_fingerprint_value(
    resolved: &jeikcode_config::config::provider::ResolvedModelConfig,
) -> serde_json::Value {
    serde_json::json!({
        "selection_id": resolved.selection_id,
        "account_id": resolved.account_id,
        "endpoint_id": resolved.endpoint_id,
        "provider_id": resolved.provider_id,
        "provider_type": resolved.provider_type,
        "base_url": resolved.base_url,
        "api_key": resolved.api_key,
        "model": resolved.model,
        "context_window": resolved.context_window,
        "context_window_override": resolved.context_window_override,
        "max_tokens": resolved.max_tokens,
        "system_prompt": resolved.system_prompt,
        "user_agent": resolved.user_agent,
        "skip_tls_verify": resolved.skip_tls_verify,
        "thinking_type": resolved.thinking_type,
        "thinking_keep": resolved.thinking_keep,
        "reasoning_history": resolved.reasoning_history,
        "reasoning_effort": resolved.reasoning_effort,
        "reasoning_levels": resolved.reasoning_levels,
        "thinking_enabled": resolved.thinking_enabled,
        "thinking_budget": resolved.thinking_budget,
        "capable_model": resolved.capable_model,
        "pricing": resolved.pricing,
        "supports_vision": resolved.accepts_images(),
        "supports_video": resolved.supports_video,
        "supports_audio": resolved.supports_audio,
        "supports_rich_media": resolved.supports_rich_media,
        "reasoning_model": resolved.reasoning_model,
        "compat": resolved.compat,
    })
}

pub fn provider_fingerprint(
    config: &jeikcode_config::config::Config,
    provider_name: &str,
) -> Result<String, String> {
    use sha2::{Digest, Sha256};

    if !config.selection_exists(provider_name) {
        return Err(format!("provider {provider_name:?} not found"));
    }
    let resolved = config
        .resolve_model(Some(provider_name))
        .map_err(|error| format!("resolve provider {provider_name:?} failed: {error}"))?;
    // 仅哈希真正影响当前 provider 运行时构建与 assemble 的字段，避免无关全局字段
    // （如 default_model、default_workdir、auto_update*、无关模型）变动误触发 ReassembleProvider。
    let evaluator = config
        .evaluator_provider
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(|key| {
            let resolved_eval = if key == provider_name {
                None
            } else {
                config
                    .resolve_model(Some(key))
                    .ok()
                    .map(|r| resolved_model_fingerprint_value(&r))
            };
            serde_json::json!({
                "key": key,
                "resolved": resolved_eval,
            })
        });
    let subagent_tiers =
        jeikcode_coding::subagent_tiers::resolve_tier_keys(config, &resolved.model).map(
            |(fast_key, capable_key)| {
                serde_json::json!({
                    "fast": config
                        .resolve_model(Some(&fast_key))
                        .ok()
                        .map(|r| resolved_model_fingerprint_value(&r)),
                    "capable": config
                        .resolve_model(Some(&capable_key))
                        .ok()
                        .map(|r| resolved_model_fingerprint_value(&r)),
                })
            },
        );
    let canonical = serde_json::json!({
        "provider_name": provider_name,
        "resolved": resolved_model_fingerprint_value(&resolved),
        "evaluator": evaluator,
        "subagent": {
            "max_rounds": config.subagent.max_rounds,
            "tiers": subagent_tiers,
        },
        "language": config.language,
        "coding": {
            "connect_timeout_secs": config.coding.connect_timeout_secs,
            "open_timeout_secs": config.coding.open_timeout_secs,
            "ttft_secs": config.coding.ttft_secs,
            "transition_secs": config.coding.transition_secs,
            "streaming_sliding_secs": config.coding.streaming_sliding_secs,
            "first_token_timeout_retries": config.coding.first_token_timeout_retries,
        },
    });
    let bytes = serde_json::to_vec(&canonical)
        .map_err(|error| format!("serialize provider configuration failed: {error}"))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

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

pub(crate) async fn release_idle_registry_runtime_for_mutation(
    session_id: &str,
) -> Result<(), HubError> {
    let key = session_id.to_string();
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let activity = reg.handle(&key).and_then(|_| reg.activity(&key));
    if activity.as_ref().is_some_and(|a| a.is_busy()) {
        return Err(HubError::ActiveTurn);
    }
    let embedded_owned = reg
        .lookup(&key)
        .is_some_and(|entry| entry.runtime_id.is_some());
    if !embedded_owned {
        if let Some(handle) = reg.handle(&key) {
            let _ = handle.shutdown().await;
            let _ = reg.force_remove(&key);
        }
    }
    Ok(())
}

pub(crate) async fn refresh_hub_snapshot_after_mutation(session_id: &str) -> Result<(), HubError> {
    let key = session_id.to_string();
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    if let Some(entry) = reg.lookup(&key) {
        if reg.activity(&key).as_ref().is_some_and(|a| a.is_busy()) {
            return Err(HubError::ActiveTurn);
        }
        if let Some(handle) = reg.handle(&key) {
            if entry.runtime_id.is_some() {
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
    let target_dir = if let Some(draft_dir) = session_draft_working_dir(&session_id) {
        draft_dir
    } else if let Some(view) =
        crate::legacy_convert::load_catalog_session_view_any_project(&session_id)
            .map_err(|error| HubError::RuntimeRejected(error.to_string()))?
    {
        PathBuf::from(&view.meta.working_dir)
    } else {
        return Err(HubError::RuntimeRejected(format!(
            "session {session_id:?} not found in catalog"
        )));
    };
    Ok(jeikcode_coding::SessionChanged {
        generation: jeikcode_coding::RuntimeGeneration(0),
        session_id: Some(session_id),
        working_dir: target_dir,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionDeleteRelease {
    BlockedBusy,
    ShutdownRegistry,
    FilesOnly,
}

pub(crate) fn session_delete_release(
    registry_activity: Option<jeikcode_coding::session_runtime_registry::RuntimeActivity>,
) -> SessionDeleteRelease {
    match registry_activity {
        Some(activity) if activity.is_busy() => SessionDeleteRelease::BlockedBusy,
        Some(_) => SessionDeleteRelease::ShutdownRegistry,
        None => SessionDeleteRelease::FilesOnly,
    }
}

pub async fn release_idle_session_for_delete(session_id: &str) -> Result<(), HubError> {
    let key = session_id.to_string();
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let activity = reg.handle(&key).and_then(|_| reg.activity(&key));
    match session_delete_release(activity) {
        SessionDeleteRelease::BlockedBusy => Err(HubError::ActiveTurn),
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

pub async fn force_release_session_for_purge(session_id: &str) -> bool {
    let key = session_id.to_string();
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let _ = reg.cancel(&key);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(1200);
    loop {
        let reg_busy = reg
            .handle(&key)
            .and_then(|_| reg.activity(&key))
            .is_some_and(|a| a.is_busy());
        if !reg_busy || tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let released = if let Some(handle) = reg.handle(&key) {
        let instance_id = handle.instance_id().to_string();
        match tokio::time::timeout(std::time::Duration::from_millis(400), handle.shutdown()).await {
            Ok(_) => {
                let _ = reg.detach_if_runtime_instance(&key, &instance_id);
                true
            }
            Err(_) => {
                // 超时不强制 remove，避免把仍在运行的 runtime 与注册表脱管。
                tracing::warn!(
                    session_id = %session_id,
                    runtime_instance_id = %instance_id,
                    "force_release_session_for_purge: shutdown timed out; keeping registry entry attached"
                );
                false
            }
        }
    } else {
        let _ = reg.force_remove(&key);
        true
    };
    let _ = take_session_draft(session_id);
    let _ = take_session_draft_provider(session_id);
    let _ = take_session_draft_effort(session_id);
    released
}

fn load_snapshot(working_dir: &Path, session_id: &str) -> Result<SessionSnapshot, String> {
    let bucket = jeikcode_capabilities::session::SessionManager::project_hash(working_dir);
    crate::legacy_convert::load_catalog_session_view_in_project(&bucket, session_id)
        .map_err(|error| error.to_string())?
        .map(|session| session.snapshot)
        .ok_or_else(|| format!("session {session_id:?} not found"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn delete_release_blocks_only_busy_registry_runtime() {
        use super::{session_delete_release, SessionDeleteRelease};
        use jeikcode_coding::session_runtime_registry::RuntimeActivity;

        assert_eq!(
            session_delete_release(None),
            SessionDeleteRelease::FilesOnly
        );
        assert_eq!(
            session_delete_release(Some(RuntimeActivity::Ready)),
            SessionDeleteRelease::ShutdownRegistry
        );
        assert_eq!(
            session_delete_release(Some(RuntimeActivity::Running)),
            SessionDeleteRelease::BlockedBusy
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

    #[test]
    fn provider_fingerprint_ignores_unrelated_global_and_provider_changes() {
        let mut config: jeikcode_config::config::Config = serde_json::from_value(serde_json::json!({
            "default_model": "sel",
            "default_workdir": "/tmp/a",
            "auto_update": false,
            "provider_accounts": {
                "acct": { "provider": "openai", "base_url": "https://example.test/v1", "api_key": "k1" },
                "other": { "provider": "openai", "base_url": "https://other.test/v1", "api_key": "k2" }
            },
            "models": {
                "sel": { "account": "acct", "model": "gpt-5", "context_window": 128000 },
                "other/m": { "account": "other", "model": "gpt-4o", "context_window": 64000 }
            }
        }))
        .unwrap();

        let base = super::provider_fingerprint(&config, "sel").unwrap();

        config.default_model = Some("other/m".into());
        config.default_workdir = Some("/tmp/b".into());
        config.auto_update = true;
        config.auto_update_interval_mins = 90;
        config.update_region = Some("china".into());
        config.update_mirror = Some("https://mirror.example".into());
        config.mcp.session.idle_ttl_secs = 123;
        config.models.get_mut("other/m").unwrap().context_window = Some(32000);
        config.provider_accounts.get_mut("other").unwrap().base_url =
            Some("https://changed-other.test/v1".into());
        assert_eq!(
            base,
            super::provider_fingerprint(&config, "sel").unwrap(),
            "unrelated global and provider edits must not invalidate active provider fingerprint"
        );

        config.provider_accounts.get_mut("acct").unwrap().api_key = Some("k1-rotated".into());
        assert_ne!(
            base,
            super::provider_fingerprint(&config, "sel").unwrap(),
            "target account api_key change must invalidate fingerprint"
        );
    }

    #[test]
    fn provider_fingerprint_tracks_target_model_effort_and_timeout_changes() {
        let mut config: jeikcode_config::config::Config =
            serde_json::from_value(serde_json::json!({
                "default_model": "sel",
                "provider_accounts": {
                    "acct": { "provider": "openai", "base_url": "https://example.test/v1" }
                },
                "models": {
                    "sel": { "account": "acct", "model": "gpt-5", "context_window": 128000 }
                }
            }))
            .unwrap();

        let base = super::provider_fingerprint(&config, "sel").unwrap();

        let mut effort_changed = config.clone();
        effort_changed
            .models
            .get_mut("sel")
            .unwrap()
            .reasoning_effort = Some("max".into());
        assert_ne!(
            base,
            super::provider_fingerprint(&effort_changed, "sel").unwrap()
        );

        config.coding.open_timeout_secs += 10;
        assert_ne!(base, super::provider_fingerprint(&config, "sel").unwrap());
    }
}
