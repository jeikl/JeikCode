//! `StatusReminderHook` — a per-turn `<system-reminder>` tail carrying live runtime status
//! (local timestamp to seconds + round budget) so the model can pace itself and resolve
//! relative dates ("yesterday") into concrete `after`/`before` for [`recall`](super::recall).
//! This is the **sole** model-facing calendar clock (the persona no longer freezes a duplicate
//! `Today's date`), with NO context-usage gauge — context pressure is handled silently by
//! auto-compaction, never pushed to the model (see `render`).
//!
//! Cache-safety: appended once per user turn in [`LifecycleHooks::turn_start`] to the
//! **BOTTOM of the current real user message**. This keeps one wire-level user block,
//! avoids role confusion from a separate synthetic user instruction, and remains
//! append-only across tool-loop rounds. An existing date reminder is never rewritten
//! (keyword list changes land on the *next* user turn only). Session-temp long-bash
//! keywords are included only when that overlay is non-empty — same empty-hides
//! lifecycle as the WebUI todo panel.
//!
//! The body is wrapped in `<system-reminder>…</system-reminder>` so the model reads it as
//! INJECTED CONTEXT, not the user's own words (matching `PlanModeReminderHook`'s convention).
//! Wall-clock lives in L1 (the kernel is clock-free); this reads the system-local time.

use async_trait::async_trait;
use chrono::{DateTime, Local};
use jeikcode_kernel::hook::LifecycleHooks;
#[cfg(test)]
use jeikcode_kernel::hook::TurnCtx;
use jeikcode_kernel::message::{Conversation, Role};
#[cfg(feature = "tools")]
use std::sync::Arc;

#[cfg(feature = "tools")]
use crate::tools::bash_runtime::{ActiveBackgroundTask, BashRuntimeState};

pub const SESSION_ID_PREFIX: &str = "Current session ID: ";

/// 格式化当前本地时间行（精确到秒并保留 `Current date:` 前缀以兼容历史解析与缓存边界）。
fn format_current_date_line(now: DateTime<Local>) -> String {
    format!(
        "Current date: {} ({}, {})",
        now.format("%Y-%m-%d %H:%M:%S"),
        now.format("%a"),
        now.format("%:z")
    )
}

/// 构建单次注入的会话 ID 提示行，严格约束仅在排查配置目录会话文件或传递工具/技能参数时才读取磁盘会话。
fn format_session_id_line(session_id: &str) -> String {
    format!(
        "{SESSION_ID_PREFIX}{session_id} — Use this ONLY when the user reports session-data anomalies, when invoking a skill or tool that accepts a session ID, or when troubleshooting programmatic bugs such as frontend rendering misalignment or backend message persistence accuracy in the config directory's session files. Otherwise, when the user asks what was discussed earlier or whether you forgot prior conversation, always answer directly from the active conversation context. Inspect the current session file in the config directory if and only if the user explicitly asks to inspect or troubleshoot it."
    )
}

/// Injects a `<system-reminder>` status tail from round 2 of each turn onward.
pub struct StatusReminderHook {
    #[cfg(feature = "tools")]
    bash_runtime: Arc<BashRuntimeState>,
    session_id: Option<String>,
}

impl StatusReminderHook {
    pub fn new() -> Self {
        Self {
            #[cfg(feature = "tools")]
            bash_runtime: Arc::new(BashRuntimeState::new()),
            session_id: None,
        }
    }

    /// 绑定当前会话 ID，供首轮或缺少该标记的旧会话在发送前于最新用户提问尾部补注一次。
    pub fn with_session_id(mut self, session_id: impl Into<String>) -> Self {
        let id = session_id.into();
        let trimmed = id.trim();
        self.session_id = (!trimmed.is_empty()).then(|| trimmed.to_string());
        self
    }

    #[cfg(feature = "tools")]
    pub fn with_runtime_state(bash_runtime: Arc<BashRuntimeState>) -> Self {
        Self {
            bash_runtime,
            session_id: None,
        }
    }

    fn effective_session_id(&self) -> Option<String> {
        if let Some(id) = self
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(id.to_string());
        }
        #[cfg(feature = "tools")]
        {
            self.bash_runtime
                .session_id()
                .map(|id| id.trim().to_string())
                .filter(|id| !id.is_empty())
        }
        #[cfg(not(feature = "tools"))]
        {
            None
        }
    }

    /// 对齐所有真实用户消息中的旧版/继承 `Current session ID:` 标记为当前有效会话 ID。
    /// 内容一致时不触发任何文本变更，确保正常对话的提示词前缀字节稳定。
    fn reconcile_session_ids(&self, convo: &mut Conversation) {
        let Some(sid) = self.effective_session_id() else {
            return;
        };
        for msg in convo
            .messages
            .iter_mut()
            .filter(|m| m.role == Role::User && !m.synthetic)
        {
            if msg.text.contains(SESSION_ID_PREFIX) {
                let updated = rewrite_session_id_in_text(&msg.text, &sid);
                if updated != msg.text {
                    msg.text = updated;
                }
            }
        }
    }

    /// 仅扫描真实用户消息：当真实用户消息尚未包含当前 `Current session ID: {sid}` 时才需要注入。
    fn pending_session_id_for_turn(&self, convo: &Conversation) -> Option<String> {
        let sid = self.effective_session_id()?;
        let needle = format!("{SESSION_ID_PREFIX}{sid}");
        let already_injected = convo.messages.iter().any(|message| {
            message.role == Role::User && !message.synthetic && message.text.contains(&needle)
        });
        (!already_injected).then_some(sid)
    }

    /// Build the `<system-reminder>` body from wall-clock `now` and the turn context. Pure
    /// (clock + ctx injected) so it is unit-testable without a running agent.
    #[cfg(test)]
    fn render(now: DateTime<Local>, ctx: &TurnCtx) -> String {
        Self::new().render_with_runtime(now, ctx)
    }

    #[cfg(test)]
    fn render_with_runtime(&self, now: DateTime<Local>, ctx: &TurnCtx) -> String {
        let mut lines = Vec::with_capacity(2);
        lines.push(format_current_date_line(now));
        lines.push(format!("Turn round: {}", ctx.round));
        let mut out = crate::reminder::system_reminder(&lines.join("\n"));
        #[cfg(feature = "tools")]
        self.append_back_process_tail(&mut out);
        out
    }

    fn render_turn_start(&self, now: DateTime<Local>, session_id: Option<&str>) -> String {
        crate::reminder::system_reminder(&self.date_and_runtime_lines(now, session_id))
    }

    #[cfg(feature = "tools")]
    fn render_back_process_block(&self) -> Option<String> {
        let tasks = self.bash_runtime.active_background_tasks();
        if tasks.is_empty() {
            return None;
        }
        let mut lines = Vec::with_capacity(tasks.len() + 1);
        for (idx, t) in tasks.iter().enumerate() {
            lines.push(active_back_process_line(idx + 1, t));
        }
        lines.push(
            "notice: If any listed process disappears in a later turn, it has already stopped."
                .to_string(),
        );
        Some(crate::reminder::back_process_block(&lines.join("\n")))
    }

    #[cfg(feature = "tools")]
    fn append_back_process_tail(&self, text: &mut String) {
        if text.trim_end().ends_with("</back_process>") {
            return;
        }
        if let Some(block) = self.render_back_process_block() {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&block);
        }
    }

    /// 组装单次 `<system-reminder>` 正文：本地时间与可选的会话 ID 提示（不含进程块）。
    fn date_and_runtime_lines(&self, now: DateTime<Local>, session_id: Option<&str>) -> String {
        let mut lines = vec![format_current_date_line(now)];
        if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
            lines.push(String::new());
            lines.push(format_session_id_line(sid));
        }
        lines.join("\n")
    }
}

/// 生成 `<back_process>` 内的单条活体进程摘要：携带序号、命令、`kind`、`task_id`、PID、上限与日志路径。
#[cfg(feature = "tools")]
fn active_back_process_line(index: usize, t: &ActiveBackgroundTask) -> String {
    let pid_label = if cfg!(windows) {
        format!("WinPID={}", t.pid)
    } else {
        format!("pgid=-{}", t.pid)
    };
    let log_label = if t.log_path.is_empty() {
        "-"
    } else {
        t.log_path.as_str()
    };
    format!(
        "- command {index}: `{}`, status: running, kind: {}, stop_id: task_id={} / {pid_label}, hard_limit: {}s, log_path: {log_label}",
        t.command,
        t.kind.as_str(),
        t.task_id,
        t.hard_limit_secs,
    )
}

impl Default for StatusReminderHook {
    fn default() -> Self {
        Self::new()
    }
}

/// 将文本中的任意 `Current session ID: <old_id>` 替换为 `new_session_id`。
/// 保留前后结构与同行后续文本（例如 `<system-reminder>` 或补充日期说明）。
pub fn rewrite_session_id_in_text(text: &str, new_session_id: &str) -> String {
    if new_session_id.trim().is_empty() || !text.contains(SESSION_ID_PREFIX) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    let mut changed = false;
    while let Some(rel) = text[cursor..].find(SESSION_ID_PREFIX) {
        let match_start = cursor + rel;
        let id_start = match_start + SESSION_ID_PREFIX.len();
        let rest = &text[id_start..];
        let id_len = rest
            .find(|c: char| c.is_whitespace() || c == '<')
            .unwrap_or(rest.len());
        let existing_id = &rest[..id_len];
        out.push_str(&text[cursor..id_start]);
        if existing_id.is_empty() || existing_id == new_session_id {
            out.push_str(existing_id);
        } else {
            out.push_str(new_session_id);
            changed = true;
        }
        cursor = id_start + id_len;
    }
    if !changed {
        return text.to_string();
    }
    out.push_str(&text[cursor..]);
    out
}

/// 将文本中首条用户输入模板预留的 `{{current_date}}` / `{{current_session_id}}` 占位符
/// 原地渲染为当前真实日期时间与会话 ID，保留用户在 `<system-reminder>` 块空隙中加入的全部内容。
fn render_reminder_placeholders(text: &mut String, now: DateTime<Local>, session_id: Option<&str>) {
    if text.contains("{{current_date}}") {
        let formatted_date = format!(
            "{} ({}, {})",
            now.format("%Y-%m-%d %H:%M:%S"),
            now.format("%a"),
            now.format("%:z")
        );
        *text = text.replace("{{current_date}}", &formatted_date);
    }
    if text.contains("{{current_session_id}}") {
        if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
            *text = text.replace("{{current_session_id}}", sid);
        }
    }
}

/// 文本最后一个 `<system-reminder>...</system-reminder>` 块内是否已经包含 `Current date:`。
fn has_status_reminder_block(text: &str) -> bool {
    let Some(start) = text.rfind("<system-reminder>") else {
        return false;
    };
    let rest = &text[start..];
    let Some(end) = rest.find("</system-reminder>") else {
        return false;
    };
    rest[..end].contains("Current date:")
}

/// 将会话 ID 提示补注到既有用户提问（通常为受 `sacred_floor` 压缩保护的首轮提问）尾部。
/// 若已存在旧版 `Current session ID:` 标记，直接原地替换为新 ID 而非重复追加。
fn inject_session_id_into_existing_prompt(text: &mut String, session_id: &str) {
    if text.contains("{{current_session_id}}") {
        *text = text.replace("{{current_session_id}}", session_id);
        return;
    }
    if text.contains(SESSION_ID_PREFIX) {
        let replaced = rewrite_session_id_in_text(text, session_id);
        if replaced != *text {
            *text = replaced;
        }
    }
    let needle = format!("{SESSION_ID_PREFIX}{session_id}");
    if text.contains(&needle) {
        return;
    }
    let sid_line = format_session_id_line(session_id);
    if let Some(marker_start) = text.rfind("<system-reminder>") {
        let rest = &text[marker_start..];
        if rest.contains("</system-reminder>") {
            if let Some(date_rel) = rest.find("Current date:") {
                let date_abs = marker_start + date_rel;
                if let Some(rel_nl) = text[date_abs..].find('\n') {
                    let line_end = date_abs + rel_nl;
                    if text[line_end..].contains("</system-reminder>") {
                        text.insert_str(line_end, &format!("\n\n{sid_line}"));
                        return;
                    }
                }
            }
        }
    }
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(&crate::reminder::system_reminder(&sid_line));
}

#[async_trait]
impl LifecycleHooks for StatusReminderHook {
    async fn session_start(&self, convo: &mut Conversation, _resumed: bool) {
        self.reconcile_session_ids(convo);
    }

    async fn turn_start(&self, convo: &mut Conversation) {
        // 仅当最后一条是真实非合成用户提问时才追加日期与 `<back_process>`；
        // 纯 `<system-event>` 中断唤醒严禁回溯篡改更早的用户消息。
        if !convo
            .messages
            .last()
            .is_some_and(|m| m.role == Role::User && !m.synthetic)
        {
            return;
        }
        let now = Local::now();
        let effective_sid = self.effective_session_id();
        self.reconcile_session_ids(convo);
        let first_real_idx = convo
            .messages
            .iter()
            .position(|m| m.role == Role::User && !m.synthetic);
        let last_real_idx = convo
            .messages
            .iter()
            .rposition(|m| m.role == Role::User && !m.synthetic);
        let (Some(first_idx), Some(last_idx)) = (first_real_idx, last_real_idx) else {
            return;
        };

        // 首条用户输入模板如果保留了定制后的 <system-reminder>，先原地渲染日期与会话 ID，
        // 避免后续重复注入或把字面占位符直接发给模型。
        if convo.messages[last_idx].text.contains("{{current_date}}")
            || convo.messages[last_idx]
                .text
                .contains("{{current_session_id}}")
        {
            render_reminder_placeholders(
                &mut convo.messages[last_idx].text,
                now,
                effective_sid.as_deref(),
            );
        }

        let pending_session_id = self.pending_session_id_for_turn(convo);
        // 旧会话（首轮提问与当前提问不是同一条）统一补注到受 `sacred_floor` 保护的首轮提问尾部，
        // 避免落到后续轮次后在上下文压缩时被摘要裁掉。
        let session_id_for_query = if first_idx < last_idx {
            if let Some(sid) = pending_session_id.as_deref() {
                inject_session_id_into_existing_prompt(&mut convo.messages[first_idx].text, sid);
            }
            None
        } else {
            pending_session_id
        };

        let query = &mut convo.messages[last_idx];
        if has_status_reminder_block(&query.text) {
            if let Some(sid) = session_id_for_query.as_deref() {
                inject_session_id_into_existing_prompt(&mut query.text, sid);
            }
        } else {
            query.text.push_str("\n\n");
            query
                .text
                .push_str(&self.render_turn_start(now, session_id_for_query.as_deref()));
        }
        // 统一出口追加实时 `<back_process>` 活体快照，绝不因 `has_status_reminder_block` 早退遗漏。
        #[cfg(feature = "tools")]
        self.append_back_process_tail(&mut query.text);
    }

    async fn after_steered_pushed(&self, convo: &mut Conversation) {
        let now = Local::now();
        let Some(last_steer) = convo
            .messages
            .last_mut()
            .filter(|m| m.role == Role::User && !m.synthetic && m.is_steer)
        else {
            return;
        };
        if !has_status_reminder_block(&last_steer.text) {
            if !last_steer.text.is_empty() {
                last_steer.text.push_str("\n\n");
            }
            last_steer.text.push_str(&self.render_turn_start(now, None));
        }
        #[cfg(feature = "tools")]
        self.append_back_process_tail(&mut last_steer.text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use jeikcode_kernel::message::Message;

    fn ctx(round: u32, window: u32, used: u32) -> TurnCtx {
        TurnCtx {
            round,
            max_rounds: Some(50),
            context_window: window,
            used_tokens: used,
            ..Default::default()
        }
    }

    #[test]
    fn render_has_date_context_and_round_wrapped() {
        let dt = Local
            .with_ymd_and_hms(2026, 6, 15, 17, 34, 0)
            .single()
            .unwrap();
        let s = StatusReminderHook::render(dt, &ctx(3, 128_000, 40_000));
        assert!(
            s.starts_with("<system-reminder>") && s.ends_with("</system-reminder>"),
            "must be wrapped so the model knows it's injected: {s}"
        );
        assert!(
            s.contains(&format!(
                "Current date: 2026-06-15 17:34:00 (Mon, {})",
                dt.format("%:z")
            )),
            "{s}"
        );
        // NO context-usage gauge is pushed to the model, even when the window IS known —
        // pressure is handled silently by auto-compaction (matches codex/opencode).
        assert!(
            !s.contains("Context window"),
            "must not push a context-usage gauge: {s}"
        );
        assert!(!s.contains('%'), "must not push any usage percentage: {s}");
        // Round counter shows the CURRENT round only — the `of N (max)` ceiling
        // is deliberately NOT surfaced (countdown pressures weak models into
        // false completions; see render()).
        assert!(s.contains("Turn round: 3"), "round counter: {s}");
        assert!(!s.contains("(max)"), "no countdown ceiling: {s}");
        assert!(!s.contains("of 50"), "no `of N` countdown framing: {s}");
    }

    #[test]
    fn render_never_injects_context_usage_even_at_high_pressure() {
        // The window is known AND nearly full — the exact case the old code injected a scary
        // "Context window: … (95%)". It must NOT be surfaced to the model: pressure is handled
        // silently by auto-compaction, and pushing the gauge made weak models false-complete or
        // nag the user to compact. Only date + round remain.
        let dt = Local
            .with_ymd_and_hms(2026, 6, 15, 9, 0, 0)
            .single()
            .unwrap();
        let s = StatusReminderHook::render(dt, &ctx(2, 128_000, 121_600));
        assert!(
            !s.contains("Context window"),
            "no context-usage gauge pushed to the model: {s}"
        );
        assert!(
            !s.contains('%'),
            "no usage percentage pushed to the model: {s}"
        );
        assert!(s.contains("Current date"), "date is still carried: {s}");
        assert!(s.contains("Turn round: 2"), "{s}");
        assert!(!s.contains("(max)"), "no countdown ceiling: {s}");
    }

    #[test]
    #[cfg(feature = "tools")]
    fn active_task_line_carries_task_id_kind_pid_and_stop_recipe() {
        let line = active_back_process_line(
            1,
            &crate::tools::bash_runtime::ActiveBackgroundTask {
                task_id: "bg-task-42".into(),
                kind: jeikcode_kernel::tool::TaskKind::DetachedService,
                pid: 4242,
                command: "python -m http.server 8899".into(),
                uptime_secs: 933,
                log_path: "/tmp/bg-42.log".into(),
                hard_limit_secs: 3600,
                started_at_ms: 1_700_000_000_000,
                pty: false,
                input_owner: None,
                owner_epoch: 0,
            },
        );
        assert!(line.contains("task_id=bg-task-42"), "{line}");
        assert!(line.contains("kind: detached_service"), "{line}");
        assert!(line.contains("=4242") || line.contains("=-4242"), "{line}");
        assert!(line.contains("hard_limit: 3600s"), "{line}");
        assert!(line.contains("log_path: /tmp/bg-42.log"), "{line}");
    }

    #[tokio::test]
    async fn turn_start_appends_date_to_query_bottom() {
        let hook = StatusReminderHook::new();
        let mut convo = Conversation::default();
        convo.messages = vec![Message::system("s"), Message::user("hi")];
        hook.turn_start(&mut convo).await;
        assert_eq!(convo.messages.len(), 2);
        assert!(!convo.messages[1].synthetic);
        assert!(
            convo.messages[1]
                .text
                .starts_with("hi\n\n<system-reminder>")
                && convo.messages[1].text.contains("Current date"),
            "date reminder is appended inside the real query block: {:?}",
            convo.messages[1].text
        );
        assert!(!convo.messages[1].text.contains("Turn round"));
        let before = convo.messages.clone();
        hook.turn_start(&mut convo).await;
        assert_eq!(
            convo.messages, before,
            "second turn_start on the same query is idempotent"
        );
    }

    #[test]
    #[cfg(feature = "tools")]
    fn reminder_state_is_runtime_scoped_for_active_tasks() {
        use crate::tools::bash_runtime::{
            new_log_rev_channel, new_terminal_channel, LiveBash, LiveTaskPhase,
        };
        use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8};

        let a = Arc::new(BashRuntimeState::new());
        let b = Arc::new(BashRuntimeState::new());
        let live_a = Arc::new(LiveBash {
            task_id: "job_scope_a".into(),
            pid: 1001,
            session_id: "s-a".into(),
            command: "cargo test --workspace".into(),
            phase: std::sync::Mutex::new(LiveTaskPhase::ForegroundInitial),
            log_path: std::sync::RwLock::new(None),
            total_lines_emitted: AtomicU64::new(0),
            last_reported_line: AtomicU64::new(0),
            hard_limit_secs: 3600,
            started_at_ms: 1_700_000_000_000,
            stop_origin: AtomicU8::new(0),
            timed_out: AtomicBool::new(false),
            started_at: std::time::Instant::now(),
            kill: tokio_util::sync::CancellationToken::new(),
            early_promote: tokio_util::sync::CancellationToken::new(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            ring_buffer: Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new())),
            terminal_tx: new_terminal_channel(),
            log_rev_tx: new_log_rev_channel(),
            stdout_log_pending: std::sync::Mutex::new(String::new()),
            stderr_log_pending: std::sync::Mutex::new(String::new()),
        });
        live_a.promote_to_background(
            jeikcode_kernel::tool::TaskKind::PromotedForeground,
            "/tmp/s-a.log",
        );
        a.register_live_bash(live_a);

        let hook_a = StatusReminderHook::with_runtime_state(a);
        let hook_b = StatusReminderHook::with_runtime_state(b);
        let dt = Local
            .with_ymd_and_hms(2026, 6, 15, 9, 0, 0)
            .single()
            .unwrap();

        let a_text = hook_a.render_with_runtime(dt, &ctx(2, 128_000, 1_000));
        let b_text = hook_b.render_with_runtime(dt, &ctx(2, 128_000, 1_000));
        assert!(a_text.contains("<back_process>"), "{a_text}");
        assert!(a_text.contains("promoted_foreground"), "{a_text}");
        assert!(!b_text.contains("<back_process>"), "{b_text}");
    }

    #[tokio::test]
    #[cfg(feature = "tools")]
    async fn turn_start_appends_back_process_even_with_existing_date_and_skips_synthetic_wakeup() {
        use crate::tools::bash_runtime::{
            new_log_rev_channel, new_terminal_channel, LiveBash, LiveTaskPhase,
        };
        use jeikcode_kernel::task_coordinator::{SystemEventKind, SystemEventMeta};
        use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8};

        let rt = Arc::new(BashRuntimeState::new());
        let live = Arc::new(LiveBash {
            task_id: "job_bp_1".into(),
            pid: 8811,
            session_id: "s-bp".into(),
            command: "cargo test".into(),
            phase: std::sync::Mutex::new(LiveTaskPhase::Background(
                jeikcode_kernel::tool::TaskKind::PromotedForeground,
            )),
            log_path: std::sync::RwLock::new(Some("/tmp/s-bp.log".into())),
            total_lines_emitted: AtomicU64::new(0),
            last_reported_line: AtomicU64::new(0),
            hard_limit_secs: 3600,
            started_at_ms: 1_700_000_000_000,
            stop_origin: AtomicU8::new(0),
            timed_out: AtomicBool::new(false),
            started_at: std::time::Instant::now(),
            kill: tokio_util::sync::CancellationToken::new(),
            early_promote: tokio_util::sync::CancellationToken::new(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            ring_buffer: Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new())),
            terminal_tx: new_terminal_channel(),
            log_rev_tx: new_log_rev_channel(),
            stdout_log_pending: std::sync::Mutex::new(String::new()),
            stderr_log_pending: std::sync::Mutex::new(String::new()),
        });
        rt.register_live_bash(live);
        let hook = StatusReminderHook::with_runtime_state(rt);

        // 1. 已有 Current date 的提问仍应补尾 `<back_process>`
        let mut convo = Conversation::default();
        convo.messages = vec![Message::user(
            "check build\n\n<system-reminder>\nCurrent date: 2026-12-15 10:00:00 (Tue, +08:00)\n</system-reminder>",
        )];
        hook.turn_start(&mut convo).await;
        assert!(convo.messages[0].text.ends_with("</back_process>"));
        assert!(convo.messages[0].text.contains("task_id=job_bp_1"));

        // 2. 纯 `<system-event>` 唤醒不得被附带 `<system-reminder>` 或 `<back_process>`
        let mut wakeup_convo = Conversation::default();
        let prev_user = Message::user("earlier");
        let wakeup = Message::visible_system_event(
            "<system-event type=\"background_task_progress\">\nrunning\n</system-event>",
            SystemEventMeta {
                kind: SystemEventKind::ProgressPulse,
                tasks: vec![],
            },
            None,
        );
        wakeup_convo.messages = vec![prev_user.clone(), wakeup.clone()];
        hook.turn_start(&mut wakeup_convo).await;
        assert_eq!(wakeup_convo.messages[0].text, "earlier");
        assert_eq!(wakeup_convo.messages[1].text, wakeup.text);

        // 3. `after_steered_pushed` 只给末条真实 steer 附带 `<system-reminder>` + `<back_process>`
        let mut steer1 = Message::user("steer one");
        steer1.is_steer = true;
        steer1.display_text = Some("steer one".into());
        let mut steer2 = Message::user("steer two");
        steer2.is_steer = true;
        steer2.display_text = Some("steer two".into());
        let mut steer_convo = Conversation::default();
        steer_convo.messages = vec![wakeup, steer1, steer2];
        hook.after_steered_pushed(&mut steer_convo).await;
        assert!(!steer_convo.messages[1].text.contains("<back_process>"));
        assert!(steer_convo.messages[2].text.contains("<system-reminder>"));
        assert!(steer_convo.messages[2].text.ends_with("</back_process>"));
        assert_eq!(
            steer_convo.messages[2].display_text.as_deref(),
            Some("steer two")
        );
    }

    #[tokio::test]
    async fn turn_start_injects_session_id_once_below_date_and_skips_later_turns() {
        let hook = StatusReminderHook::new().with_session_id("sess-abc-123");
        let mut convo = Conversation::default();
        convo.messages = vec![Message::system("sys"), Message::user("第一轮提问")];
        hook.turn_start(&mut convo).await;

        let first = &convo.messages[1].text;
        assert!(first.starts_with("第一轮提问\n\n<system-reminder>\nCurrent date:"));
        assert!(
            first.contains("\n\nCurrent session ID: sess-abc-123 — "),
            "session-id must sit right below the date separated by a blank line: {first}"
        );
        assert_eq!(
            crate::session::user_text_for_display(std::path::Path::new(""), first),
            "第一轮提问",
            "display stripping must still hide the entire reminder block"
        );

        // 第二轮提问：后端上下文中已包含当前会话 ID，不再重复注入。
        convo
            .messages
            .push(Message::assistant("第一轮回答", Vec::new()));
        convo.messages.push(Message::user("第二轮提问"));
        hook.turn_start(&mut convo).await;

        let second = &convo.messages[3].text;
        assert!(second.starts_with("第二轮提问\n\n<system-reminder>\nCurrent date:"));
        assert!(
            !second.contains(SESSION_ID_PREFIX),
            "second turn must not repeat session-id injection: {second}"
        );
    }

    #[tokio::test]
    async fn turn_start_backfills_session_id_once_into_protected_first_user_turn() {
        let hook = StatusReminderHook::new().with_session_id("sess-legacy-999");
        let mut convo = Conversation::default();
        // 旧版本上下文里只有普通对话（哪怕聊到过 sessionid 字样），没有结构化注入标记。
        convo.messages = vec![
            Message::system("sys"),
            Message::user(
                "之前讨论过 sessionid 是啥\n\n<system-reminder>\nCurrent date: 2026-10-01 (Thu)\n</system-reminder>",
            ),
            Message::assistant("是会话标识", Vec::new()),
            Message::user("帮我查一下会话数据"),
        ];
        hook.turn_start(&mut convo).await;

        assert!(
            convo.messages[1].text.contains(
                "Current date: 2026-10-01 (Thu)\n\nCurrent session ID: sess-legacy-999 — "
            ),
            "first real user turn (inside sacred_floor) must receive one-time backfill below its date: {}",
            convo.messages[1].text
        );
        assert_eq!(
            convo.messages[1].text.matches("<system-reminder>").count(),
            1,
            "must reuse the existing <system-reminder> wrapper on the first turn"
        );
        assert!(
            !convo.messages[3].text.contains(SESSION_ID_PREFIX),
            "latest turn must not carry duplicate session-id when backfilled at the opening: {}",
            convo.messages[3].text
        );
        assert!(
            convo.sacred_floor() > 1
                && convo.messages[..convo.sacred_floor()]
                    .iter()
                    .any(|m| m.text.contains("Current session ID: sess-legacy-999 — ")),
            "session-id must sit inside sacred_floor so compaction never drops it"
        );

        // 之后的新轮次已检测到上述标记，首轮与新轮次均不再重复注入。
        let frozen_first = convo.messages[1].text.clone();
        convo.messages.push(Message::assistant("好的", Vec::new()));
        convo.messages.push(Message::user("继续聊"));
        hook.turn_start(&mut convo).await;
        assert_eq!(convo.messages[1].text, frozen_first);
        assert!(
            !convo.messages[5].text.contains(SESSION_ID_PREFIX),
            "subsequent turn after backfill must not inject again: {}",
            convo.messages[5].text
        );
    }

    #[tokio::test]
    async fn turn_start_backfills_ultra_old_first_turn_without_existing_reminder() {
        let hook = StatusReminderHook::new().with_session_id("sess-ancient-1");
        let mut convo = Conversation::default();
        convo.messages = vec![
            Message::user("很早以前的提问"),
            Message::assistant("早期回答", Vec::new()),
            Message::user("新提问"),
        ];
        hook.turn_start(&mut convo).await;

        assert!(
            convo.messages[0].text.starts_with(
                "很早以前的提问\n\n<system-reminder>\nCurrent session ID: sess-ancient-1 — "
            ),
            "first turn without prior reminder must get wrapped session-id tail: {}",
            convo.messages[0].text
        );
        assert_eq!(
            crate::session::user_text_for_display(
                std::path::Path::new(""),
                &convo.messages[0].text
            ),
            "很早以前的提问"
        );
        assert!(!convo.messages[2].text.contains(SESSION_ID_PREFIX));
    }

    #[tokio::test]
    #[cfg(feature = "tools")]
    async fn turn_start_picks_up_session_id_from_bound_bash_runtime() {
        let runtime = Arc::new(BashRuntimeState::new());
        runtime.bind_session("sess-from-bash-runtime");
        let hook = StatusReminderHook::with_runtime_state(runtime);
        let mut convo = Conversation::default();
        convo.messages = vec![Message::user("hello")];
        hook.turn_start(&mut convo).await;

        assert!(
            convo.messages[0]
                .text
                .contains("\n\nCurrent session ID: sess-from-bash-runtime — "),
            "bound bash_runtime session_id should be injected: {}",
            convo.messages[0].text
        );
    }

    #[tokio::test]
    async fn session_start_and_turn_start_replace_stale_session_id_in_place() {
        let hook = StatusReminderHook::new().with_session_id("sess-dest-222");
        let mut convo = Conversation::default();
        convo.messages = vec![
            Message::system("<environment>\n</environment>"),
            Message::user(
                "原始首轮提问\n\n<system-reminder>\nCurrent session ID: sess-old-111 — Use this ONLY when needed.\n</system-reminder>",
            ),
            Message::assistant("ok", Vec::new()),
            Message::user("迁移后继续"),
        ];

        hook.session_start(&mut convo, true).await;
        assert!(!convo.messages[1].text.contains("sess-old-111"));
        assert!(convo.messages[1]
            .text
            .contains("Current session ID: sess-dest-222 — Use this ONLY when needed."));
        assert_eq!(
            convo.messages[1].text.matches(SESSION_ID_PREFIX).count(),
            1,
            "must replace in place instead of duplicating session id marker"
        );

        hook.turn_start(&mut convo).await;
        assert!(!convo.messages[1].text.contains("sess-old-111"));
        assert!(!convo.messages[3].text.contains(SESSION_ID_PREFIX));

        // 测试同一条含日期与旧 ID 的首轮提示直接触发 turn_start 也能原地替换而不重复追加。
        let hook2 = StatusReminderHook::new().with_session_id("sess-dest-333");
        let mut convo2 = Conversation::default();
        convo2.messages = vec![Message::user(
            "单轮\n\n<system-reminder>\nCurrent session ID: sess-old-000\n\nCurrent date: 2026-12-05\n</system-reminder>",
        )];
        hook2.turn_start(&mut convo2).await;
        assert!(!convo2.messages[0].text.contains("sess-old-000"));
        assert!(convo2.messages[0]
            .text
            .contains("Current session ID: sess-dest-333"));
        assert_eq!(
            convo2.messages[0].text.matches(SESSION_ID_PREFIX).count(),
            1
        );
    }

    #[tokio::test]
    async fn turn_start_renders_customized_first_user_query_reminder_in_place() {
        let hook = StatusReminderHook::new().with_session_id("sess-custom-999");
        let mut convo = Conversation::default();
        convo.messages = vec![Message::user(concat!(
            "你好\n\n",
            "<system-reminder>\n",
            "前置说明\n",
            "Current date: {{current_date}}\n\n",
            "中间补充\n",
            "Current session ID: {{current_session_id}} — Use this ONLY when needed.\n",
            "尾注\n",
            "</system-reminder>"
        ))];

        hook.turn_start(&mut convo).await;
        let out = &convo.messages[0].text;
        assert!(!out.contains("{{current_date}}"));
        assert!(!out.contains("{{current_session_id}}"));
        assert!(out.contains("前置说明"));
        assert!(out.contains("中间补充"));
        assert!(out.contains("尾注"));
        assert!(out.contains("Current session ID: sess-custom-999 — Use this ONLY when needed."));
        assert_eq!(out.matches("<system-reminder>").count(), 1);
    }
}
