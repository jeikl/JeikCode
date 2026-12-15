//! Wander-loop steering for `code_explore`.
//!
//! Per-session counter over `grep` + `glob` + `read_file` combined. Crossing 7 in
//! a 10-call window appends the wander reminder to **that tool result**.
//! `code_explore` or a full window of 10 resets the counter to 0. Parallel tool
//! `after` hooks serialize on the session lock so the count stays exact.
//!
//! Enabled whenever `code_explore` is mounted. One [`CodeToolsFirstHook`]
//! instance is both a [`LifecycleHooks`] (session-end cleanup) and a
//! [`ToolMiddleware`], owned by [`crate::parts::CodingParts`] so a `/model`
//! respawn keeps the same meter.

use async_trait::async_trait;
use jeikcode_capabilities::reminder::system_reminder;
use jeikcode_kernel::hook::{LifecycleHooks, TurnCtx};
use jeikcode_kernel::message::{Conversation, Message};
use jeikcode_kernel::middleware::{AfterOutcome, ToolMiddleware};
use jeikcode_kernel::tool::{Tool, ToolResult};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const WANDER_WINDOW: u8 = 10;
const WANDER_NUDGE_AT: u8 = 8;

const WANDER_BODY: &str = "\
Little `code_explore` so far. If this is still primary code exploration, split intent \
and call `code_explore` in parallel.";

const WANDER_NEEDLE: &str = "Little `code_explore` so far";

#[derive(Default)]
struct WanderState {
    count: u8,
    /// `LATEST_ONLY` 瞬态游荡提醒待发送标记：不写入持久工具结果，仅在下次 `pre_request` 瞬态追加一次。
    pending_nudge: bool,
}

fn wander_meters() -> &'static Mutex<HashMap<String, WanderState>> {
    static MAP: OnceLock<Mutex<HashMap<String, WanderState>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_meters() -> std::sync::MutexGuard<'static, HashMap<String, WanderState>> {
    wander_meters().lock().unwrap_or_else(|e| e.into_inner())
}

/// Combined `grep`/`glob`/`read_file` window. Returns whether this call should
/// arm the transient `LATEST_ONLY` wander reminder. `code_explore` or a full window of
/// [`WANDER_WINDOW`] clears the count.
fn apply_wander(count: &mut u8, name: &str) -> bool {
    match name {
        "code_explore" => {
            *count = 0;
            false
        }
        "grep" | "glob" | "read" | "read_file" => {
            *count = count.saturating_add(1);
            let nudge = *count == WANDER_NUDGE_AT;
            if *count >= WANDER_WINDOW {
                *count = 0;
            }
            nudge
        }
        _ => false,
    }
}

fn note_wander(session_key: &str, name: &str) -> bool {
    let mut map = lock_meters();
    let slot = map.entry(session_key.to_string()).or_default();
    if name == "code_explore" {
        slot.count = 0;
        slot.pending_nudge = false;
        return false;
    }
    let triggered = apply_wander(&mut slot.count, name);
    if triggered {
        slot.pending_nudge = true;
    }
    triggered
}

fn take_pending_nudge(session_key: &str) -> bool {
    let mut map = lock_meters();
    let Some(slot) = map.get_mut(session_key) else {
        return false;
    };
    std::mem::take(&mut slot.pending_nudge)
}

fn drop_session(session_key: &str) {
    lock_meters().remove(session_key);
}

pub struct CodeToolsFirstHook {
    enabled: bool,
    session_key: String,
}

impl CodeToolsFirstHook {
    pub fn new(code_explore_mounted: bool, session_id: Option<&str>) -> Self {
        static ANON: AtomicU64 = AtomicU64::new(1);
        let session_key = match session_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => id.to_string(),
            None => format!("anon-{}", ANON.fetch_add(1, Ordering::Relaxed)),
        };
        Self {
            enabled: code_explore_mounted,
            session_key,
        }
    }
}

#[async_trait]
impl LifecycleHooks for CodeToolsFirstHook {
    async fn pre_request(&self, messages: &mut Vec<Message>, _ctx: &TurnCtx) {
        if !self.enabled {
            return;
        }
        if take_pending_nudge(&self.session_key) {
            let already_present = messages
                .last()
                .is_some_and(|m| m.text.contains(WANDER_NEEDLE));
            if !already_present {
                messages.push(Message::synthetic_user(system_reminder(WANDER_BODY)));
            }
        }
    }

    async fn session_end(&self, _convo: &Conversation) {
        drop_session(&self.session_key);
    }
}

#[async_trait]
impl ToolMiddleware for CodeToolsFirstHook {
    async fn after(&self, _result: &mut ToolResult, tool: Option<&dyn Tool>) -> AfterOutcome {
        if !self.enabled {
            return AfterOutcome::Proceed;
        }
        let Some(tool) = tool else {
            return AfterOutcome::Proceed;
        };
        let _ = note_wander(&self.session_key, tool.name());
        AfterOutcome::Proceed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::tool::ToolContext;
    use serde_json::json;

    struct Named(&'static str);

    #[async_trait]
    impl Tool for Named {
        fn name(&self) -> &str {
            self.0
        }
        fn description(&self) -> &str {
            ""
        }
        fn parameters_schema(&self) -> serde_json::Value {
            json!({"type": "object"})
        }
        async fn execute(&self, _args: &str, _ctx: &ToolContext) -> ToolResult {
            ToolResult {
                call_id: String::new(),
                content: String::new(),
                is_error: false,
                images: vec![],
                exit_status: None,
                background_meta: None,
            }
        }
    }

    fn result(content: &str) -> ToolResult {
        ToolResult {
            call_id: "c".into(),
            content: content.into(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        }
    }

    async fn after_named(hook: &CodeToolsFirstHook, name: &'static str, content: &str) -> String {
        let mut r = result(content);
        hook.after(&mut r, Some(&Named(name))).await;
        r.content
    }

    #[test]
    fn wander_counts_grep_glob_read_file_together_and_resets() {
        let mut n = 0u8;
        for _ in 0..7 {
            assert!(!apply_wander(&mut n, "grep"));
        }
        assert_eq!(n, 7);
        assert!(apply_wander(&mut n, "glob"), "8th combined wander nudges");
        assert_eq!(n, 8);
        assert!(!apply_wander(&mut n, "read"));
        assert_eq!(n, 9);
        assert!(!apply_wander(&mut n, "grep"), "10th combined call clears");
        assert_eq!(n, 0);
    }

    /// The legacy `read_file` alias counts exactly like the canonical `read` — old
    /// transcripts (and gateways that still emit the alias) must not slip past the meter.
    #[test]
    fn legacy_read_file_alias_still_counts_as_a_wander_call() {
        let mut n = 0u8;
        for _ in 0..7 {
            assert!(!apply_wander(&mut n, "grep"));
        }
        assert!(apply_wander(&mut n, "read_file"), "alias counts too");
        assert_eq!(n, 8);
    }

    #[test]
    fn wander_one_kind_does_not_need_seven_of_the_same() {
        let mut n = 0u8;
        assert!(!apply_wander(&mut n, "grep"));
        assert!(!apply_wander(&mut n, "grep"));
        assert!(!apply_wander(&mut n, "glob"));
        assert!(!apply_wander(&mut n, "glob"));
        assert!(!apply_wander(&mut n, "read"));
        assert!(!apply_wander(&mut n, "read"));
        assert!(!apply_wander(&mut n, "grep"));
        assert!(apply_wander(&mut n, "glob"));
        assert_eq!(n, 8);
    }

    #[test]
    fn code_explore_clears_the_combined_count() {
        let mut n = 0u8;
        for _ in 0..6 {
            apply_wander(&mut n, "read");
        }
        assert_eq!(n, 6);
        assert!(!apply_wander(&mut n, "code_explore"));
        assert_eq!(n, 0);
        for _ in 0..7 {
            assert!(!apply_wander(&mut n, "grep"));
        }
        assert!(apply_wander(&mut n, "grep"));
    }

    #[test]
    fn other_tools_do_not_move_the_window() {
        let mut n = 0u8;
        apply_wander(&mut n, "grep");
        assert!(!apply_wander(&mut n, "edit"));
        assert!(!apply_wander(&mut n, "repo_map"));
        assert_eq!(n, 1);
    }

    #[tokio::test]
    async fn unmounted_hook_does_not_nudge() {
        let off = CodeToolsFirstHook::new(false, Some("sess-off"));
        for _ in 0..8 {
            let out = after_named(&off, "grep", "hits").await;
            assert!(!out.contains(WANDER_NEEDLE), "{out}");
        }
        off.session_end(&Conversation::default()).await;
    }

    fn dummy_turn_ctx() -> TurnCtx {
        TurnCtx {
            session_id: None,
            round: 1,
            max_rounds: Some(50),
            cache_epoch: 0,
            context_window: 128_000,
            used_tokens: 0,
            turn_id: 1,
            request_id: 1,
        }
    }

    #[tokio::test]
    async fn wander_injects_latest_only_transient_nudge_on_eighth_call() {
        let hook = CodeToolsFirstHook::new(true, Some("sess-wander"));
        let names = [
            "grep", "glob", "read", "grep", "glob", "read", "grep", "glob",
        ];
        for name in names {
            let out = after_named(&hook, name, "hits").await;
            assert_eq!(
                out, "hits",
                "LATEST_ONLY must not mutate persisted tool results"
            );
        }
        // 首次 pre_request 收到瞬态提醒
        let mut wire1 = vec![Message::user("explore")];
        hook.pre_request(&mut wire1, &dummy_turn_ctx()).await;
        assert_eq!(wire1.len(), 2);
        assert!(wire1[1].synthetic && wire1[1].text.contains(WANDER_NEEDLE));

        // 下一轮 pre_request 不再重复堆积（已消费）
        let mut wire2 = vec![Message::user("explore")];
        hook.pre_request(&mut wire2, &dummy_turn_ctx()).await;
        assert_eq!(wire2.len(), 1, "transient nudge must not persist or repeat");
        hook.session_end(&Conversation::default()).await;
    }

    #[tokio::test]
    async fn wander_meters_are_isolated_per_session() {
        let a = CodeToolsFirstHook::new(true, Some("sess-a"));
        let b = CodeToolsFirstHook::new(true, Some("sess-b"));
        for _ in 0..8 {
            after_named(&a, "grep", "a").await;
        }
        let mut b_wire = vec![Message::user("b")];
        b.pre_request(&mut b_wire, &dummy_turn_ctx()).await;
        assert_eq!(
            b_wire.len(),
            1,
            "session B must not inherit A's pending nudge"
        );
        a.session_end(&Conversation::default()).await;
        b.session_end(&Conversation::default()).await;
    }

    #[tokio::test]
    async fn code_explore_result_resets_so_later_greps_do_not_nudge_early() {
        let hook = CodeToolsFirstHook::new(true, Some("sess-reset"));
        for _ in 0..6 {
            after_named(&hook, "read", "x").await;
        }
        after_named(&hook, "code_explore", "graph").await;
        for _ in 0..7 {
            after_named(&hook, "grep", "x").await;
        }
        let mut before = vec![Message::user("u")];
        hook.pre_request(&mut before, &dummy_turn_ctx()).await;
        assert_eq!(before.len(), 1, "7 calls after reset must not nudge yet");

        after_named(&hook, "grep", "x").await;
        let mut after = vec![Message::user("u")];
        hook.pre_request(&mut after, &dummy_turn_ctx()).await;
        assert_eq!(after.len(), 2);
        assert!(after[1].text.contains(WANDER_NEEDLE));
        hook.session_end(&Conversation::default()).await;
    }
}
