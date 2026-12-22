//! 进程内统一会话宿主（方案 A）：
//! - 收口 TUI 与 WebUI 共用的 `submit_turn` / `submit_steer` / `cancel_steer` / PTY 任务操作；
//! - 强回执语义：禁止无 ack 提前广播 `InputAccepted` 或悬空 `SteerPending`；
//! - TUI 忙态/休眠态默认发送等价于 WebUI「创建 steer 卡片并点击转向（`urgent: false`）」，
//!   `Esc` 急发等价于 WebUI「立即发送（`urgent: true`）」。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use jeikcode_capabilities::tools::bash_runtime::{
    self, ActiveBackgroundTask, LivePtyOutputSnapshot, WriteUserStdinError,
};
use jeikcode_coding::session_runtime_registry::{
    RuntimeActivity, SessionRuntimeRegistry, SessionViewEvent, SubscribeSinceOutcome,
};
use jeikcode_coding::{
    CodingRuntimeHandle, DriverCommand, LocalContextInput, RuntimeMode, SubmitReceipt, UserInput,
};
use jeikcode_kernel::event::{RequestId, SteeredInput};
use jeikcode_kernel::task_coordinator::CancelScope;
use jeikcode_kernel::tool::TaskKind;
use serde::{Deserialize, Serialize};

/// 会话打开/切换/重连时的权威快照元数据（单一 `registry_seq` 基准）。
#[derive(Debug, Clone)]
pub struct SessionOpenSnapshot {
    pub session_id: String,
    pub activity: RuntimeActivity,
    pub oldest_seq: u64,
    pub latest_seq: u64,
    pub turn_started_at_ms: Option<u64>,
    pub paused_since_ms: Option<u64>,
    pub accumulated_paused_ms: u64,
    pub pending_steer_ids: Vec<String>,
    pub tasks: Vec<TaskView>,
}

/// 宿主写操作强回执：新回合提交结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubmitAck {
    AcceptedNewTurn {
        client_input_id: String,
        turn_id: u64,
    },
    SteeredIntoActiveTurn {
        client_input_id: String,
        turn_id: u64,
        woke_held_turn: bool,
    },
    Rejected {
        reason: String,
    },
}

/// 宿主写操作强回执：转向提交结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SteerAck {
    SteerPending {
        client_input_id: String,
        turn_id: u64,
    },
    WokeHeldTurn {
        client_input_id: String,
        turn_id: u64,
    },
    Rejected {
        reason: String,
    },
}

/// 宿主任务视图 DTO（可直接序列化供未来 `RemoteWsSessionClient` 复用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskView {
    pub task_id: String,
    pub command: String,
    pub pid: u32,
    pub uptime_secs: u64,
    pub log_path: String,
    pub pty: bool,
    pub input_owner: Option<String>,
    pub owner_epoch: u64,
    pub kind: TaskKind,
    pub is_handoff: bool,
}

impl From<&ActiveBackgroundTask> for TaskView {
    fn from(task: &ActiveBackgroundTask) -> Self {
        Self {
            task_id: task.task_id.clone(),
            command: task.command.clone(),
            pid: task.pid,
            uptime_secs: task.uptime_secs,
            log_path: task.log_path.clone(),
            pty: task.pty,
            input_owner: task.input_owner.clone(),
            owner_epoch: task.owner_epoch,
            kind: task.kind,
            is_handoff: task.kind == TaskKind::UserHandoff,
        }
    }
}

/// 宿主 PTY 写入回执（携带 `owner_epoch` 防止与自动回交竞态丢字）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WriteStdinAck {
    Ok {
        owner_epoch: u64,
    },
    LockedByAgent {
        current_epoch: u64,
    },
    OwnerChanged {
        current_epoch: u64,
        current_owner: String,
    },
    TaskExited,
    Failed {
        reason: String,
    },
}

/// 可序列化、可跨进程复用的会话客户端契约（方案 A 边界）。
/// 当前进程内由 [`InProcessSessionHost`] 实现；未来接远端 `--host` 只需新增 WS 实现。
#[allow(async_fn_in_trait)]
pub trait SessionClient: Send + Sync {
    async fn open_session(
        &self,
        session_id: &str,
        working_dir: &Path,
    ) -> Result<SessionOpenSnapshot, String>;

    fn subscribe(
        &self,
        session_id: &str,
        working_dir: &Path,
        after_seq: Option<u64>,
    ) -> Result<SubscribeSinceOutcome, String>;

    async fn submit_turn(
        &self,
        session_id: &str,
        working_dir: &Path,
        input: UserInput,
    ) -> SubmitAck;

    async fn submit_steer(
        &self,
        session_id: &str,
        working_dir: &Path,
        input: UserInput,
        urgent: bool,
    ) -> SteerAck;

    async fn cancel_steer(
        &self,
        session_id: &str,
        working_dir: &Path,
        client_input_id: &str,
        text: Option<String>,
        display_text: Option<String>,
    ) -> Result<(), String>;

    async fn cancel_turn(&self, session_id: &str) -> Result<(), String>;

    async fn respond_request(
        &self,
        session_id: &str,
        request_id: RequestId,
        value: serde_json::Value,
    ) -> Result<(), String>;

    async fn set_mode(&self, session_id: &str, mode: RuntimeMode) -> Result<(), String>;

    async fn compact(&self, session_id: &str, focus: Option<String>) -> Result<(), String>;

    fn start_goal(&self, session_id: &str, condition: String) -> Result<(), String>;

    fn pause_goal(&self, session_id: &str) -> Result<(), String>;

    fn stop_goal(&self, session_id: &str) -> Result<(), String>;

    fn queue_local_context(&self, session_id: &str, input: LocalContextInput)
        -> Result<(), String>;

    async fn shutdown_session(&self, session_id: &str) -> Result<(), String>;

    fn has_live_runner(&self, session_id: &str) -> bool;

    fn set_session_activity(&self, session_id: &str, working_dir: &Path, activity: RuntimeActivity);

    fn retain_sessions(&self, keep: &HashSet<String>);

    fn session_id_for_runtime_id(&self, runtime_id: u64) -> Option<String>;

    fn publish_view_event(&self, session_id: &str, working_dir: &Path, event: SessionViewEvent);

    fn publish_command_output(&self, session_id: &str, working_dir: &Path, text: String);

    fn provider_fingerprint(
        &self,
        config: &jeikcode_config::config::Config,
        provider_name: &str,
    ) -> Result<String, String>;

    fn register_embedded_session(
        &self,
        session_id: String,
        working_dir: PathBuf,
        provider_fingerprint: Option<String>,
    );

    async fn enqueue_queued_input(
        &self,
        session_id: &str,
        input: UserInput,
    ) -> Result<String, String>;

    async fn retire_queued_input(&self, session_id: &str, client_input_id: &str);

    fn list_tasks(&self, session_id: &str) -> Vec<TaskView>;

    fn read_task_output(&self, task_id: &str, max_bytes: usize) -> Option<LivePtyOutputSnapshot>;

    fn kill_task(&self, session_id: &str, task_id: &str) -> usize;

    fn write_task_stdin(
        &self,
        task_id: &str,
        expected_owner_epoch: Option<u64>,
        data: &str,
    ) -> WriteStdinAck;

    fn set_task_input_owner(&self, task_id: &str, user_owned: bool)
        -> Result<&'static str, String>;
}

/// 进程内唯一会话宿主实现：TUI 与 `/webui` 共用同一份持久化、去重与广播逻辑。
#[derive(Debug, Default, Clone, Copy)]
pub struct InProcessSessionHost;

impl InProcessSessionHost {
    pub const fn new() -> Self {
        Self
    }

    /// 进程内桥接：将本地持有的运行时句柄登记到注册表（不泄漏进 `SessionClient` trait）。
    pub fn bind_local_handle(
        &self,
        session_id: &str,
        working_dir: &Path,
        handle: CodingRuntimeHandle,
        runtime_id: Option<u64>,
    ) -> bool {
        let reg = SessionRuntimeRegistry::global();
        let key = session_id.to_string();
        let _ = reg.open_or_attach(key.clone(), working_dir.to_path_buf());
        reg.bind_handle(&key, handle, runtime_id)
    }

    /// 进程内桥接：向注册表推送本地运行时观察事件（不泄漏进 `SessionClient` trait）。
    pub fn publish_local_runtime_event(
        &self,
        session_id: &str,
        working_dir: &Path,
        handle: Option<CodingRuntimeHandle>,
        runtime_id: Option<u64>,
        generation: u64,
        event: jeikcode_coding::CodingRuntimeEvent,
    ) {
        let reg = SessionRuntimeRegistry::global();
        let key = session_id.to_string();
        let _ = reg.open_or_attach(key.clone(), working_dir.to_path_buf());
        if let Some(handle) = handle {
            let instance_id = handle.instance_id().to_string();
            if reg.bind_handle(&key, handle, runtime_id) {
                let _ = reg.push_runtime_event_for_runtime(&key, &instance_id, generation, event);
            }
            return;
        }
        let _ = reg.push_runtime_event(&key, generation, event);
    }

    /// 进程内桥接：查询指定会话的注册表元数据，供 TUI 同步时钟使用。
    pub fn lookup_turn_clock(&self, session_id: &str) -> Option<(Option<u64>, Option<u64>, u64)> {
        let entry = SessionRuntimeRegistry::global().lookup(&session_id.to_string())?;
        entry.activity.is_live_turn().then_some((
            entry.turn_started_at_ms,
            entry.paused_since_ms,
            entry.accumulated_paused_ms,
        ))
    }

    /// 进程内桥接：获取已有共享运行时句柄（不泄漏进 `SessionClient` trait）。
    pub fn existing_runner_handle(&self, session_id: &str) -> Option<CodingRuntimeHandle> {
        crate::native_live::existing_runner_handle(session_id)
    }
}

fn ensure_client_input_id(mut input: UserInput) -> (UserInput, String) {
    let cid = input
        .id
        .clone()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| format!("u-{}", uuid::Uuid::new_v4()));
    input.id = Some(cid.clone());
    (input, cid)
}

fn queue_item_from_user_input(
    client_id: &str,
    input: &UserInput,
    kind: &str,
) -> crate::QueuedMessageItem {
    let display = input
        .display_text
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| input.text.clone());
    let now_ms = u64::try_from(jeikcode_capabilities::session::now_ms()).unwrap_or(0);
    crate::QueuedMessageItem {
        id: serde_json::Value::String(client_id.to_string()),
        client_input_id: Some(client_id.to_string()),
        text: display,
        context_references: Vec::new(),
        reference_labels: Vec::new(),
        images: (!input.images.is_empty()).then(|| {
            serde_json::Value::Array(
                input
                    .images
                    .iter()
                    .map(|img| {
                        serde_json::json!({
                            "media_type": img.media_type,
                            "data": img.data,
                        })
                    })
                    .collect(),
            )
        }),
        kind: kind.to_string(),
        approval_mode: None,
        created_at: Some(now_ms),
        force_send: None,
    }
}

fn resolve_handle(session_id: &str) -> Result<CodingRuntimeHandle, String> {
    crate::native_live::existing_runner_handle(session_id)
        .ok_or_else(|| format!("session {session_id} has no live runtime handle"))
}

fn publish_view(
    session_id: &str,
    working_dir: &Path,
    handle: &CodingRuntimeHandle,
    view: SessionViewEvent,
) {
    let reg = SessionRuntimeRegistry::global();
    let key = session_id.to_string();
    let _ = reg.open_or_attach(key.clone(), working_dir.to_path_buf());
    let _ = reg.bind_handle(&key, handle.clone(), None);
    let _ = reg.push_view_event(&key, view);
}

impl SessionClient for InProcessSessionHost {
    async fn open_session(
        &self,
        session_id: &str,
        working_dir: &Path,
    ) -> Result<SessionOpenSnapshot, String> {
        let reg = SessionRuntimeRegistry::global();
        let key = session_id.to_string();
        let _ = reg
            .open_or_attach(key.clone(), working_dir.to_path_buf())
            .map_err(|err| err.to_string())?;
        let entry = reg.lookup(&key);
        let (oldest_seq, latest_seq, pending_steer_ids) =
            reg.open_snapshot_meta(&key).unwrap_or((0, 0, Vec::new()));
        let tasks = self.list_tasks(session_id);
        Ok(SessionOpenSnapshot {
            session_id: key,
            activity: entry
                .as_ref()
                .map_or(RuntimeActivity::Starting, |e| e.activity),
            oldest_seq,
            latest_seq,
            turn_started_at_ms: entry.as_ref().and_then(|e| e.turn_started_at_ms),
            paused_since_ms: entry.as_ref().and_then(|e| e.paused_since_ms),
            accumulated_paused_ms: entry.as_ref().map_or(0, |e| e.accumulated_paused_ms),
            pending_steer_ids,
            tasks,
        })
    }

    fn subscribe(
        &self,
        session_id: &str,
        working_dir: &Path,
        after_seq: Option<u64>,
    ) -> Result<SubscribeSinceOutcome, String> {
        SessionRuntimeRegistry::global()
            .subscribe_since(
                &session_id.to_string(),
                working_dir.to_path_buf(),
                after_seq,
            )
            .map_err(|err| err.to_string())
    }

    async fn submit_turn(
        &self,
        session_id: &str,
        working_dir: &Path,
        input: UserInput,
    ) -> SubmitAck {
        let handle = match resolve_handle(session_id) {
            Ok(h) => h,
            Err(reason) => return SubmitAck::Rejected { reason },
        };
        let (input, client_input_id) = ensure_client_input_id(input);
        let echo_input = input.clone();
        match handle.submit_steer_with_held_state(input, false).await {
            Ok((SubmitReceipt::Started { turn_id, .. }, _)) => {
                publish_view(
                    session_id,
                    working_dir,
                    &handle,
                    SessionViewEvent::InputAccepted {
                        input: echo_input,
                        client_input_id: Some(client_input_id.clone()),
                    },
                );
                crate::publish_global(crate::GlobalWireEvent::Activity {
                    session_id: session_id.to_string(),
                    running: true,
                    terminal: None,
                    status: None,
                });
                SubmitAck::AcceptedNewTurn {
                    client_input_id,
                    turn_id,
                }
            }
            Ok((SubmitReceipt::Steered { turn_id, .. }, woke_held_turn)) => {
                // 冷启动/状态滞后导致实际走入在途或唤醒休眠时，不再错误广播 InputAccepted。
                if woke_held_turn {
                    let steered_input = SteeredInput {
                        text: echo_input.text.clone(),
                        images: echo_input.images.clone(),
                        message_id: Some(client_input_id.clone()),
                        display_text: echo_input.display_text.clone(),
                    };
                    publish_view(
                        session_id,
                        working_dir,
                        &handle,
                        SessionViewEvent::Steered {
                            count: 1,
                            inputs: vec![steered_input],
                            client_input_ids: vec![Some(client_input_id.clone())],
                            anchor_message_id: None,
                            woke_held_turn: true,
                        },
                    );
                } else {
                    publish_view(
                        session_id,
                        working_dir,
                        &handle,
                        SessionViewEvent::SteerPending {
                            text: echo_input.text,
                            display_text: echo_input.display_text,
                            images: echo_input.images,
                            client_input_id: Some(client_input_id.clone()),
                        },
                    );
                }
                crate::publish_global(crate::GlobalWireEvent::Activity {
                    session_id: session_id.to_string(),
                    running: true,
                    terminal: None,
                    status: None,
                });
                SubmitAck::SteeredIntoActiveTurn {
                    client_input_id,
                    turn_id,
                    woke_held_turn,
                }
            }
            Err(error) => SubmitAck::Rejected {
                reason: error.to_string(),
            },
        }
    }

    async fn submit_steer(
        &self,
        session_id: &str,
        working_dir: &Path,
        input: UserInput,
        urgent: bool,
    ) -> SteerAck {
        let handle = match resolve_handle(session_id) {
            Ok(h) => h,
            Err(reason) => return SteerAck::Rejected { reason },
        };
        let (input, client_input_id) = ensure_client_input_id(input);
        let display_text = input
            .display_text
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| input.text.clone());
        let now_ms = u64::try_from(jeikcode_capabilities::session::now_ms()).unwrap_or(0);

        // 先按 WebUI `/chat/steer/admit` 完全相同的契约持久登记 steer 卡片，
        // 确保打开或刷新 `/webui` 看到的是同一张同 ID 卡片。
        let persisted = jeikcode_capabilities::session::SessionInput {
            id: client_input_id.clone(),
            seq: 0,
            session_id: session_id.to_string(),
            delivery: "steer".into(),
            status: "admitted".into(),
            text: display_text.clone(),
            images: input.images.clone(),
            created_at: now_ms,
            message_id: None,
            operation_id: None,
            anchor_message_id: None,
            turn_id: None,
        };
        let _ = crate::append_session_input_async(persisted).await;
        let steering_card = queue_item_from_user_input(&client_input_id, &input, "steering");
        crate::update_chat_queue_steer_state_with_chats(
            None,
            session_id,
            &client_input_id,
            "steering",
            Some(steering_card),
        )
        .await;

        let echo_input = input.clone();
        match handle.submit_steer_with_held_state(input, urgent).await {
            Ok((receipt, woke_held_turn)) => {
                let turn_id = match receipt {
                    SubmitReceipt::Steered { turn_id, .. }
                    | SubmitReceipt::Started { turn_id, .. } => turn_id,
                };
                if woke_held_turn || matches!(receipt, SubmitReceipt::Started { .. }) {
                    // 唤醒休眠 held_turn（或回合刚收尾自然开启新回合）时内核不发 AgentEvent::Steered，
                    // 由宿主当场结算持久卡片并广播闭合事件，彻底杜绝悬空卡片。
                    let steered_input = SteeredInput {
                        text: echo_input.text.clone(),
                        images: echo_input.images.clone(),
                        message_id: Some(client_input_id.clone()),
                        display_text: echo_input.display_text.clone(),
                    };
                    crate::settle_runtime_steer_fold(
                        session_id,
                        std::slice::from_ref(&steered_input),
                        vec![Some(client_input_id.clone())],
                        None,
                    )
                    .await;
                    if woke_held_turn {
                        publish_view(
                            session_id,
                            working_dir,
                            &handle,
                            SessionViewEvent::Steered {
                                count: 1,
                                inputs: vec![steered_input],
                                client_input_ids: vec![Some(client_input_id.clone())],
                                anchor_message_id: None,
                                woke_held_turn: true,
                            },
                        );
                    } else {
                        publish_view(
                            session_id,
                            working_dir,
                            &handle,
                            SessionViewEvent::InputAccepted {
                                input: echo_input,
                                client_input_id: Some(client_input_id.clone()),
                            },
                        );
                    }
                    crate::publish_global(crate::GlobalWireEvent::Activity {
                        session_id: session_id.to_string(),
                        running: true,
                        terminal: None,
                        status: None,
                    });
                    SteerAck::WokeHeldTurn {
                        client_input_id,
                        turn_id,
                    }
                } else {
                    crate::mark_input_submitted_async(session_id, &client_input_id).await;
                    let steer_card =
                        queue_item_from_user_input(&client_input_id, &echo_input, "steer");
                    crate::update_chat_queue_steer_state_with_chats(
                        None,
                        session_id,
                        &client_input_id,
                        "steer",
                        Some(steer_card),
                    )
                    .await;
                    publish_view(
                        session_id,
                        working_dir,
                        &handle,
                        SessionViewEvent::SteerPending {
                            text: echo_input.text,
                            display_text: echo_input.display_text,
                            images: echo_input.images,
                            client_input_id: Some(client_input_id.clone()),
                        },
                    );
                    crate::publish_global(crate::GlobalWireEvent::Activity {
                        session_id: session_id.to_string(),
                        running: true,
                        terminal: None,
                        status: None,
                    });
                    SteerAck::SteerPending {
                        client_input_id,
                        turn_id,
                    }
                }
            }
            Err(error) => {
                crate::mark_input_rejected_async(session_id, &client_input_id).await;
                crate::retire_folded_steers_from_queue(
                    session_id,
                    &[(Some(client_input_id.clone()), None)],
                )
                .await;
                publish_view(
                    session_id,
                    working_dir,
                    &handle,
                    SessionViewEvent::SteerCancelled {
                        text: Some(echo_input.text),
                        display_text: echo_input.display_text,
                        client_input_id: Some(client_input_id),
                    },
                );
                SteerAck::Rejected {
                    reason: error.to_string(),
                }
            }
        }
    }

    async fn cancel_steer(
        &self,
        session_id: &str,
        working_dir: &Path,
        client_input_id: &str,
        text: Option<String>,
        display_text: Option<String>,
    ) -> Result<(), String> {
        let handle = resolve_handle(session_id)?;
        handle
            .cancel_steer(text.clone(), Some(client_input_id.to_string()))
            .await
            .map_err(|e| e.to_string())?;
        crate::mark_input_rejected_async(session_id, client_input_id).await;
        crate::retire_folded_steers_from_queue(
            session_id,
            &[(Some(client_input_id.to_string()), None)],
        )
        .await;
        publish_view(
            session_id,
            working_dir,
            &handle,
            SessionViewEvent::SteerCancelled {
                text,
                display_text,
                client_input_id: Some(client_input_id.to_string()),
            },
        );
        Ok(())
    }

    async fn cancel_turn(&self, session_id: &str) -> Result<(), String> {
        resolve_handle(session_id)?
            .cancel()
            .await
            .map_err(|err| err.to_string())
    }

    async fn respond_request(
        &self,
        session_id: &str,
        request_id: RequestId,
        value: serde_json::Value,
    ) -> Result<(), String> {
        resolve_handle(session_id)?
            .respond(request_id, value)
            .await
            .map_err(|err| err.to_string())
    }

    async fn set_mode(&self, session_id: &str, mode: RuntimeMode) -> Result<(), String> {
        resolve_handle(session_id)?
            .set_mode(mode)
            .await
            .map_err(|err| err.to_string())
    }

    async fn compact(&self, session_id: &str, focus: Option<String>) -> Result<(), String> {
        resolve_handle(session_id)?
            .compact(focus)
            .map_err(|err| err.to_string())
    }

    fn start_goal(&self, session_id: &str, condition: String) -> Result<(), String> {
        resolve_handle(session_id)?
            .dispatch(DriverCommand::StartGoal(condition))
            .map_err(|err| err.to_string())
    }

    fn pause_goal(&self, session_id: &str) -> Result<(), String> {
        resolve_handle(session_id)?
            .dispatch(DriverCommand::PauseGoal)
            .map_err(|err| err.to_string())
    }

    fn stop_goal(&self, session_id: &str) -> Result<(), String> {
        resolve_handle(session_id)?
            .dispatch(DriverCommand::StopGoal)
            .map_err(|err| err.to_string())
    }

    fn queue_local_context(
        &self,
        session_id: &str,
        input: LocalContextInput,
    ) -> Result<(), String> {
        resolve_handle(session_id)?
            .dispatch(DriverCommand::QueueLocalContext(input))
            .map_err(|err| err.to_string())
    }

    async fn shutdown_session(&self, session_id: &str) -> Result<(), String> {
        resolve_handle(session_id)?
            .shutdown()
            .await
            .map(|_| ())
            .map_err(|err| err.to_string())
    }

    fn has_live_runner(&self, session_id: &str) -> bool {
        crate::native_live::existing_runner_handle(session_id).is_some()
    }

    fn set_session_activity(
        &self,
        session_id: &str,
        working_dir: &Path,
        activity: RuntimeActivity,
    ) {
        let reg = SessionRuntimeRegistry::global();
        let key = session_id.to_string();
        if reg
            .open_or_attach(key.clone(), working_dir.to_path_buf())
            .is_ok()
            && reg.activity(&key) != Some(activity)
        {
            reg.set_activity(&key, activity);
        }
    }

    fn retain_sessions(&self, keep: &HashSet<String>) {
        SessionRuntimeRegistry::global().retain_sessions(keep);
    }

    fn session_id_for_runtime_id(&self, runtime_id: u64) -> Option<String> {
        SessionRuntimeRegistry::global().session_id_for_runtime_id(runtime_id)
    }

    fn publish_view_event(&self, session_id: &str, working_dir: &Path, event: SessionViewEvent) {
        crate::native_live::publish_view_event_for_session(session_id, working_dir, event);
    }

    fn publish_command_output(&self, session_id: &str, working_dir: &Path, text: String) {
        crate::native_live::publish_command_output_for_session(session_id, working_dir, text);
    }

    fn provider_fingerprint(
        &self,
        config: &jeikcode_config::config::Config,
        provider_name: &str,
    ) -> Result<String, String> {
        crate::native_live::provider_fingerprint(config, provider_name)
    }

    fn register_embedded_session(
        &self,
        session_id: String,
        working_dir: PathBuf,
        provider_fingerprint: Option<String>,
    ) {
        crate::native_live::register_registry_embedded_session(
            session_id,
            working_dir,
            provider_fingerprint,
        );
    }

    async fn enqueue_queued_input(
        &self,
        session_id: &str,
        input: UserInput,
    ) -> Result<String, String> {
        let (input, client_input_id) = ensure_client_input_id(input);
        let display_text = input
            .display_text
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| input.text.clone());
        let now_ms = u64::try_from(jeikcode_capabilities::session::now_ms()).unwrap_or(0);
        let persisted = jeikcode_capabilities::session::SessionInput {
            id: client_input_id.clone(),
            seq: 0,
            session_id: session_id.to_string(),
            delivery: "queue".into(),
            status: "admitted".into(),
            text: display_text,
            images: input.images.clone(),
            created_at: now_ms,
            message_id: None,
            operation_id: None,
            anchor_message_id: None,
            turn_id: None,
        };
        let _ = crate::append_session_input_async(persisted).await;
        let card = queue_item_from_user_input(&client_input_id, &input, "queue");
        crate::update_chat_queue_steer_state_with_chats(
            None,
            session_id,
            &client_input_id,
            "queue",
            Some(card),
        )
        .await;
        Ok(client_input_id)
    }

    async fn retire_queued_input(&self, session_id: &str, client_input_id: &str) {
        if client_input_id.trim().is_empty() {
            return;
        }
        crate::mark_input_rejected_async(session_id, client_input_id).await;
        crate::retire_folded_steers_from_queue(
            session_id,
            &[(Some(client_input_id.to_string()), None)],
        )
        .await;
    }

    fn list_tasks(&self, session_id: &str) -> Vec<TaskView> {
        bash_runtime::active_background_tasks_for_session(session_id)
            .iter()
            .map(TaskView::from)
            .collect()
    }

    fn read_task_output(&self, task_id: &str, max_bytes: usize) -> Option<LivePtyOutputSnapshot> {
        bash_runtime::read_live_pty_output(task_id, max_bytes)
    }

    fn kill_task(&self, session_id: &str, task_id: &str) -> usize {
        bash_runtime::cancel_tasks_for_session(session_id, CancelScope::SingleTask(task_id.into()))
    }

    fn write_task_stdin(
        &self,
        task_id: &str,
        expected_owner_epoch: Option<u64>,
        data: &str,
    ) -> WriteStdinAck {
        match bash_runtime::write_user_stdin_for_task_checked(task_id, expected_owner_epoch, data) {
            Ok(owner_epoch) => WriteStdinAck::Ok { owner_epoch },
            Err(WriteUserStdinError::LockedByAgent { current_epoch, .. }) => {
                WriteStdinAck::LockedByAgent { current_epoch }
            }
            Err(WriteUserStdinError::OwnerChanged {
                current_epoch,
                current_owner,
                ..
            }) => WriteStdinAck::OwnerChanged {
                current_epoch,
                current_owner,
            },
            Err(WriteUserStdinError::NotFound(_)) => WriteStdinAck::TaskExited,
            Err(err) => WriteStdinAck::Failed {
                reason: err.to_string(),
            },
        }
    }

    fn set_task_input_owner(
        &self,
        task_id: &str,
        user_owned: bool,
    ) -> Result<&'static str, String> {
        let (owner, return_event, runtime) =
            bash_runtime::set_user_input_takeover_for_task_with_report(task_id, user_owned)?;
        if let (Some(event), Some(coord)) = (return_event, runtime.coordinator()) {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    coord.push_task_update(vec![event]).await;
                });
            }
        }
        Ok(owner)
    }
}

/// 全局单次启动 `bash_runtime::subscribe_tasks_changed()` → `publish_tasks_changed` 转发桥。
/// 确保 `wait(pty_to_user=true)`、后台升级、自动回交、任务退出与 TUI `Esc` 释放
/// 都毫秒级同步到所有 WebUI 客户端。
pub(crate) fn spawn_tasks_changed_bridge() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let mut rx = bash_runtime::subscribe_tasks_changed();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(session_id) => crate::publish_tasks_changed(&session_id),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_client_input_id_preserves_caller_id_and_mints_when_missing() {
        let mut with_id = UserInput::from("hi");
        with_id.id = Some("u-fixed".into());
        let (out, cid) = ensure_client_input_id(with_id);
        assert_eq!(cid, "u-fixed");
        assert_eq!(out.id.as_deref(), Some("u-fixed"));

        let (minted, cid2) = ensure_client_input_id(UserInput::from("auto"));
        assert!(cid2.starts_with("u-"));
        assert_eq!(minted.id.as_deref(), Some(cid2.as_str()));
    }

    #[tokio::test]
    async fn open_session_and_subscribe_share_registry_sequence_space() {
        let sid = format!("host-open-{}", uuid::Uuid::new_v4());
        let dir = std::env::temp_dir();
        let host = InProcessSessionHost::new();
        let snap = host.open_session(&sid, &dir).await.unwrap();
        assert_eq!(snap.session_id, sid);
        assert_eq!(snap.latest_seq, 0);

        let reg = SessionRuntimeRegistry::global();
        reg.push_view_event(&sid, SessionViewEvent::CommandOutput("hello".into()));
        let snap2 = host.open_session(&sid, &dir).await.unwrap();
        assert!(snap2.latest_seq >= snap.latest_seq);

        let sub = host.subscribe(&sid, &dir, Some(snap2.latest_seq)).unwrap();
        assert!(!sub.resync_required);
        assert!(sub.replay.is_empty());
        let _ = reg.force_remove(&sid);
    }

    #[test]
    fn write_task_stdin_missing_task_returns_task_exited() {
        let host = InProcessSessionHost::new();
        assert_eq!(
            host.write_task_stdin("missing-task-id-xyz", Some(0), "echo\n"),
            WriteStdinAck::TaskExited
        );
    }
}
