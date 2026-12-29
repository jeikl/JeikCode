use agent_client_protocol::schema::v1::{
    ContentBlock, ContentChunk, SessionUpdate, TextContent, ToolCall as AcpToolCall, ToolCallId,
    ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
};
use jeikcode_kernel::event::AgentEvent;

pub fn tool_kind(name: &str) -> ToolKind {
    let n = name.to_ascii_lowercase();
    if n.contains("read") || n.contains("cat") {
        ToolKind::Read
    } else if n.contains("edit")
        || n.contains("write")
        || n.contains("replace")
        || n.contains("apply")
    {
        ToolKind::Edit
    } else if n.contains("delete") || n.contains("rm") {
        ToolKind::Delete
    } else if n.contains("move") || n.contains("mv") || n.contains("rename") {
        ToolKind::Move
    } else if n.contains("grep") || n.contains("search") || n.contains("glob") || n.contains("find")
    {
        ToolKind::Search
    } else if n.contains("fetch") || n.contains("http") || n.contains("web") {
        ToolKind::Fetch
    } else if n.contains("bash") || n.contains("shell") || n.contains("exec") || n.contains("run") {
        ToolKind::Execute
    } else {
        ToolKind::Other
    }
}

pub fn event_to_update(ev: &AgentEvent) -> Option<SessionUpdate> {
    match ev {
        AgentEvent::TextDelta(s) => Some(SessionUpdate::AgentMessageChunk(ContentChunk::new(
            ContentBlock::Text(TextContent::new(s.clone())),
        ))),
        AgentEvent::Reasoning(s) => Some(SessionUpdate::AgentThoughtChunk(ContentChunk::new(
            ContentBlock::Text(TextContent::new(s.clone())),
        ))),
        AgentEvent::ToolStarted { call } => Some(SessionUpdate::ToolCall(
            AcpToolCall::new(ToolCallId::new(call.id.clone()), call.name.clone())
                .kind(tool_kind(&call.name))
                .status(ToolCallStatus::InProgress)
                .raw_input(serde_json::from_str::<serde_json::Value>(&call.arguments).ok()),
        )),
        AgentEvent::ToolResult { result, call } => {
            let status = if result.is_error {
                ToolCallStatus::Failed
            } else {
                ToolCallStatus::Completed
            };
            let body = if let Some(ref meta) = result.background_meta {
                format!(
                    "[{}:{}]\n{}",
                    meta.kind.as_str(),
                    meta.task_id,
                    result.content
                )
            } else {
                result.content.clone()
            };
            let content: ToolCallContent = body.into();
            let mut fields = ToolCallUpdateFields::new()
                .status(status)
                .content(vec![content]);
            if let Some(ref meta) = result.background_meta {
                fields = fields.title(format!("{} ({})", meta.kind.as_str(), meta.task_id));
            } else if let Some(call) = call {
                fields = fields
                    .title(call.name.clone())
                    .kind(tool_kind(&call.name))
                    .raw_input(serde_json::from_str::<serde_json::Value>(&call.arguments).ok());
            }
            Some(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                ToolCallId::new(result.call_id.clone()),
                fields,
            )))
        }
        AgentEvent::VisibleSystemEvent {
            text, system_event, ..
        } => {
            let summary = if system_event.tasks.is_empty() {
                text.clone()
            } else {
                let ids = system_event
                    .tasks
                    .iter()
                    .map(|t| format!("{} ({})", t.task_id, t.kind.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "[{}] {}\n{}",
                    system_event.kind.wire_event_type(),
                    ids,
                    text
                )
            };
            Some(SessionUpdate::AgentMessageChunk(ContentChunk::new(
                ContentBlock::Text(TextContent::new(summary)),
            )))
        }
        _ => None,
    }
}

use agent_client_protocol::schema::v1::StopReason as AcpStop;
use agent_client_protocol::schema::v1::ToolCallContent;
use jeikcode_kernel::event::StopReason as KStop;

pub fn stop_reason(r: KStop) -> Result<AcpStop, &'static str> {
    match r {
        KStop::Stopped => Ok(AcpStop::EndTurn),
        KStop::MaxRounds
        | KStop::MaxContinuations
        | KStop::RepeatLoop
        | KStop::ToolLoopDetected => Ok(AcpStop::MaxTurnRequests),
        KStop::Cancelled => Ok(AcpStop::Cancelled),
        KStop::PromptRejected | KStop::PolicyDenied => Ok(AcpStop::Refusal),
        KStop::ProviderError => Err("provider error"),
        KStop::Timeout => Err("turn timed out"),
        _ => Err("turn ended abnormally"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::event::AgentEvent;

    fn tag(u: &agent_client_protocol::schema::v1::SessionUpdate) -> String {
        serde_json::to_value(u).unwrap()["sessionUpdate"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn text_delta_maps_to_agent_message_chunk() {
        let u = event_to_update(&AgentEvent::TextDelta("hi".into())).unwrap();
        assert_eq!(tag(&u), "agent_message_chunk");
        let v = serde_json::to_value(&u).unwrap();
        assert_eq!(v["content"]["text"], "hi");
    }

    #[test]
    fn reasoning_maps_to_agent_thought_chunk() {
        let u = event_to_update(&AgentEvent::Reasoning("why".into())).unwrap();
        assert_eq!(tag(&u), "agent_thought_chunk");
    }

    #[test]
    fn usage_has_no_update() {
        assert!(event_to_update(&AgentEvent::TurnStarted).is_none());
    }

    #[test]
    fn tool_started_maps_to_tool_call_with_kind() {
        use jeikcode_kernel::tool::ToolCall;
        let call = ToolCall {
            id: "c1".into(),
            name: "bash".into(),
            arguments: "{}".into(),
        };
        let u = event_to_update(&AgentEvent::ToolStarted { call }).unwrap();
        let v = serde_json::to_value(&u).unwrap();
        assert_eq!(v["sessionUpdate"], "tool_call");
        assert_eq!(v["toolCallId"], "c1");
        assert_eq!(v["kind"], "execute");
    }

    #[test]
    fn tool_result_maps_to_update_with_status() {
        use jeikcode_kernel::tool::ToolResult;
        let result = ToolResult {
            call_id: "c1".into(),
            content: "ok".into(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        let u = event_to_update(&AgentEvent::ToolResult { result, call: None }).unwrap();
        let v = serde_json::to_value(&u).unwrap();
        assert_eq!(v["sessionUpdate"], "tool_call_update");
        assert_eq!(v["toolCallId"], "c1");
        assert_eq!(v["status"], "completed");
    }

    #[test]
    fn unstarted_tool_result_carries_call_metadata() {
        use jeikcode_kernel::tool::{ToolCall, ToolResult};
        let result = ToolResult {
            call_id: "c-blocked".into(),
            content: "blocked: sensitive".into(),
            is_error: true,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        let call = ToolCall {
            id: "c-blocked".into(),
            name: "glob".into(),
            arguments: r#"{"path":"/root/.ssh","pattern":"*"}"#.into(),
        };
        let u = event_to_update(&AgentEvent::ToolResult {
            result,
            call: Some(call),
        })
        .unwrap();
        let v = serde_json::to_value(&u).unwrap();
        assert_eq!(v["sessionUpdate"], "tool_call_update");
        assert_eq!(v["toolCallId"], "c-blocked");
        assert_eq!(v["status"], "failed");
        assert_eq!(v["title"], "glob");
        assert_eq!(v["kind"], "search");
        assert_eq!(v["rawInput"]["path"], "/root/.ssh");
    }

    #[test]
    fn background_tool_result_and_visible_system_event_translate_cleanly() {
        use jeikcode_kernel::task_coordinator::{
            SystemEventKind, SystemEventMeta, SystemEventTaskRef,
        };
        use jeikcode_kernel::tool::{TaskKind, ToolBackgroundMeta, ToolResult};

        let result = ToolResult {
            call_id: "c-bg".into(),
            content: "promoted".into(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: Some(ToolBackgroundMeta {
                task_id: "job_42".into(),
                kind: TaskKind::PromotedForeground,
                pid: None,
                log_path: None,
                command: None,
            }),
        };
        let u = event_to_update(&AgentEvent::ToolResult { result, call: None }).unwrap();
        let v = serde_json::to_value(&u).unwrap();
        assert_eq!(v["sessionUpdate"], "tool_call_update");
        assert_eq!(v["title"], "promoted_foreground (job_42)");

        let sys_u = event_to_update(&AgentEvent::VisibleSystemEvent {
            message_id: "ev-42".into(),
            text: "completed cleanly".into(),
            system_event: SystemEventMeta {
                kind: SystemEventKind::TaskCompleted,
                tasks: vec![SystemEventTaskRef {
                    task_id: "job_42".into(),
                    kind: TaskKind::PromotedForeground,
                    pty: false,
                    command: "cargo test".into(),
                    exit_code: Some(0),
                    duration_secs: 30,
                    log_path: None,
                    error_snippet: None,
                    progress_summary: None,
                    owner: Some("agent".into()),
                    reason_code: None,
                    reason_detail: None,
                }],
            },
            turn_root_message_id: None,
            created_at_ms: 1000,
        })
        .unwrap();
        assert_eq!(tag(&sys_u), "agent_message_chunk");
    }

    #[test]
    fn tool_kind_inference() {
        use agent_client_protocol::schema::v1::ToolKind;
        assert_eq!(tool_kind("read_file"), ToolKind::Read);
        assert_eq!(tool_kind("edit_file"), ToolKind::Edit);
        assert_eq!(tool_kind("bash"), ToolKind::Execute);
        assert_eq!(tool_kind("run_command"), ToolKind::Execute);
        assert_eq!(tool_kind("grep"), ToolKind::Search);
        assert_eq!(tool_kind("web_fetch"), ToolKind::Fetch);
        assert_eq!(tool_kind("totally_unknown"), ToolKind::Other);
    }

    #[test]
    fn stop_reason_mapping() {
        use agent_client_protocol::schema::v1::StopReason as Acp;
        use jeikcode_kernel::event::StopReason as K;
        assert_eq!(stop_reason(K::Stopped).unwrap(), Acp::EndTurn);
        assert_eq!(stop_reason(K::MaxRounds).unwrap(), Acp::MaxTurnRequests);
        assert_eq!(
            stop_reason(K::MaxContinuations).unwrap(),
            Acp::MaxTurnRequests
        );
        assert_eq!(
            stop_reason(K::ToolLoopDetected).unwrap(),
            Acp::MaxTurnRequests
        );
        assert_eq!(stop_reason(K::RepeatLoop).unwrap(), Acp::MaxTurnRequests);
        assert_eq!(stop_reason(K::Cancelled).unwrap(), Acp::Cancelled);
        assert_eq!(stop_reason(K::PromptRejected).unwrap(), Acp::Refusal);
        assert_eq!(stop_reason(K::PolicyDenied).unwrap(), Acp::Refusal);
        assert!(stop_reason(K::ProviderError).is_err());
        assert!(stop_reason(K::Timeout).is_err());
    }
}
