//! Multimodal input: a `SendMessage` carrying images must reach the provider ON the user
//! message — i.e. the agent threads `images` through `process_send_message` into the
//! conversation (regression guard for the input-side multimodal path).

use jeikcode_kernel::agent::Agent;
use jeikcode_kernel::event::{AgentCommand, AgentEvent};
use jeikcode_kernel::hook::{LifecycleHooks, TurnCtx};
use jeikcode_kernel::message::{Conversation, ImageContent, Role};
use jeikcode_kernel::stream::StreamEvent;
use jeikcode_kernel::testkit::RecordingProvider;
use jeikcode_kernel::tool::{Tool, ToolCall, ToolContext, ToolRegistry, ToolResult};
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn send_message_images_reach_the_provider_on_the_user_message() {
    let provider = Arc::new(RecordingProvider::new(vec![vec![
        StreamEvent::TextDelta("ok".into()),
        StreamEvent::Done { truncated: false },
    ]]));
    let calls = provider.calls();
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(ToolRegistry::new().mount(&[]))
        .build()
        .spawn();

    let imgs = vec![ImageContent {
        media_type: "image/png".into(),
        data: "QUJD".into(),
        origin: None,
    }];
    handle
        .commands
        .send(AgentCommand::SendMessage {
            text: "what is this".into(),
            images: imgs.clone(),
        })
        .unwrap();

    while let Some(ev) = handle.events.recv().await {
        if matches!(ev, AgentEvent::TurnComplete { .. }) {
            break;
        }
    }
    handle.commands.send(AgentCommand::Shutdown).unwrap();
    let _ = handle.task.await;

    let recorded = calls.lock().unwrap();
    let user = recorded[0]
        .0
        .iter()
        .find(|m| m.role == Role::User)
        .expect("a user message reached the provider");
    assert_eq!(user.text, "what is this");
    assert_eq!(
        user.images, imgs,
        "images must be threaded onto the user message, not dropped"
    );
}

/// A tool that returns an inline image — stands in for `read_file` on a picture.
struct ImageTool;
#[async_trait::async_trait]
impl Tool for ImageTool {
    fn name(&self) -> &str {
        "read_image"
    }
    fn description(&self) -> &str {
        "returns an image"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object"})
    }
    async fn execute(&self, _args: &str, _ctx: &ToolContext) -> ToolResult {
        ToolResult {
            call_id: String::new(),
            content: "[Image: cover.jpg — attached below]".into(),
            is_error: false,
            images: vec![ImageContent {
                media_type: "image/jpeg".into(),
                data: "QUJD".into(),
                origin: None,
            }],
            exit_status: None,
            background_meta: None,
        }
    }
}

#[tokio::test]
async fn tool_returned_images_reach_the_model_as_a_following_user_message() {
    // Round 1: the model calls the image tool. Round 2: it answers. The image the
    // tool returned must reach the provider ON ROUND 2 as a user-role message (the
    // only role a provider serializes images on), positioned AFTER the tool result —
    // this is what lets a vision model actually SEE a picture read by read_file.
    let provider = Arc::new(RecordingProvider::new(vec![
        vec![
            StreamEvent::ToolCall(ToolCall {
                id: "c1".into(),
                name: "read_image".into(),
                arguments: "{}".into(),
            }),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("I can see it".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let calls = provider.calls();

    let mut reg = ToolRegistry::new();
    reg.register(Arc::new(ImageTool));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["read_image"]))
        .build()
        .spawn();

    handle
        .commands
        .send(AgentCommand::SendMessage {
            text: "look at cover.jpg".into(),
            images: vec![],
        })
        .unwrap();
    while let Some(ev) = handle.events.recv().await {
        if matches!(ev, AgentEvent::TurnComplete { .. }) {
            break;
        }
    }
    handle.commands.send(AgentCommand::Shutdown).unwrap();
    let _ = handle.task.await;

    let recorded = calls.lock().unwrap();
    assert!(
        recorded.len() >= 2,
        "provider must be called for a second round after the tool"
    );
    let round2 = &recorded[1].0;
    // The tool's image must appear on a USER message in round 2's context.
    let img_user = round2
        .iter()
        .find(|m| m.role == Role::User && !m.images.is_empty())
        .expect("the tool's image must reach the model on a user message");
    assert_eq!(
        img_user.images,
        vec![ImageContent {
            media_type: "image/jpeg".into(),
            data: "QUJD".into(),
            origin: None,
        }],
        "the exact image the tool returned must be forwarded"
    );
    // Ordering: the image user message must come AFTER the tool result (contiguous
    // tool_results, then the image) — never interleaved, which would be API-invalid.
    let tool_idx = round2
        .iter()
        .position(|m| m.role == Role::Tool)
        .expect("a tool result");
    let img_idx = round2
        .iter()
        .position(|m| m.role == Role::User && !m.images.is_empty())
        .unwrap();
    assert!(
        img_idx > tool_idx,
        "image user message must follow the tool result"
    );
}

#[derive(Default)]
struct CheckpointRecorder {
    progress_snapshots: Mutex<Vec<Vec<(Role, usize)>>>,
    checkpoint_snapshots: Mutex<Vec<Vec<(Role, usize)>>>,
    complete_snapshots: Mutex<Vec<Vec<(Role, usize)>>>,
}

#[async_trait::async_trait]
impl LifecycleHooks for CheckpointRecorder {
    async fn on_turn_progress(&self, convo: &Conversation) {
        let shape = convo
            .messages
            .iter()
            .map(|m| (m.role.clone(), m.images.len()))
            .collect();
        self.progress_snapshots.lock().unwrap().push(shape);
    }

    async fn on_turn_checkpoint(&self, convo: &Conversation, _ctx: &TurnCtx) {
        let shape = convo
            .messages
            .iter()
            .map(|m| (m.role.clone(), m.images.len()))
            .collect();
        self.checkpoint_snapshots.lock().unwrap().push(shape);
    }

    async fn turn_complete(
        &self,
        convo: &Conversation,
        _reason: &jeikcode_kernel::event::StopReason,
        _ctx: &TurnCtx,
    ) {
        let shape = convo
            .messages
            .iter()
            .map(|m| (m.role.clone(), m.images.len()))
            .collect();
        self.complete_snapshots.lock().unwrap().push(shape);
    }
}

#[tokio::test]
async fn tool_returned_images_enter_checkpoint_hooks_after_tool_results() {
    let provider = Arc::new(RecordingProvider::new(vec![
        vec![
            StreamEvent::ToolCall(ToolCall {
                id: "c1".into(),
                name: "read_image".into(),
                arguments: "{}".into(),
            }),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));

    let recorder = Arc::new(CheckpointRecorder::default());
    let mut reg = ToolRegistry::new();
    reg.register(Arc::new(ImageTool));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["read_image"]))
        .hook(recorder.clone())
        .build()
        .spawn();

    handle
        .commands
        .send(AgentCommand::SendMessage {
            text: "inspect".into(),
            images: vec![],
        })
        .unwrap();
    while let Some(ev) = handle.events.recv().await {
        if matches!(ev, AgentEvent::TurnComplete { .. }) {
            break;
        }
    }
    handle.commands.send(AgentCommand::Shutdown).unwrap();
    let _ = handle.task.await;

    for snapshots in [
        recorder.progress_snapshots.lock().unwrap().clone(),
        recorder.checkpoint_snapshots.lock().unwrap().clone(),
    ] {
        // Round 1's tool batch checkpoint must see Tool before synthetic image User.
        let batch_snap = snapshots
            .iter()
            .find(|snap| snap.iter().any(|(role, _)| *role == Role::Tool))
            .expect("tool batch checkpoint snapshot must exist");
        let tool_pos = batch_snap
            .iter()
            .position(|(role, _)| *role == Role::Tool)
            .unwrap();
        let img_pos = batch_snap
            .iter()
            .position(|(role, imgs)| *role == Role::User && *imgs == 1)
            .expect("checkpoint snapshot must already contain synthetic image user message");
        assert!(
            img_pos > tool_pos,
            "synthetic image message must follow all tool results in checkpoint snapshots"
        );
    }
}

struct SlowTextTool;
#[async_trait::async_trait]
impl Tool for SlowTextTool {
    fn name(&self) -> &str {
        "slow_text"
    }
    fn description(&self) -> &str {
        "waits for cancellation"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object"})
    }
    async fn execute(&self, _args: &str, ctx: &ToolContext) -> ToolResult {
        ctx.cancel.cancelled().await;
        ToolResult {
            call_id: String::new(),
            content: "cancelled".into(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        }
    }
}

#[tokio::test]
async fn cancelled_batch_does_not_interleave_images_before_backfilled_tool_results() {
    let provider = Arc::new(RecordingProvider::new(vec![vec![
        StreamEvent::ToolCall(ToolCall {
            id: "c1".into(),
            name: "read_image".into(),
            arguments: "{}".into(),
        }),
        StreamEvent::ToolCall(ToolCall {
            id: "c2".into(),
            name: "slow_text".into(),
            arguments: "{}".into(),
        }),
        StreamEvent::Done { truncated: false },
    ]]));

    let recorder = Arc::new(CheckpointRecorder::default());
    let mut reg = ToolRegistry::new();
    reg.register(Arc::new(ImageTool));
    reg.register(Arc::new(SlowTextTool));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["read_image", "slow_text"]))
        .hook(recorder.clone())
        .keep_interrupted_context(true)
        .build()
        .spawn();

    handle
        .commands
        .send(AgentCommand::SendMessage {
            text: "inspect and wait".into(),
            images: vec![],
        })
        .unwrap();

    while let Some(ev) = handle.events.recv().await {
        if let AgentEvent::ToolStarted { call } = ev {
            if call.name == "slow_text" {
                handle.commands.send(AgentCommand::Cancel).unwrap();
                break;
            }
        }
    }
    while let Some(ev) = handle.events.recv().await {
        if matches!(ev, AgentEvent::TurnComplete { .. }) {
            break;
        }
    }
    let _ = handle.commands.send(AgentCommand::Shutdown);
    let _ = handle.task.await;

    let complete = recorder.complete_snapshots.lock().unwrap();
    let final_shape = complete
        .last()
        .expect("turn_complete must record final snapshot");
    let tool_positions: Vec<usize> = final_shape
        .iter()
        .enumerate()
        .filter_map(|(i, (role, _))| (*role == Role::Tool).then_some(i))
        .collect();
    assert_eq!(
        tool_positions.len(),
        2,
        "both tool calls must have results/backfill: {final_shape:?}"
    );
    let first_tool = tool_positions[0];
    let last_tool = tool_positions[1];
    assert!(
        !final_shape[first_tool..=last_tool]
            .iter()
            .any(|(role, _)| *role == Role::User),
        "user/image message must never interleave between tool results: {final_shape:?}"
    );
}
