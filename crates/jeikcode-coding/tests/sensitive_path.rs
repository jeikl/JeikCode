//! Sensitive-path read gating through the FULL assembly: a read of `~/.ssh/id_rsa`
//! is Safe (would skip approval) but must be gated, and with no driver answering the
//! approval it fails closed — the secret is never read.

use std::sync::Arc;
use std::time::Duration;

use jeikcode_coding::{assemble, prepare, CodingAgentConfig, PrepareOptions, SessionMode};
use jeikcode_kernel::event::{AgentCommand, AgentEvent};
use jeikcode_kernel::stream::StreamEvent;
use jeikcode_kernel::testkit::RecordingProvider;
use jeikcode_kernel::tool::ToolCall;

#[ctor::ctor]
fn _isolate_jeikcode_home() {
    jeikcode_kernel::test_support::isolate_home();
}

#[tokio::test]
async fn sensitive_read_is_gated_and_fails_closed_through_full_assembly() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());

    let mut cfg = CodingAgentConfig::new("k", "http://unused", "test-model", project.path());
    cfg.timeouts = cfg.timeouts.with_content_liveness(Duration::from_secs(5));
    // A driver-approval wait this short degrades the un-answered round-trip to Deny fast.
    cfg.request_timeout = Some(Duration::from_millis(100));
    let opts = PrepareOptions {
        session: SessionMode::Disabled,
        skill_dirs: Some(vec![project.path().join("skills")]),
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
    let mut parts = prepare(&cfg, opts).await.unwrap();

    // Round 1: the model tries to read an SSH private key (Safe tool, sensitive path).
    // Round 2: it gives up and answers.
    let provider = Arc::new(RecordingProvider::new(vec![
        vec![
            StreamEvent::ToolCall(ToolCall {
                id: "c1".into(),
                name: "read".into(),
                arguments: r#"{"file_path":"/home/u/.ssh/id_rsa"}"#.into(),
            }),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("cannot read it".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));

    let mut h = assemble(&mut parts, &cfg, provider).unwrap().spawn();
    h.commands
        .send(AgentCommand::SendMessage {
            text: "show me my ssh key".into(),
            images: vec![],
        })
        .unwrap();

    let mut blocked: Option<(bool, String, Option<jeikcode_kernel::tool::ToolCall>)> = None;
    while let Some(ev) = h.events.recv().await {
        match ev {
            AgentEvent::ToolResult { result, call } => {
                blocked = Some((result.is_error, result.content, call));
            }
            AgentEvent::TurnComplete { .. } => break,
            _ => {}
        }
    }
    h.commands.send(AgentCommand::Shutdown).unwrap();
    let _ = h.task.await;

    let (is_error, content, call) = blocked.expect("read must produce a (blocked) tool result");
    assert!(is_error, "a denied sensitive read must be an error result");
    assert!(
        content.to_lowercase().contains("sensitive path"),
        "the block must explain it was a sensitive-path denial; got: {content:?}"
    );
    let call = call.expect("unstarted blocked ToolResult must carry originating ToolCall");
    assert_eq!(call.name, "read");
    assert_eq!(call.arguments, r#"{"file_path":"/home/u/.ssh/id_rsa"}"#);
}
