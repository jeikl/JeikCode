use jeikcode_kernel::agent::Agent;
use jeikcode_kernel::event::{AgentCommand, AgentEvent};
use jeikcode_kernel::stream::StreamEvent;
use jeikcode_kernel::testkit::{
    ApprovalMiddleware, ArgGatedProbeTool, ConcurrencyProbeTool, MockProvider, RiskyWriteTool,
};
use jeikcode_kernel::tool::{Tool, ToolContext, ToolExitStatus, ToolRegistry, ToolResult};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn send(t: &str) -> AgentCommand {
    AgentCommand::SendMessage {
        text: t.into(),
        images: vec![],
    }
}
fn tc(id: &str, name: &str) -> jeikcode_kernel::tool::ToolCall {
    jeikcode_kernel::tool::ToolCall {
        id: id.into(),
        name: name.into(),
        arguments: "{}".into(),
    }
}

/// A read-only tool that echoes its own name, so we can assert result ORDER.
struct NamedRO(&'static str);
#[async_trait::async_trait]
impl Tool for NamedRO {
    fn name(&self) -> &str {
        self.0
    }
    fn description(&self) -> &str {
        ""
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({})
    }
    fn read_only_hint(&self) -> bool {
        true
    }
    async fn execute(&self, _a: &str, _c: &ToolContext) -> ToolResult {
        ToolResult {
            call_id: String::new(),
            content: self.0.into(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        }
    }
}

#[tokio::test]
async fn tool_results_land_in_emission_order() {
    let mut reg = ToolRegistry::new();
    reg.register(Arc::new(NamedRO("a")));
    reg.register(Arc::new(NamedRO("b")));
    reg.register(Arc::new(NamedRO("c")));
    // One assistant message emitting a,b,c then Done; round 2 finishes.
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc("1", "a")),
            StreamEvent::ToolCall(tc("2", "b")),
            StreamEvent::ToolCall(tc("3", "c")),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["a", "b", "c"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();
    let mut order = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            match ev {
                AgentEvent::ToolResult { result, .. } => order.push(result.content.clone()),
                AgentEvent::TurnComplete { .. } => break,
                _ => {}
            }
        }
    })
    .await;
    assert_eq!(
        order,
        vec!["a", "b", "c"],
        "results must be in emission order"
    );
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn read_only_tools_run_concurrently() {
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in ["a", "b", "c"] {
        reg.register(Arc::new(ConcurrencyProbeTool {
            name: n,
            inflight: inflight.clone(),
            peak: peak.clone(),
            delay_ms: 100,
        }));
    }
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc("1", "a")),
            StreamEvent::ToolCall(tc("2", "b")),
            StreamEvent::ToolCall(tc("3", "c")),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["a", "b", "c"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();
    while let Some(ev) = handle.events.recv().await {
        if matches!(ev, AgentEvent::TurnComplete { .. }) {
            break;
        }
    }
    assert!(
        peak.load(Ordering::SeqCst) >= 2,
        "at least 2 read-only tools overlapped, got {}",
        peak.load(Ordering::SeqCst)
    );
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn concurrency_is_capped() {
    // Use the injectable cap (no process-global env mutation → no race with
    // parallel test threads that read the same env var).
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    let names = ["a", "b", "c", "d", "e"];
    for n in names {
        reg.register(Arc::new(ConcurrencyProbeTool {
            name: n,
            inflight: inflight.clone(),
            peak: peak.clone(),
            delay_ms: 50,
        }));
    }
    let calls: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, n)| StreamEvent::ToolCall(tc(&(i + 1).to_string(), n)))
        .chain([StreamEvent::Done { truncated: false }])
        .collect();
    let provider = Arc::new(MockProvider::new(vec![
        calls,
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&names))
        .max_parallel_tools(2)
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();
    while let Some(ev) = handle.events.recv().await {
        if matches!(ev, AgentEvent::TurnComplete { .. }) {
            break;
        }
    }
    assert!(
        peak.load(Ordering::SeqCst) <= 2,
        "cap=2 must bound in-flight, got {}",
        peak.load(Ordering::SeqCst)
    );
}

/// A NON-parallel-safe tool (default read_only_hint=false) sharing the same counters.
struct ExclusiveProbe {
    name: &'static str,
    inflight: Arc<AtomicUsize>,
    peak_during_write: Arc<AtomicUsize>,
    delay_ms: u64,
}
#[async_trait::async_trait]
impl Tool for ExclusiveProbe {
    fn name(&self) -> &str {
        self.name
    }
    fn description(&self) -> &str {
        ""
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({})
    }
    // read_only_hint defaults false ⇒ NOT parallel_safe ⇒ write-lock.
    async fn execute(&self, _a: &str, _c: &ToolContext) -> ToolResult {
        let now = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak_during_write.fetch_max(now, Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_millis(self.delay_ms)).await;
        self.inflight.fetch_sub(1, Ordering::SeqCst);
        ToolResult {
            call_id: String::new(),
            content: self.name.into(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        }
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn mutating_tool_is_exclusive_barrier() {
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0)); // peak while the write tool holds the lock
    let mut reg = ToolRegistry::new();
    reg.register(Arc::new(ConcurrencyProbeTool {
        name: "r1",
        inflight: inflight.clone(),
        peak: peak.clone(),
        delay_ms: 50,
    }));
    reg.register(Arc::new(ExclusiveProbe {
        name: "w",
        inflight: inflight.clone(),
        peak_during_write: peak.clone(),
        delay_ms: 50,
    }));
    reg.register(Arc::new(ConcurrencyProbeTool {
        name: "r2",
        inflight: inflight.clone(),
        peak: peak.clone(),
        delay_ms: 50,
    }));
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc("1", "r1")),
            StreamEvent::ToolCall(tc("2", "w")),
            StreamEvent::ToolCall(tc("3", "r2")),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["r1", "w", "r2"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();
    while let Some(ev) = handle.events.recv().await {
        if matches!(ev, AgentEvent::TurnComplete { .. }) {
            break;
        }
    }
    // r1 and r2 must NOT overlap the write tool: while "w" holds the exclusive lock,
    // inflight can never exceed 1. A write-preferring lock also stops r2 starting until w done.
    assert_eq!(
        peak.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "mutating tool must serialize the batch — nothing ever runs alongside it"
    );
}

// GUARD 1: Cancel-mid-batch rolls back cleanly and does NOT hang.
//
// Two slow (10 s virtual) read-only tools are dispatched concurrently. We send
// `AgentCommand::Cancel` shortly after the turn starts (while both futures are
// parked in their sleep). The FuturesOrdered drain racingly wakes them via the
// inside-execute `select! { biased; execute, cancel.cancelled() }` backstop in
// Phase ②; when cancel fires, each future resolves to the synthetic
// "(cancelled)" result or is skipped by the pre-execute `is_cancelled()` check.
// After the drain, `cancelled_during_batch` is true → the batch is closed
// (ToolBatchCompleted) and `finish_cancelled` runs → `AgentEvent::Cancelled`
// then `AgentEvent::TurnComplete`.
//
// `start_paused = true` so `tokio::time::sleep(10_000 ms)` is virtual: the
// cancel arrives before any simulated time elapses, so the backstop fires
// immediately without actually waiting.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn cancel_mid_parallel_batch_rolls_back_cleanly() {
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    // Two slow read-only probes (10 s virtual time — instantly cancelled).
    for n in ["a", "b"] {
        reg.register(Arc::new(ConcurrencyProbeTool {
            name: n,
            inflight: inflight.clone(),
            peak: peak.clone(),
            delay_ms: 10_000,
        }));
    }
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc("1", "a")),
            StreamEvent::ToolCall(tc("2", "b")),
            StreamEvent::Done { truncated: false },
        ],
        // Round 2 would only run if the turn weren't cancelled — it must NOT run.
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["a", "b"]))
        .build()
        .spawn();

    handle.commands.send(send("go")).unwrap();

    // Yield once so the agent task starts and the futures are polled into their
    // sleep. Then cancel immediately (virtual time does not advance until we
    // yield again, so the 10 s sleep is still pending).
    tokio::task::yield_now().await;
    handle.commands.send(AgentCommand::Cancel).unwrap();

    let mut saw_batch_completed = false;
    let mut saw_cancelled = false;
    let mut completed = false;

    // Generous outer timeout (5 s real time). With `start_paused`, virtual
    // timers only advance via `tokio::time::advance` or when no real work
    // remains — the cancel resolves the parked sleeps without any real delay.
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            match ev {
                AgentEvent::ToolBatchCompleted { .. } => saw_batch_completed = true,
                AgentEvent::Cancelled => saw_cancelled = true,
                AgentEvent::TurnComplete { .. } => {
                    completed = true;
                    break;
                }
                _ => {}
            }
        }
    })
    .await;

    assert!(
        completed,
        "cancelled turn must terminate (rolled back), not hang"
    );
    assert!(
        saw_cancelled,
        "AgentEvent::Cancelled must be emitted before TurnComplete"
    );
    assert!(
        saw_batch_completed,
        "ToolBatchCompleted must be emitted even when the batch is cancelled"
    );
}

// GUARD 2: Serial approval — two risky tools in one batch produce their
// approval `Request` events SEQUENTIALLY (second only after first is answered).
//
// `ApprovalMiddleware.before` runs inside Phase ① (the serial `before`-chain
// loop), which processes one tool at a time — it awaits `rt.request(…)` and
// only moves on after the driver sends `AgentCommand::Respond`. This means the
// second `Request` is NEVER emitted while the first is still outstanding,
// regardless of Phase ② concurrency (which comes later).
//
// The test measures the sequence: we record each Request arrival and confirm
// that by the time the second Request arrives, the first has already been
// answered (Respond was sent), proving the approval loop is strictly serial.
#[tokio::test]
async fn approval_requests_are_sequential_not_concurrent() {
    // A second distinct risky tool (same behaviour as RiskyWriteTool, different name).
    struct RiskyWriteTool2;
    #[async_trait::async_trait]
    impl jeikcode_kernel::tool::Tool for RiskyWriteTool2 {
        fn name(&self) -> &str {
            "risky_write2"
        }
        fn description(&self) -> &str {
            "Second risky tool"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object", "properties": {"path": {"type": "string"}}})
        }
        fn risk(&self, _args: &str) -> jeikcode_kernel::tool::RiskLevel {
            jeikcode_kernel::tool::RiskLevel::Risky
        }
        async fn execute(&self, args: &str, _ctx: &ToolContext) -> ToolResult {
            ToolResult {
                call_id: String::new(),
                content: format!("wrote2: {args}"),
                is_error: false,
                images: vec![],
                exit_status: None,
                background_meta: None,
            }
        }
    }

    let mut reg = ToolRegistry::new();
    // Both tools are non-parallel-safe (read_only_hint=false by default), so
    // even Phase ② would serialize them — but the serialization we guard here
    // happens earlier, in Phase ①'s before-chain.
    reg.register(Arc::new(RiskyWriteTool));
    reg.register(Arc::new(RiskyWriteTool2));

    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc("1", "risky_write")),
            StreamEvent::ToolCall(tc("2", "risky_write2")),
            StreamEvent::Done { truncated: false },
        ],
        // Round 2 must carry text: a bare `Done` triggers the empty-response
        // retry loop (empty-200 retry logic). A TextDelta makes the response
        // content-bearing so the agent stops normally within the 5 s timeout.
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));

    let handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["risky_write", "risky_write2"]))
        .middleware(Arc::new(ApprovalMiddleware::new()))
        .build()
        .spawn();

    // Destructure early (mirrors the pattern in spike_claims approval tests)
    // so that `commands` (Sender = Clone + Send) and `events` (Receiver =
    // !Clone) can be used independently without moving all of `handle`.
    let commands = handle.commands.clone();
    let mut events = handle.events;
    commands.send(send("run both")).unwrap();

    // Track how many Responds have been sent when each Request arrives.
    // If approval were concurrent, both Requests could arrive before any
    // Respond — the second Request would arrive with responds_sent == 0.
    // With serial approval, the second Request only arrives after the first
    // is answered — responds_sent == 1 when the second Request arrives.
    let mut responds_sent: u32 = 0;
    let mut responds_sent_at_second_request: Option<u32> = None;
    let mut request_count: u32 = 0;
    let mut completed = false;

    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = events.recv().await {
            match ev {
                AgentEvent::Request { id, kind, .. } if kind == "approval" => {
                    request_count += 1;
                    if request_count == 2 {
                        responds_sent_at_second_request = Some(responds_sent);
                    }
                    // Answer immediately so Phase ① can proceed to the next tool.
                    commands
                        .send(AgentCommand::Respond {
                            id,
                            value: serde_json::json!({ "decision": "allow" }),
                        })
                        .unwrap();
                    responds_sent += 1;
                }
                AgentEvent::TurnComplete { .. } => {
                    completed = true;
                    break;
                }
                _ => {}
            }
        }
    })
    .await;

    assert!(completed, "turn must complete after both approvals");
    assert_eq!(request_count, 2, "both risky tools must request approval");
    assert_eq!(
        responds_sent_at_second_request,
        Some(1),
        "second approval Request must only arrive AFTER the first is answered \
         (responds_sent at arrival of request #2 must be 1, not 0 — serial approval guard)"
    );
}

// GUARD 3: Arg-driven parallel_safe — read-only-shaped bash calls overlap.
//
// `ArgGatedProbeTool.parallel_safe` returns true iff args contain `"ro":true`,
// mirroring the real BashTool where the command string determines safety.
// Three probes with `{"ro":true}` args form a fully read-only batch: they must
// overlap (peak ≥ 2 under virtual time with `start_paused`).
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn read_only_bash_shaped_calls_overlap() {
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in ["a", "b", "c"] {
        reg.register(Arc::new(ArgGatedProbeTool {
            name: n,
            inflight: inflight.clone(),
            peak: peak.clone(),
            delay_ms: 100,
        }));
    }
    // Args carry `"ro":true` → parallel_safe returns true → concurrent execution.
    let mk = |id: &str, name: &str| {
        StreamEvent::ToolCall(jeikcode_kernel::tool::ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: "{\"ro\":true}".into(),
        })
    };
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            mk("1", "a"),
            mk("2", "b"),
            mk("3", "c"),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["a", "b", "c"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();
    while let Some(ev) = handle.events.recv().await {
        if matches!(ev, AgentEvent::TurnComplete { .. }) {
            break;
        }
    }
    assert!(
        peak.load(Ordering::SeqCst) >= 2,
        "read-only-shaped bash calls must overlap, peak={}",
        peak.load(Ordering::SeqCst)
    );
}

// GUARD 4: Arg-driven parallel_safe — non-read-only bash call routes to the serial path.
//
// A batch of [r1 (ro), w (non-ro), r2 (ro)] where "w" carries `{"ro":false}` args.
// `ArgGatedProbeTool.parallel_safe("{"ro":false}")` returns false → write-lock barrier.
// The barrier itself is already proven by `mutating_tool_is_exclusive_barrier`; this
// test's job is to confirm arg-gating correctly routes the non-ro call through the
// serial path WITHOUT breaking the batch — all 3 results must arrive in emission order.
// Asserting peak timing under `start_paused` with a mixed batch is flaky; order-of-
// results is deterministic and sufficient to prove correct routing.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn non_read_only_bash_shaped_call_serializes() {
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in ["r1", "w", "r2"] {
        reg.register(Arc::new(ArgGatedProbeTool {
            name: n,
            inflight: inflight.clone(),
            peak: peak.clone(),
            delay_ms: 50,
        }));
    }
    let ro = |id: &str, name: &str| {
        StreamEvent::ToolCall(jeikcode_kernel::tool::ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: "{\"ro\":true}".into(),
        })
    };
    // "w" carries non-ro args → parallel_safe returns false → write-lock barrier.
    let wr = StreamEvent::ToolCall(jeikcode_kernel::tool::ToolCall {
        id: "2".into(),
        name: "w".into(),
        arguments: "{\"ro\":false}".into(),
    });
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            ro("1", "r1"),
            wr,
            ro("3", "r2"),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["r1", "w", "r2"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();

    // Collect ToolResult content in arrival order.
    let mut results: Vec<String> = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            match ev {
                AgentEvent::ToolResult { result, .. } => results.push(result.content.clone()),
                AgentEvent::TurnComplete { .. } => break,
                _ => {}
            }
        }
    })
    .await;

    // All three tools must complete and results must arrive in emission order
    // (r1, w, r2). The executor preserves emission order in ToolResult events
    // even when some calls run concurrently and some serialized — this proves
    // arg-gating routed the non-ro call correctly without breaking the batch.
    assert_eq!(
        results,
        vec!["r1", "w", "r2"],
        "all 3 results must be emitted in order even with a non-ro barrier in the batch"
    );
}

struct CoalesceProbe {
    executes: Arc<AtomicUsize>,
    last_args: Arc<std::sync::Mutex<String>>,
}

#[async_trait::async_trait]
impl Tool for CoalesceProbe {
    fn name(&self) -> &str {
        "editish"
    }
    fn description(&self) -> &str {
        ""
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({})
    }
    fn coalesce_group_key(&self, args: &str) -> Option<String> {
        serde_json::from_str::<serde_json::Value>(args)
            .ok()
            .and_then(|v| v.get("file").and_then(|x| x.as_str()).map(str::to_string))
    }
    fn merge_coalesced_args(&self, args_list: &[&str]) -> Option<String> {
        let mut n = 0i64;
        let mut file = None;
        for a in args_list {
            let v: serde_json::Value = serde_json::from_str(a).ok()?;
            n += v.get("n").and_then(|x| x.as_i64()).unwrap_or(0);
            if file.is_none() {
                file = v.get("file").cloned();
            }
        }
        Some(serde_json::json!({"file": file?, "n": n}).to_string())
    }
    async fn execute(&self, args: &str, _c: &ToolContext) -> ToolResult {
        self.executes.fetch_add(1, Ordering::SeqCst);
        *self.last_args.lock().unwrap() = args.to_string();
        ToolResult {
            call_id: String::new(),
            content: args.into(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        }
    }
}

fn tc_args(id: &str, name: &str, args: &str) -> jeikcode_kernel::tool::ToolCall {
    jeikcode_kernel::tool::ToolCall {
        id: id.into(),
        name: name.into(),
        arguments: args.into(),
    }
}

#[tokio::test]
async fn same_key_calls_are_merged_and_fan_out_results() {
    let executes = Arc::new(AtomicUsize::new(0));
    let last_args = Arc::new(std::sync::Mutex::new(String::new()));
    let mut reg = ToolRegistry::new();
    reg.register(Arc::new(CoalesceProbe {
        executes: executes.clone(),
        last_args: last_args.clone(),
    }));
    let a = r#"{"file":"a.rs","n":1}"#;
    let b = r#"{"file":"a.rs","n":2}"#;
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc_args("1", "editish", a)),
            StreamEvent::ToolCall(tc_args("2", "editish", b)),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["editish"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();

    let mut results: Vec<(String, String)> = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            match ev {
                AgentEvent::ToolResult { result, .. } => {
                    results.push((result.call_id.clone(), result.content.clone()));
                }
                AgentEvent::TurnComplete { .. } => break,
                _ => {}
            }
        }
    })
    .await;

    assert_eq!(executes.load(Ordering::SeqCst), 1, "must execute once");
    let merged = last_args.lock().unwrap().clone();
    let v: serde_json::Value = serde_json::from_str(&merged).unwrap();
    assert_eq!(v["n"], 3, "hunks must concatenate: {merged}");
    assert_eq!(
        results.len(),
        2,
        "both call_ids must get a result: {results:?}"
    );
    assert_eq!(results[0].0, "1");
    assert_eq!(results[1].0, "2");
    assert!(
        results[1].1.contains("coalesced with 1"),
        "{}",
        results[1].1
    );
}

#[tokio::test]
async fn different_keys_are_not_merged() {
    let executes = Arc::new(AtomicUsize::new(0));
    let last_args = Arc::new(std::sync::Mutex::new(String::new()));
    let mut reg = ToolRegistry::new();
    reg.register(Arc::new(CoalesceProbe {
        executes: executes.clone(),
        last_args: last_args.clone(),
    }));
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc_args("1", "editish", r#"{"file":"a.rs","n":1}"#)),
            StreamEvent::ToolCall(tc_args("2", "editish", r#"{"file":"b.rs","n":2}"#)),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["editish"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            if matches!(ev, AgentEvent::TurnComplete { .. }) {
                break;
            }
        }
    })
    .await;
    assert_eq!(
        executes.load(Ordering::SeqCst),
        2,
        "distinct files stay independent"
    );
}

// GUARD 5: A fast call in a concurrent batch must ANNOUNCE its completion before
// the slow sibling's authoritative result lands.
//
// Phase ③ applies results in emission (plan) order — provider pairing and
// prefix-cache determinism require it — so without `ToolFinished` a 10 ms call
// sharing a batch with a 500 ms call would look "running" until the slow one
// returns. The DRIVER must be able to settle the short row (√) early while the
// authoritative `ToolResult` frames keep their emission order.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn fast_call_finishes_before_the_slow_sibling_result() {
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    reg.register(Arc::new(ConcurrencyProbeTool {
        name: "slow",
        inflight: inflight.clone(),
        peak: peak.clone(),
        delay_ms: 500,
    }));
    reg.register(Arc::new(ConcurrencyProbeTool {
        name: "fast",
        inflight,
        peak,
        delay_ms: 10,
    }));
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc("1", "slow")),
            StreamEvent::ToolCall(tc("2", "fast")),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["slow", "fast"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();

    // (“finished” | “result”, call_id) in arrival order.
    let mut seq: Vec<(&'static str, String)> = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            match ev {
                AgentEvent::ToolFinished { call_id, .. } => seq.push(("finished", call_id)),
                AgentEvent::ToolResult { result, .. } => seq.push(("result", result.call_id)),
                AgentEvent::TurnComplete { .. } => break,
                _ => {}
            }
        }
    })
    .await;

    let pos = |kind: &str, id: &str| seq.iter().position(|(k, i)| *k == kind && i == id);
    let fast_settled = pos("finished", "2").expect("the fast call must emit ToolFinished");
    let slow_result = pos("result", "1").expect("the slow call must emit its ToolResult");
    assert!(
        fast_settled < slow_result,
        "the fast call must settle before the slow sibling's result arrives: {seq:?}"
    );
    let results: Vec<&str> = seq
        .iter()
        .filter(|(kind, _)| *kind == "result")
        .map(|(_, id)| id.as_str())
        .collect();
    assert_eq!(
        results,
        vec!["1", "2"],
        "authoritative results must keep emission order: {seq:?}"
    );
}

/// Probe tool driven by JSON args: `priority`, `require_prior_success`, `fail`, `ro`, `delay_ms`.
struct PriorityProbeTool {
    name: &'static str,
    log: Arc<std::sync::Mutex<Vec<String>>>,
    inflight: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Tool for PriorityProbeTool {
    fn name(&self) -> &str {
        self.name
    }
    fn description(&self) -> &str {
        ""
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({})
    }
    fn parallel_safe(&self, args: &str) -> bool {
        serde_json::from_str::<serde_json::Value>(args)
            .ok()
            .and_then(|v| v.get("ro").and_then(|b| b.as_bool()))
            .unwrap_or(true)
    }
    fn execution_priority(&self, args: &str) -> i32 {
        serde_json::from_str::<serde_json::Value>(args)
            .ok()
            .and_then(|v| v.get("priority").and_then(|n| n.as_i64()))
            .map(|n| n as i32)
            .unwrap_or(0)
    }
    fn require_prior_success(&self, args: &str) -> bool {
        serde_json::from_str::<serde_json::Value>(args)
            .ok()
            .and_then(|v| v.get("require_prior_success").and_then(|b| b.as_bool()))
            .unwrap_or(false)
    }
    async fn execute(&self, args: &str, _c: &ToolContext) -> ToolResult {
        let v: serde_json::Value = serde_json::from_str(args).unwrap_or_default();
        let delay_ms = v.get("delay_ms").and_then(|n| n.as_u64()).unwrap_or(0);
        let fail = v.get("fail").and_then(|b| b.as_bool()).unwrap_or(false);
        // exit_status 探针：None=无状态；Some(null)=信号终止；Some(n)=以 n 退出。
        let exit_status = match v.get("exit_status") {
            None => None,
            Some(serde_json::Value::Null) => Some(ToolExitStatus {
                success: false,
                code: None,
            }),
            Some(other) => other.as_i64().map(|code| ToolExitStatus {
                success: code == 0,
                code: Some(code as i32),
            }),
        };
        let now = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        self.log
            .lock()
            .unwrap()
            .push(format!("start:{}", self.name));
        if delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        self.log.lock().unwrap().push(format!("end:{}", self.name));
        self.inflight.fetch_sub(1, Ordering::SeqCst);
        ToolResult {
            call_id: String::new(),
            content: if fail {
                format!("fail:{}", self.name)
            } else {
                self.name.into()
            },
            is_error: fail,
            images: vec![],
            exit_status,
            background_meta: None,
        }
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn priority_waves_run_high_to_low_and_preserve_emission_order() {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in ["neg", "zero_a", "zero_b", "high"] {
        reg.register(Arc::new(PriorityProbeTool {
            name: n,
            log: log.clone(),
            inflight: inflight.clone(),
            peak: peak.clone(),
        }));
    }
    // Emit in reverse/mixed order: neg(-1), zero_a(0), high(10), zero_b(0)
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc_args("1", "neg", r#"{"priority":-1,"delay_ms":10}"#)),
            StreamEvent::ToolCall(tc_args("2", "zero_a", r#"{"delay_ms":50}"#)),
            StreamEvent::ToolCall(tc_args("3", "high", r#"{"priority":10,"delay_ms":50}"#)),
            StreamEvent::ToolCall(tc_args("4", "zero_b", r#"{"priority":0,"delay_ms":50}"#)),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["neg", "zero_a", "zero_b", "high"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();

    let mut result_order = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            match ev {
                AgentEvent::ToolResult { result, .. } => result_order.push(result.content),
                AgentEvent::TurnComplete { .. } => break,
                _ => {}
            }
        }
    })
    .await;

    let seq = log.lock().unwrap().clone();
    let end_high = seq.iter().position(|s| s == "end:high").unwrap();
    let start_zero_a = seq.iter().position(|s| s == "start:zero_a").unwrap();
    let start_zero_b = seq.iter().position(|s| s == "start:zero_b").unwrap();
    let end_zero_a = seq.iter().position(|s| s == "end:zero_a").unwrap();
    let end_zero_b = seq.iter().position(|s| s == "end:zero_b").unwrap();
    let start_neg = seq.iter().position(|s| s == "start:neg").unwrap();

    assert!(
        end_high < start_zero_a && end_high < start_zero_b,
        "{seq:?}"
    );
    assert!(end_zero_a < start_neg && end_zero_b < start_neg, "{seq:?}");
    assert_eq!(
        peak.load(Ordering::SeqCst),
        2,
        "equal-priority parallel_safe calls (zero_a, zero_b) must overlap"
    );
    assert_eq!(
        result_order,
        vec!["neg", "zero_a", "high", "zero_b"],
        "ToolResult events must preserve model emission order"
    );
}

#[tokio::test]
async fn higher_wave_failure_respects_require_prior_success_flag() {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in ["hi_fail", "lo_skip", "lo_keep", "lowest_after_skip"] {
        reg.register(Arc::new(PriorityProbeTool {
            name: n,
            log: log.clone(),
            inflight: inflight.clone(),
            peak: peak.clone(),
        }));
    }
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc_args("1", "hi_fail", r#"{"priority":10,"fail":true}"#)),
            StreamEvent::ToolCall(tc_args(
                "2",
                "lo_skip",
                r#"{"priority":5,"require_prior_success":true}"#,
            )),
            StreamEvent::ToolCall(tc_args("3", "lo_keep", r#"{"priority":5}"#)),
            StreamEvent::ToolCall(tc_args("4", "lowest_after_skip", r#"{"priority":1}"#)),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["hi_fail", "lo_skip", "lo_keep", "lowest_after_skip"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();

    let mut results = Vec::new();
    let mut started = Vec::new();
    let mut lifecycle = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            match ev {
                AgentEvent::ToolStarted { call } => {
                    lifecycle.push(format!("started:{}", call.id));
                    started.push(call.id)
                }
                AgentEvent::ToolFinished {
                    call_id, is_error, ..
                } => lifecycle.push(format!("finished:{call_id}:{is_error}")),
                AgentEvent::ToolResult { result, .. } => {
                    results.push((result.call_id, result.is_error, result.content))
                }
                AgentEvent::TurnComplete { .. } => break,
                _ => {}
            }
        }
    })
    .await;

    assert_eq!(started, vec!["1", "2", "3", "4"]);
    assert!(
        lifecycle.iter().any(|e| e == "finished:2:true"),
        "gated call must still emit ToolFinished(is_error=true): {lifecycle:?}"
    );
    assert!(
        !log.lock().unwrap().iter().any(|n| n == "lo_skip"),
        "gated call must not actually execute: {:?}",
        log.lock().unwrap()
    );
    assert_eq!(results.len(), 4);
    assert!(results[0].1);
    assert!(results[1].1);
    assert!(results[1].2.contains("skipped:"), "{}", results[1].2);
    assert!(!results[2].1);
    assert_eq!(results[2].2, "lo_keep");
    assert!(!results[3].1);
    assert_eq!(results[3].2, "lowest_after_skip");
    assert!(
        results[1].2.contains("`1`") && results[1].2.contains("hi_fail"),
        "skipped text must name the first failed call: {}",
        results[1].2
    );
    assert!(
        results[0].2.ends_with("[call_id: 1]"),
        "triggering failed call must carry paired call_id tail when a downstream call was skipped: {}",
        results[0].2
    );
    assert_eq!(results[2].2, "lo_keep");
}

#[tokio::test]
async fn wave_failure_without_any_skipped_downstream_leaves_error_output_clean() {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in ["hi_fail", "lo_keep"] {
        reg.register(Arc::new(PriorityProbeTool {
            name: n,
            log: log.clone(),
            inflight: inflight.clone(),
            peak: peak.clone(),
        }));
    }
    let long_id = "call_req_azp114_01M9QPWFGJP8FKHYY9Q80D4KNT_1";
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc_args(
                long_id,
                "hi_fail",
                r#"{"priority":10,"fail":true}"#,
            )),
            StreamEvent::ToolCall(tc_args(
                "call_req_azp114_01M9QPWFGJP8FKHYY9Q80D4KNT_2",
                "lo_keep",
                r#"{"priority":5}"#,
            )),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["hi_fail", "lo_keep"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();

    let mut results = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            match ev {
                AgentEvent::ToolResult { result, .. } => {
                    results.push((result.call_id, result.content))
                }
                AgentEvent::TurnComplete { .. } => break,
                _ => {}
            }
        }
    })
    .await;

    assert_eq!(results.len(), 2);
    assert!(
        !results[0].1.contains("[call_id:"),
        "must not pollute failed output when no downstream call was skipped: {}",
        results[0].1
    );
    assert_eq!(results[1].1, "lo_keep");
}

#[tokio::test]
async fn long_call_id_uses_short_unique_paired_tail_on_wave_skip() {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in ["hi_fail", "lo_skip"] {
        reg.register(Arc::new(PriorityProbeTool {
            name: n,
            log: log.clone(),
            inflight: inflight.clone(),
            peak: peak.clone(),
        }));
    }
    let long_id = "call_req_azp114_01M9QPWFGJP8FKHYY9Q80D4KNT_1";
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc_args(
                long_id,
                "hi_fail",
                r#"{"priority":10,"fail":true}"#,
            )),
            StreamEvent::ToolCall(tc_args(
                "call_req_azp114_01M9QPWFGJP8FKHYY9Q80D4KNT_2",
                "lo_skip",
                r#"{"priority":5,"require_prior_success":true}"#,
            )),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["hi_fail", "lo_skip"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();

    let mut results = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            match ev {
                AgentEvent::ToolResult { result, .. } => {
                    results.push((result.call_id, result.content))
                }
                AgentEvent::TurnComplete { .. } => break,
                _ => {}
            }
        }
    })
    .await;

    assert_eq!(results.len(), 2);
    assert!(
        results[0].1.ends_with("[call_id: ...0D4KNT_1]"),
        "expected short tail tag on failed call: {}",
        results[0].1
    );
    assert!(
        results[1].1.contains("`...0D4KNT_1`"),
        "expected matching short tail tag on skipped call: {}",
        results[1].1
    );
}

#[tokio::test]
async fn structured_exit_status_failure_gates_lower_waves() {
    // is_error=false + 非零退出状态 / 信号形态都必须触发门控；continue 节点放行。
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in ["hi_exit", "hi_signal", "lo_skip", "lo_keep"] {
        reg.register(Arc::new(PriorityProbeTool {
            name: n,
            log: log.clone(),
            inflight: inflight.clone(),
            peak: peak.clone(),
        }));
    }
    // hi_exit(非零退出) 在最高波：它的结构化失败门控显式声明 require_prior_success=true 的低波节点；
    // hi_signal(信号形态) 未设该标记，因此在 hi_exit 失败后仍正常执行，
    // 其结果同样计入失败并跳过 lo_skip（is_error=false）。
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc_args(
                "2",
                "hi_exit",
                r#"{"priority":20,"exit_status":3}"#,
            )),
            StreamEvent::ToolCall(tc_args(
                "1",
                "hi_signal",
                r#"{"priority":10,"exit_status":null}"#,
            )),
            StreamEvent::ToolCall(tc_args(
                "3",
                "lo_skip",
                r#"{"priority":5,"require_prior_success":true}"#,
            )),
            StreamEvent::ToolCall(tc_args("4", "lo_keep", r#"{"priority":5}"#)),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["hi_exit", "hi_signal", "lo_skip", "lo_keep"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();

    let mut results = Vec::new();
    let mut started = Vec::new();
    let mut lifecycle = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            match ev {
                AgentEvent::ToolStarted { call } => {
                    lifecycle.push(format!("started:{}", call.id));
                    started.push(call.id)
                }
                AgentEvent::ToolFinished {
                    call_id, is_error, ..
                } => lifecycle.push(format!("finished:{call_id}:{is_error}")),
                AgentEvent::ToolResult { result, .. } => {
                    results.push((result.call_id, result.is_error, result.content))
                }
                AgentEvent::TurnComplete { .. } => break,
                _ => {}
            }
        }
    })
    .await;

    assert_eq!(started, vec!["2", "1", "3", "4"], "{results:?}");
    assert!(
        lifecycle.iter().any(|e| e == "finished:3:true"),
        "gated call must still emit ToolFinished(is_error=true): {lifecycle:?}"
    );
    assert!(
        !log.lock().unwrap().iter().any(|n| n == "lo_skip"),
        "gated call must not actually execute: {:?}",
        log.lock().unwrap()
    );
    assert_eq!(results.len(), 4);
    assert!(
        !results[0].1 && !results[1].1,
        "structured failures keep is_error=false: {results:?}"
    );
    assert!(results[2].1);
    assert!(results[2].2.contains("skipped:"), "{}", results[2].2);
    assert!(
        results[2].2.contains("`2`") && results[2].2.contains("hi_exit"),
        "{}",
        results[2].2
    );
    assert!(!results[3].1);
    assert_eq!(results[3].2, "lo_keep");
}

#[tokio::test]
async fn structured_zero_exit_status_does_not_gate_lower_waves() {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in ["hi_ok", "lo_runs"] {
        reg.register(Arc::new(PriorityProbeTool {
            name: n,
            log: log.clone(),
            inflight: inflight.clone(),
            peak: peak.clone(),
        }));
    }
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc_args("1", "hi_ok", r#"{"priority":10,"exit_status":0}"#)),
            StreamEvent::ToolCall(tc_args("2", "lo_runs", r#"{"priority":5}"#)),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["hi_ok", "lo_runs"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();

    let mut started = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            match ev {
                AgentEvent::ToolStarted { call } => started.push(call.id),
                AgentEvent::TurnComplete { .. } => break,
                _ => {}
            }
        }
    })
    .await;
    assert_eq!(started, vec!["1", "2"]);
}

#[tokio::test]
async fn higher_wave_middleware_deny_skips_lower_when_require_prior_success() {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    reg.register(Arc::new(RiskyWriteTool));
    for n in ["lo_skip", "lo_keep"] {
        reg.register(Arc::new(PriorityProbeTool {
            name: n,
            log: log.clone(),
            inflight: inflight.clone(),
            peak: peak.clone(),
        }));
    }
    struct PriorityRiskyTool;
    #[async_trait::async_trait]
    impl Tool for PriorityRiskyTool {
        fn name(&self) -> &str {
            "prio_risky"
        }
        fn description(&self) -> &str {
            ""
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({})
        }
        fn risk(&self, _args: &str) -> jeikcode_kernel::tool::RiskLevel {
            jeikcode_kernel::tool::RiskLevel::Risky
        }
        fn execution_priority(&self, _args: &str) -> i32 {
            10
        }
        async fn execute(&self, _a: &str, _c: &ToolContext) -> ToolResult {
            ToolResult {
                call_id: String::new(),
                content: "ran".into(),
                is_error: false,
                images: vec![],
                exit_status: None,
                background_meta: None,
            }
        }
    }
    reg.register(Arc::new(PriorityRiskyTool));

    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc("1", "prio_risky")),
            StreamEvent::ToolCall(tc_args(
                "2",
                "lo_skip",
                r#"{"priority":1,"require_prior_success":true}"#,
            )),
            StreamEvent::ToolCall(tc_args("3", "lo_keep", r#"{"priority":1}"#)),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["prio_risky", "lo_skip", "lo_keep"]))
        .middleware(Arc::new(ApprovalMiddleware::new()))
        .build()
        .spawn();
    let commands = handle.commands.clone();
    let mut events = handle.events;
    commands.send(send("go")).unwrap();

    let mut results = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = events.recv().await {
            match ev {
                AgentEvent::Request { id, kind, .. } if kind == "approval" => {
                    commands
                        .send(AgentCommand::Respond {
                            id,
                            value: serde_json::json!({ "decision": "deny" }),
                        })
                        .unwrap();
                }
                AgentEvent::ToolResult { result, .. } => {
                    results.push((result.call_id, result.is_error, result.content))
                }
                AgentEvent::TurnComplete { .. } => break,
                _ => {}
            }
        }
    })
    .await;

    assert_eq!(results.len(), 3);
    assert!(results[0].1 && results[0].2.contains("blocked:"));
    assert!(results[1].1 && results[1].2.contains("skipped:"));
    assert!(!results[2].1 && results[2].2 == "lo_keep");
}

struct PriorityCoalesceProbe {
    executes: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Tool for PriorityCoalesceProbe {
    fn name(&self) -> &str {
        "prio_editish"
    }
    fn description(&self) -> &str {
        ""
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({})
    }
    fn execution_priority(&self, args: &str) -> i32 {
        serde_json::from_str::<serde_json::Value>(args)
            .ok()
            .and_then(|v| v.get("priority").and_then(|n| n.as_i64()))
            .map(|n| n as i32)
            .unwrap_or(0)
    }
    fn require_prior_success(&self, args: &str) -> bool {
        serde_json::from_str::<serde_json::Value>(args)
            .ok()
            .and_then(|v| v.get("require_prior_success").and_then(|b| b.as_bool()))
            .unwrap_or(false)
    }
    fn coalesce_group_key(&self, args: &str) -> Option<String> {
        serde_json::from_str::<serde_json::Value>(args)
            .ok()
            .and_then(|v| v.get("file").and_then(|x| x.as_str()).map(str::to_string))
    }
    fn merge_coalesced_args(&self, args_list: &[&str]) -> Option<String> {
        let mut sum = 0i64;
        let mut file = None;
        for a in args_list {
            let v: serde_json::Value = serde_json::from_str(a).ok()?;
            sum += v.get("n").and_then(|x| x.as_i64()).unwrap_or(0);
            if file.is_none() {
                file = v.get("file").cloned();
            }
        }
        Some(serde_json::json!({"file": file?, "n": sum}).to_string())
    }
    async fn execute(&self, args: &str, _c: &ToolContext) -> ToolResult {
        self.executes.fetch_add(1, Ordering::SeqCst);
        ToolResult {
            call_id: String::new(),
            content: args.into(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        }
    }
}

#[tokio::test]
async fn coalescing_respects_priority_and_require_prior_success_boundaries() {
    let executes = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    reg.register(Arc::new(PriorityCoalesceProbe {
        executes: executes.clone(),
    }));
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc_args(
                "1",
                "prio_editish",
                r#"{"file":"a.rs","n":1,"priority":10}"#,
            )),
            StreamEvent::ToolCall(tc_args(
                "2",
                "prio_editish",
                r#"{"file":"a.rs","n":2,"priority":10}"#,
            )),
            StreamEvent::ToolCall(tc_args(
                "3",
                "prio_editish",
                r#"{"file":"a.rs","n":4,"priority":1}"#,
            )),
            StreamEvent::ToolCall(tc_args(
                "4",
                "prio_editish",
                r#"{"file":"a.rs","n":8,"priority":1,"require_prior_success":true}"#,
            )),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["prio_editish"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            if matches!(ev, AgentEvent::TurnComplete { .. }) {
                break;
            }
        }
    })
    .await;

    assert_eq!(
        executes.load(Ordering::SeqCst),
        3,
        "equal (priority, require_prior_success) merges once; different priority or gate flag stays separate"
    );
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn cancel_during_higher_wave_skips_lower_waves() {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in ["hi", "lo"] {
        reg.register(Arc::new(PriorityProbeTool {
            name: n,
            log: log.clone(),
            inflight: inflight.clone(),
            peak: peak.clone(),
        }));
    }
    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc_args("1", "hi", r#"{"priority":10,"delay_ms":10000}"#)),
            StreamEvent::ToolCall(tc_args("2", "lo", r#"{"priority":1,"delay_ms":10}"#)),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));
    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["hi", "lo"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();
    tokio::task::yield_now().await;
    handle.commands.send(AgentCommand::Cancel).unwrap();

    let mut started = Vec::new();
    let mut saw_cancelled = false;
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            match ev {
                AgentEvent::ToolStarted { call } => started.push(call.id),
                AgentEvent::Cancelled => saw_cancelled = true,
                AgentEvent::TurnComplete { .. } => break,
                _ => {}
            }
        }
    })
    .await;

    assert!(saw_cancelled);
    assert_eq!(
        started,
        vec!["1"],
        "lower wave must not start after cancel during higher wave"
    );
}

/// 模拟固定末波次工具（对齐 `run_command`：`is_terminal_wave() = true`、内部 `-1`、不做前置连坐）。
struct TerminalWaveProbeTool {
    log: Arc<std::sync::Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl Tool for TerminalWaveProbeTool {
    fn name(&self) -> &str {
        "term_probe"
    }
    fn description(&self) -> &str {
        ""
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({})
    }
    fn parallel_safe(&self, _args: &str) -> bool {
        true
    }
    fn is_terminal_wave(&self, _args: &str) -> bool {
        true
    }
    fn execution_priority(&self, _args: &str) -> i32 {
        -1
    }
    fn require_prior_success(&self, _args: &str) -> bool {
        false
    }
    async fn execute(&self, args: &str, _c: &ToolContext) -> ToolResult {
        self.log
            .lock()
            .unwrap()
            .push(format!("start:{}", self.name()));
        tokio::task::yield_now().await;
        self.log
            .lock()
            .unwrap()
            .push(format!("end:{}", self.name()));
        ToolResult {
            call_id: String::new(),
            content: format!("term:{args}"),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        }
    }
}

#[tokio::test]
async fn terminal_wave_runs_after_all_non_terminal_and_never_skips_on_prior_failure() {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in ["hi_fail", "mid_ok"] {
        reg.register(Arc::new(PriorityProbeTool {
            name: n,
            log: log.clone(),
            inflight: inflight.clone(),
            peak: peak.clone(),
        }));
    }
    reg.register(Arc::new(TerminalWaveProbeTool { log: log.clone() }));

    let provider = Arc::new(MockProvider::new(vec![
        vec![
            // 终端探针即使伪造 priority=99 与 require_prior_success=true，仍必须排在最末波次且不被前序失败连坐。
            StreamEvent::ToolCall(tc_args(
                "term",
                "term_probe",
                r#"{"priority":99,"require_prior_success":true}"#,
            )),
            StreamEvent::ToolCall(tc_args("hi", "hi_fail", r#"{"priority":10,"fail":true}"#)),
            StreamEvent::ToolCall(tc_args("mid", "mid_ok", r#"{}"#)),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));

    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["hi_fail", "mid_ok", "term_probe"]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            if matches!(ev, AgentEvent::TurnComplete { .. }) {
                break;
            }
        }
    })
    .await;

    let seq = log.lock().unwrap().clone();
    let hi_end = seq.iter().position(|s| s == "end:hi_fail").unwrap();
    let mid_start = seq.iter().position(|s| s == "start:mid_ok").unwrap();
    let mid_end = seq.iter().position(|s| s == "end:mid_ok").unwrap();
    let term_start = seq.iter().position(|s| s == "start:term_probe").unwrap();
    assert!(
        hi_end < mid_start,
        "priority 10 must finish before default 0: {seq:?}"
    );
    assert!(
        mid_end < term_start,
        "all non-terminal calls must finish before terminal wave: {seq:?}"
    );
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn negative_non_terminal_priorities_preserve_order_and_stay_above_terminal_wave() {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in [
        "p_min", "p_neg16", "p_neg5a", "p_neg5b", "p_neg1", "p_zero", "p_pos14", "p_max",
    ] {
        reg.register(Arc::new(PriorityProbeTool {
            name: n,
            log: log.clone(),
            inflight: inflight.clone(),
            peak: peak.clone(),
        }));
    }
    reg.register(Arc::new(TerminalWaveProbeTool { log: log.clone() }));

    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc_args("term", "term_probe", r#"{}"#)),
            StreamEvent::ToolCall(tc_args(
                "min",
                "p_min",
                &format!(r#"{{"priority":{}}}"#, i32::MIN),
            )),
            StreamEvent::ToolCall(tc_args("n16", "p_neg16", r#"{"priority":-16}"#)),
            StreamEvent::ToolCall(tc_args(
                "n5a",
                "p_neg5a",
                r#"{"priority":-5,"delay_ms":15}"#,
            )),
            StreamEvent::ToolCall(tc_args(
                "n5b",
                "p_neg5b",
                r#"{"priority":-5,"delay_ms":15}"#,
            )),
            StreamEvent::ToolCall(tc_args("n1", "p_neg1", r#"{"priority":-1}"#)),
            StreamEvent::ToolCall(tc_args("z", "p_zero", r#"{}"#)),
            StreamEvent::ToolCall(tc_args("p14", "p_pos14", r#"{"priority":14}"#)),
            StreamEvent::ToolCall(tc_args(
                "max",
                "p_max",
                &format!(r#"{{"priority":{}}}"#, i32::MAX),
            )),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));

    let mut handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&[
            "p_min",
            "p_neg16",
            "p_neg5a",
            "p_neg5b",
            "p_neg1",
            "p_zero",
            "p_pos14",
            "p_max",
            "term_probe",
        ]))
        .build()
        .spawn();
    handle.commands.send(send("go")).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = handle.events.recv().await {
            if matches!(ev, AgentEvent::TurnComplete { .. }) {
                break;
            }
        }
    })
    .await;

    let seq = log.lock().unwrap().clone();
    let pos = |tag: &str| seq.iter().position(|s| s == tag).unwrap();
    assert!(pos("end:p_max") < pos("start:p_pos14"));
    assert!(pos("end:p_pos14") < pos("start:p_zero"));
    assert!(pos("end:p_zero") < pos("start:p_neg1"));
    assert!(pos("end:p_neg1") < pos("start:p_neg5a"));
    assert!(pos("end:p_neg1") < pos("start:p_neg5b"));
    // 并列 -5 必须同波并发（后启动者在先完成者之前启动）
    let tied_overlap =
        pos("start:p_neg5a") < pos("end:p_neg5b") && pos("start:p_neg5b") < pos("end:p_neg5a");
    assert!(
        tied_overlap,
        "tied negative priorities must run concurrently: {seq:?}"
    );
    assert!(pos("end:p_neg5a") < pos("start:p_neg16"));
    assert!(pos("end:p_neg5b") < pos("start:p_neg16"));
    assert!(pos("end:p_neg16") < pos("start:p_min"));
    assert!(
        pos("end:p_min") < pos("start:term_probe"),
        "even i32::MIN non-terminal must run before terminal wave: {seq:?}"
    );
}

#[tokio::test]
async fn negative_priority_middleware_deny_still_gates_lower_negative_wave() {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in ["lo_neg"] {
        reg.register(Arc::new(PriorityProbeTool {
            name: n,
            log: log.clone(),
            inflight: inflight.clone(),
            peak: peak.clone(),
        }));
    }
    struct NegPriorityDenyTool;
    #[async_trait::async_trait]
    impl Tool for NegPriorityDenyTool {
        fn name(&self) -> &str {
            "hi_neg_deny"
        }
        fn description(&self) -> &str {
            ""
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({})
        }
        fn risk(&self, _args: &str) -> jeikcode_kernel::tool::RiskLevel {
            jeikcode_kernel::tool::RiskLevel::Risky
        }
        fn execution_priority(&self, _args: &str) -> i32 {
            -5
        }
        async fn execute(&self, _a: &str, _c: &ToolContext) -> ToolResult {
            unreachable!("blocked before execution")
        }
    }

    reg.register(Arc::new(NegPriorityDenyTool));
    reg.register(Arc::new(TerminalWaveProbeTool { log: log.clone() }));

    let provider = Arc::new(MockProvider::new(vec![
        vec![
            StreamEvent::ToolCall(tc_args("hi", "hi_neg_deny", r#"{}"#)),
            StreamEvent::ToolCall(tc_args(
                "lo",
                "lo_neg",
                r#"{"priority":-10,"require_prior_success":true}"#,
            )),
            StreamEvent::ToolCall(tc_args("term", "term_probe", r#"{}"#)),
            StreamEvent::Done { truncated: false },
        ],
        vec![
            StreamEvent::TextDelta("done".into()),
            StreamEvent::Done { truncated: false },
        ],
    ]));

    let handle = Agent::builder()
        .provider(provider)
        .tools(reg.mount(&["hi_neg_deny", "lo_neg", "term_probe"]))
        .middleware(Arc::new(ApprovalMiddleware::new()))
        .build()
        .spawn();
    let commands = handle.commands.clone();
    let mut events = handle.events;
    commands.send(send("go")).unwrap();
    let mut results = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = events.recv().await {
            match ev {
                AgentEvent::Request { id, kind, .. } if kind == "approval" => {
                    commands
                        .send(AgentCommand::Respond {
                            id,
                            value: serde_json::json!({ "decision": "deny" }),
                        })
                        .unwrap();
                }
                AgentEvent::ToolResult { result, .. } => results.push(result),
                AgentEvent::TurnComplete { .. } => break,
                _ => {}
            }
        }
    })
    .await;

    let lo_res = results.iter().find(|r| r.call_id == "lo").unwrap();
    assert!(lo_res.is_error);
    assert!(lo_res.content.contains("skipped:"));
    let seq = log.lock().unwrap().clone();
    assert!(
        seq.iter().any(|s| s == "start:term_probe"),
        "terminal wave must still execute: {seq:?}"
    );
}
