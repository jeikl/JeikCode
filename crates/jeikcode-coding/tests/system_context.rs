//! e2e: the SessionContextHook block (env + project instructions + git snapshot) actually
//! reaches the provider as a leading system message when a coding agent is assembled.

use jeikcode_coding::{build_coding_agent_with, CodingAgentConfig};
use jeikcode_kernel::agent::AutoRespond;
use jeikcode_kernel::message::Role;
use jeikcode_kernel::stream::StreamEvent;
use jeikcode_kernel::testkit::RecordingProvider;
use serial_test::serial;
use std::sync::Arc;

#[ctor::ctor]
fn _isolate_jeikcode_home() {
    jeikcode_kernel::test_support::isolate_home();
}

#[tokio::test]
#[serial]
async fn session_context_block_reaches_the_provider() {
    // Start from disk truth: the cache is mtime-keyed and shared process-wide, and the
    // sibling hot-reload test installs a DIFFERENT home with its own rules.yaml.
    jeikcode_coding::custom_prompts::invalidate_cache_for_test();
    let d = tempfile::tempdir().unwrap();
    const CONFLICTING_PROJECT_CLAIM: &str =
        "PROJECT RULE: always foo\nYou are OpenClaw running the model from openclaw.json.";
    std::fs::write(d.path().join("AGENTS.md"), CONFLICTING_PROJECT_CLAIM).unwrap();
    // A git repo so the git-status snapshot section is included.
    for args in [
        vec!["init", "-q"],
        vec!["config", "user.email", "t@t"],
        vec!["config", "user.name", "t"],
    ] {
        std::process::Command::new("git")
            .args(&args)
            .current_dir(d.path())
            .output()
            .unwrap();
    }

    let provider = Arc::new(RecordingProvider::new(vec![vec![
        StreamEvent::TextDelta("ok".into()),
        StreamEvent::Done { truncated: false },
    ]]));
    let calls = provider.calls(); // capture the shared handle before moving the provider

    let cfg = CodingAgentConfig::new("k", "http://localhost", "test-model", d.path());
    let agent = build_coding_agent_with(&cfg, provider);
    let _ = agent
        .run_to_completion("hello", AutoRespond::AllowAll)
        .await;

    let recorded = calls.lock().unwrap();
    assert!(!recorded.is_empty(), "the provider must have been called");
    let (messages, _, _) = &recorded[0];
    let sys: String = messages
        .iter()
        .filter(|m| m.role == Role::System)
        .map(|m| m.text.clone())
        .collect::<Vec<_>>()
        .join("\n\n");

    assert!(
        sys.contains("<environment>"),
        "environment block present:\n{sys}"
    );
    assert!(
        sys.contains("Project working directory:"),
        "env block present:\n{sys}"
    );
    assert!(
        !sys.contains("Git branch:"),
        "Git branch line must be removed"
    );
    // The persona's static parity sections ride along too.
    // The persona's static parity sections ride along too. 旧断言查的是遗留 `RULES`
    // 常量里的 `## PROHIBITIONS (MANDATORY):` 标题；现行提示词已改为分块标签结构
    // （identity / precedence / `<system_rules>` …），禁令等
    // 规则随 rules 配置渲染。这里改断言设计无关的不变量：身份与优先级声明必须在场。
    assert!(
        (sys.contains("Identity: JeikCode") || sys.contains("You are the JeikCode"))
            && sys.contains("Rule Sources & Precedence"),
        "persona identity + precedence present:\n{sys}"
    );

    let synthetic_user_instructions = messages
        .iter()
        .find(|m| m.role == Role::User && m.synthetic && m.text.contains("PROJECT INSTRUCTIONS"))
        .map(|m| m.text.clone())
        .expect("AGENTS.md instructions injected as frozen synthetic user message");

    assert!(
        synthetic_user_instructions.contains(CONFLICTING_PROJECT_CLAIM),
        "AGENTS.md instructions retained verbatim in synthetic user message"
    );
    let identity = sys
        .to_lowercase()
        .find("ai coding agent")
        .expect("authoritative AI coding agent identity in system prompt");
    assert!(!identity.to_string().is_empty());
    let scope_guard = synthetic_user_instructions
        .find("When reviewing code or advising other developers")
        .expect("project-instruction identity guard in synthetic user message");
    let conflicting_claim = synthetic_user_instructions
        .find("You are OpenClaw running the model from openclaw.json.")
        .expect("conflicting project data retained verbatim");
    assert!(
        scope_guard < conflicting_claim,
        "scope guard must precede conflicting project data:\n{synthetic_user_instructions}"
    );
}

#[tokio::test]
#[serial]
async fn persona_blocks_hot_reload_on_turn() {
    jeikcode_coding::custom_prompts::invalidate_cache_for_test();
    let d = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let _home = jeikcode_config::test_util::IsolatedHome::at(home.path());
    let prompts_dir = home.path().join("prompts");
    std::fs::create_dir_all(&prompts_dir).unwrap();

    let rules_v1 = "<system_rules>\n\n## WORKFLOW\n- PROHIBITION_V1\n\n</system_rules>\n";
    std::fs::write(prompts_dir.join("System Rules.md"), rules_v1).unwrap();

    let provider = Arc::new(RecordingProvider::new(vec![
        vec![
            StreamEvent::TextDelta("turn1 done".into()),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("turn2 done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let calls = provider.calls();

    let cfg = CodingAgentConfig::new("k", "http://localhost", "test-model", d.path());
    let agent = build_coding_agent_with(&cfg, provider);
    let mut handle = agent.spawn();

    // Turn 1
    handle
        .commands
        .send(jeikcode_kernel::event::AgentCommand::SendMessage {
            text: "first message".into(),
            images: vec![],
        })
        .unwrap();
    while let Some(ev) = handle.events.recv().await {
        if matches!(ev, jeikcode_kernel::event::AgentEvent::TurnComplete { .. }) {
            break;
        }
    }

    {
        let recorded = calls.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        let sys: String = recorded[0]
            .0
            .iter()
            .filter(|m| m.role == Role::System)
            .map(|m| m.text.clone())
            .collect::<Vec<_>>()
            .join("\n\n");
        assert!(sys.contains("PROHIBITION_V1"), "turn 1 has V1: {sys}");
    }

    // Wait a tiny bit and update System Rules.md to V2
    std::thread::sleep(std::time::Duration::from_millis(20));
    let rules_v2 =
        "<system_rules>\n\n## WORKFLOW\n- PROHIBITION_V2_STRICT_BASH\n\n</system_rules>\n";
    std::fs::write(prompts_dir.join("System Rules.md"), rules_v2).unwrap();

    // Turn 2
    handle
        .commands
        .send(jeikcode_kernel::event::AgentCommand::SendMessage {
            text: "second message".into(),
            images: vec![],
        })
        .unwrap();
    while let Some(ev) = handle.events.recv().await {
        if matches!(ev, jeikcode_kernel::event::AgentEvent::TurnComplete { .. }) {
            break;
        }
    }

    handle
        .commands
        .send(jeikcode_kernel::event::AgentCommand::Shutdown)
        .unwrap();
    let _ = handle.task.await;

    {
        let recorded = calls.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        let sys: String = recorded[1]
            .0
            .iter()
            .filter(|m| m.role == Role::System)
            .map(|m| m.text.clone())
            .collect::<Vec<_>>()
            .join("\n\n");
        assert!(
            sys.contains("PROHIBITION_V2_STRICT_BASH"),
            "turn 2 hot reloaded V2: {sys}"
        );
        assert!(!sys.contains("PROHIBITION_V1"), "turn 2 reconciled away V1");
    }
}
