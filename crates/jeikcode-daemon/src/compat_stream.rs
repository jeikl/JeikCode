//! Streaming projectors for OpenAI Chat Completions / Responses / Anthropic Messages.
//!
//! Parallel-safe tool events (stable call `id`) + structured `task` subagent progress.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::ChatEvent;

use super::{now_unix, WireFormat};

/// How a stripped `artifact_*` event should be written back into the content stream.
///
/// The daemon `ArtifactDetector` peels fenced code (and standalone HTML/SVG) out of
/// `TextDelta` so the WebUI can render them as widgets. OpenAI/Anthropic clients
/// never see those events, so the projector must restore markdown fences or the
/// code simply vanishes from `choices[0].delta.content`.
#[derive(Debug, Clone)]
pub(super) enum ArtifactEmit {
    /// ```` ```lang ```` … ```` ``` ```` with specific fence length.
    Fence(usize),
    /// Raw HTML/SVG captured from tags — body already includes the markup.
    Raw,
    /// `create_file` HTML/SVG preview — not model text; skip.
    Skip,
}

/// Restore markdown (or raw markup) for one artifact event.
///
/// `file-*` ids are tool-created previews and must not be injected as assistant
/// text. Every fenced language (`json`, `kjson`, `md`, `markdown`, `mermaid`,
/// …) is written back as ```` ```lang ```` so mixed last-turn content is not
/// dropped. Fence artifacts re-emit the opening/closing ticks the detector ate.
pub(super) fn apply_artifact_event(
    event: &ChatEvent,
    open: &mut HashMap<String, ArtifactEmit>,
) -> Option<String> {
    match event {
        ChatEvent::ArtifactStart {
            id,
            language,
            fence_len,
            ..
        } => {
            if id.starts_with("file-") {
                open.insert(id.clone(), ArtifactEmit::Skip);
                return None;
            }
            if language.is_some() {
                let flen = (*fence_len).max(3);
                open.insert(id.clone(), ArtifactEmit::Fence(flen));
                let marker = "`".repeat(flen);
                let lang = language.as_deref().unwrap_or("").trim();
                if lang.is_empty() {
                    Some(format!("{marker}\n"))
                } else {
                    Some(format!("{marker}{lang}\n"))
                }
            } else {
                open.insert(id.clone(), ArtifactEmit::Raw);
                None
            }
        }
        ChatEvent::ArtifactContent { id, content } => match open.get(id) {
            Some(ArtifactEmit::Skip) => None,
            Some(_) | None => Some(content.clone()),
        },
        ChatEvent::ArtifactEnd { id } => match open.remove(id) {
            Some(ArtifactEmit::Fence(flen)) => {
                let marker = "`".repeat(flen);
                Some(format!("{marker}\n"))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Close any fence still open when the turn ends so the last message stays
/// valid markdown even if the model omitted the closing ticks.
pub(super) fn close_open_artifact_fences(open: &mut HashMap<String, ArtifactEmit>) -> String {
    let mut out = String::new();
    let ids: Vec<String> = open.keys().cloned().collect();
    for id in ids {
        if let Some(ArtifactEmit::Fence(flen)) = open.remove(&id) {
            let marker = "`".repeat(flen);
            out.push_str(&format!("{marker}\n"));
        }
    }
    out
}

pub(super) struct SseChunk {
    pub event: Option<String>,
    pub data: String,
}

/// 面向外部 AI 调用方的英文引导文案：避免客户端遇到空白/非重试类错误时盲目重试。
pub(super) const COMPAT_ERROR_GUIDANCE: &str = "Please decide your next step faithfully based on the error message above. If you encounter non-retryable errors such as rate limits, usage/quota caps, or authentication/permission failures, do not retry blindly—report the exact reason to the user promptly.";

fn error_separator(prior: &str) -> &'static str {
    if prior.trim().is_empty() || prior.ends_with("\n\n") {
        ""
    } else if prior.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    }
}

fn normalized_raw_error(raw_error: &str) -> &str {
    let trimmed = raw_error.trim();
    if trimmed.is_empty() {
        "An unknown error occurred."
    } else {
        trimmed
    }
}

/// 拼装完整响应文本（已有正文 + 原始报错信息 + `\n\n` + 英文引导文案）。
pub(super) fn format_compat_error_response(prior: &str, raw_error: &str) -> String {
    let err = normalized_raw_error(raw_error);
    let body = format!("{err}\n\n{COMPAT_ERROR_GUIDANCE}");
    if prior.trim().is_empty() {
        body
    } else {
        let sep = error_separator(prior);
        format!("{prior}{sep}{body}")
    }
}

/// 拼装流式追加增量（仅在已有正文之后补充报错块与英文引导文案，确保拼接结果与非流式一致）。
pub(super) fn format_compat_error_delta(prior: &str, raw_error: &str) -> String {
    let err = normalized_raw_error(raw_error);
    let body = format!("{err}\n\n{COMPAT_ERROR_GUIDANCE}");
    if prior.trim().is_empty() {
        body
    } else {
        let sep = error_separator(prior);
        format!("{sep}{body}")
    }
}

fn format_rate_limit_error(
    reset_at_display: &str,
    reset_label: &str,
    secs_until_reset: Option<u64>,
    server_message: Option<&str>,
) -> String {
    let reset = reset_at_display.trim();
    let label = reset_label.trim();
    if let Some(msg) = server_message.map(str::trim).filter(|s| !s.is_empty()) {
        if !reset.is_empty() && !msg.contains(reset) {
            return format!("{msg}\nRate limit resets at: {reset}");
        }
        return msg.to_string();
    }
    if !reset.is_empty() && !label.is_empty() {
        format!("HTTP 429 rate limit exceeded ({label}): resets at {reset}.")
    } else if !reset.is_empty() {
        format!("HTTP 429 rate limit exceeded: resets at {reset}.")
    } else if let Some(secs) = secs_until_reset {
        format!("HTTP 429 rate limit exceeded: retry after {secs}s.")
    } else {
        "HTTP 429 rate limit exceeded or usage quota exhausted.".to_string()
    }
}

/// 统一收集兼容端点在单回合内遇到的终态错误、限流暂停与异常收尾原因，
/// 供流式投影（`CompatProjector`）与非流式聚合（`collect_compat_response`）共用。
#[derive(Default, Debug, Clone)]
pub(super) struct CompatErrorTracker {
    recorded_error: Option<String>,
    last_terminal_notice: Option<String>,
    last_warning: Option<String>,
}

impl CompatErrorTracker {
    pub(super) fn observe(&mut self, event: &ChatEvent) {
        use jeikcode_kernel::event::{NoticeKind, NoticeSeverity, NoticeStatus};

        match event {
            ChatEvent::Error { message, .. } => {
                self.recorded_error = Some(normalized_raw_error(message).to_string());
            }
            ChatEvent::RateLimited {
                reset_at_display,
                reset_label,
                secs_until_reset,
                auto_resuming,
                server_message,
                ..
            } => {
                // 自动退避等待中的限流不视为终态报错；只有内核决定暂停停轮时才记录。
                if !*auto_resuming {
                    self.recorded_error = Some(format_rate_limit_error(
                        reset_at_display,
                        reset_label,
                        *secs_until_reset,
                        server_message.as_deref(),
                    ));
                }
            }
            ChatEvent::SystemNotice {
                event_id,
                kind,
                severity,
                status,
                text,
                ..
            } => {
                if *status != NoticeStatus::Settled {
                    return;
                }
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return;
                }
                if *severity == NoticeSeverity::Error {
                    self.recorded_error = Some(trimmed.to_string());
                } else if *kind == NoticeKind::RateLimit {
                    // 优先保留 `ChatEvent::RateLimited` 中的原始服务报错，这里仅作兜底。
                    self.recorded_error
                        .get_or_insert_with(|| trimmed.to_string());
                } else if event_id.starts_with("err-") || event_id.starts_with("warn-max-rounds:") {
                    self.last_terminal_notice = Some(trimmed.to_string());
                }
            }
            ChatEvent::Warning { message, .. } => {
                let trimmed = message.trim();
                if !trimmed.is_empty() {
                    self.last_warning = Some(trimmed.to_string());
                }
            }
            ChatEvent::Done { message, .. } => {
                if let Some(m) = message.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    // 若前面已记录限流的原始 `server_message`，保留原始报文；否则采纳 `Done.message`。
                    self.recorded_error.get_or_insert_with(|| m.to_string());
                }
            }
            _ => {}
        }
    }

    pub(super) fn take_recorded_error(&mut self) -> Option<String> {
        self.recorded_error.take()
    }

    pub(super) fn resolve_on_done(
        &mut self,
        stop_reason: Option<&str>,
        has_answer_text: bool,
    ) -> Option<String> {
        if let Some(err) = self.recorded_error.take() {
            return Some(err);
        }
        let reason = stop_reason.map(str::trim).unwrap_or("");
        match reason {
            "" | "stopped" | "cancelled" => None,
            "max_rounds" => {
                if has_answer_text {
                    None
                } else {
                    Some(
                        self.last_terminal_notice
                            .take()
                            .or_else(|| self.last_warning.take())
                            .unwrap_or_else(|| {
                                "Turn stopped: maximum round limit reached before producing a response."
                                    .to_string()
                            }),
                    )
                }
            }
            "rate_limited" => Some(
                self.last_terminal_notice
                    .take()
                    .or_else(|| self.last_warning.take())
                    .unwrap_or_else(|| {
                        "HTTP 429 rate limit exceeded or usage quota exhausted.".to_string()
                    }),
            ),
            other => Some(
                self.last_terminal_notice
                    .take()
                    .or_else(|| self.last_warning.take())
                    .unwrap_or_else(|| format!("Turn terminated abnormally (reason: {other}).")),
            ),
        }
    }
}

/// Parsed `task` subagent progress line (from `SUBAGENT_ACTIVITY_MARKER` / `\u{1e}`).
#[derive(Debug, Clone)]
struct SubtaskProgressPatch {
    subtask_id: String,
    state: &'static str,
    label: String,
    model: Option<String>,
    message: String,
    description: Option<String>,
    tokens: Option<u64>,
}

fn parse_subtask_progress(raw: &str) -> Option<SubtaskProgressPatch> {
    let chunk = raw
        .strip_prefix(jeikcode_capabilities::tools::task::SUBAGENT_ACTIVITY_MARKER)
        .unwrap_or(raw)
        .trim();
    if chunk.is_empty() {
        return None;
    }
    let parts: Vec<&str> = chunk.split(" \u{b7} ").collect();
    if parts.is_empty() {
        return None;
    }
    let head = parts[0];

    // ○ queued · explore#1 · model · desc
    if head == "\u{25cb} queued" || head.ends_with(" queued") {
        let label = parts.get(1).unwrap_or(&"").to_string();
        if label.is_empty() {
            return None;
        }
        return Some(SubtaskProgressPatch {
            subtask_id: label.clone(),
            state: "queued",
            label: label.clone(),
            model: parts.get(2).map(|s| (*s).to_string()),
            message: chunk.to_string(),
            description: parts.get(3).map(|s| (*s).to_string()),
            tokens: None,
        });
    }
    // ↻ explore#1 · model · desc
    if let Some(label) = head.strip_prefix("\u{21bb} ") {
        return Some(SubtaskProgressPatch {
            subtask_id: label.to_string(),
            state: "running",
            label: label.to_string(),
            model: parts.get(1).map(|s| (*s).to_string()),
            message: chunk.to_string(),
            description: parts.get(2).map(|s| (*s).to_string()),
            tokens: None,
        });
    }
    // ✓ done · explore#1 · model · desc  (head may be "✓ done" after split)
    if head.starts_with("\u{2713} done") || head == "\u{2713} done" {
        let label = parts
            .get(1)
            .map(|s| (*s).to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "subtask".into());
        return Some(SubtaskProgressPatch {
            subtask_id: label.clone(),
            state: "completed",
            label: label.clone(),
            model: parts.get(2).map(|s| (*s).to_string()),
            message: chunk.to_string(),
            description: parts.get(3).map(|s| (*s).to_string()),
            tokens: None,
        });
    }
    // ✗ failed (…) · explore#1
    if head.starts_with("\u{2717}") {
        let label = parts
            .get(1)
            .map(|s| (*s).to_string())
            .unwrap_or_else(|| "subtask".into());
        return Some(SubtaskProgressPatch {
            subtask_id: label.clone(),
            state: "failed",
            label,
            model: parts.get(2).map(|s| (*s).to_string()),
            message: chunk.to_string(),
            description: None,
            tokens: None,
        });
    }
    // explore#1 · activity · tokens=N
    if head.contains('#')
        && (head.starts_with("explore")
            || head.starts_with("worker")
            || head.contains("explore#")
            || head.contains("worker#"))
    {
        let tokens = parts.iter().find_map(|p| {
            p.strip_prefix("tokens=")
                .and_then(|n| n.parse::<u64>().ok())
        });
        let activity = parts.get(1).map(|s| (*s).to_string());
        return Some(SubtaskProgressPatch {
            subtask_id: head.to_string(),
            state: "running",
            label: head.to_string(),
            model: None,
            message: activity.unwrap_or_else(|| chunk.to_string()),
            description: None,
            tokens,
        });
    }
    None
}

fn initial_children_from_task_args(arguments: &str) -> Vec<Value> {
    let repaired = jeikcode_capabilities::tools::repair::repair_tool_args("task", arguments);
    let Ok(value) = serde_json::from_str::<Value>(&repaired) else {
        return Vec::new();
    };
    let Some(tasks) = value.get("tasks").and_then(|t| t.as_array()) else {
        return Vec::new();
    };
    tasks
        .iter()
        .enumerate()
        .map(|(index, task)| {
            let kind = task
                .get("subagent_type")
                .and_then(|v| v.as_str())
                .unwrap_or("explore");
            let description = task
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let id = format!("{kind}#{}", index + 1);
            json!({
                "id": id,
                "state": "queued",
                "label": id,
                "description": description,
            })
        })
        .collect()
}

fn progress_to_json(p: &SubtaskProgressPatch) -> Value {
    let mut v = json!({
        "subtask_id": p.subtask_id,
        "state": p.state,
        "label": p.label,
        "message": p.message,
    });
    if let Some(m) = &p.model {
        v["model"] = json!(m);
    }
    if let Some(d) = &p.description {
        v["description"] = json!(d);
    }
    if let Some(t) = p.tokens {
        v["tokens"] = json!(t);
    }
    v
}

pub(super) struct CompatProjector {
    format: WireFormat,
    id: String,
    model: String,
    created: u64,
    started: bool,
    next_block: usize,
    text_block: Option<usize>,
    thinking_block: Option<usize>,
    tool_blocks: std::collections::HashMap<String, usize>,
    tool_call_index: std::collections::HashMap<String, usize>,
    next_tool_index: usize,
    tool_names: std::collections::HashMap<String, String>,
    fc_item_ids: std::collections::HashMap<String, String>,
    response_id: String,
    session_key: Option<String>,
    /// Last emitted OpenAI `reasoning_content` did not end with `\n`.
    /// Used so tool/subagent timeline lines don't glue onto model thinking.
    reasoning_needs_nl: bool,
    /// Stable order of subagent rows in the live panel.
    subagent_order: Vec<String>,
    /// Latest short status text per subagent label (without `子代理 ` prefix).
    subagent_status: std::collections::HashMap<String, String>,
    /// How many terminal rows the last panel paint occupied (for ANSI cursor-up).
    subagent_panel_rows: usize,
    /// Open artifact ids → how to restore them as content.
    artifact_open: HashMap<String, ArtifactEmit>,
    /// Answer segments (split by tool calls). The last non-empty segment is the
    /// user-facing message and must keep markdown / fences / kjson intact.
    sealed_answers: Vec<String>,
    last_answer: String,
    /// 回合终态错误与限流追踪器，以及终态帧是否已输出标记。
    error_tracker: CompatErrorTracker,
    terminal_emitted: bool,
}

impl CompatProjector {
    pub(super) fn openai_chat(
        id: String,
        model: String,
        created: u64,
        session_key: Option<String>,
    ) -> Self {
        Self::new(WireFormat::OpenAiChat, id, model, created, session_key)
    }

    pub(super) fn openai_responses(
        id: String,
        model: String,
        created: u64,
        session_key: Option<String>,
    ) -> Self {
        Self::new(WireFormat::OpenAiResponses, id, model, created, session_key)
    }

    pub(super) fn anthropic(id: String, model: String, session_key: Option<String>) -> Self {
        Self::new(WireFormat::Anthropic, id, model, now_unix(), session_key)
    }

    fn new(
        format: WireFormat,
        id: String,
        model: String,
        created: u64,
        session_key: Option<String>,
    ) -> Self {
        Self {
            format,
            id: id.clone(),
            model,
            created,
            started: false,
            next_block: 0,
            text_block: None,
            thinking_block: None,
            tool_blocks: Default::default(),
            tool_call_index: Default::default(),
            next_tool_index: 0,
            tool_names: Default::default(),
            fc_item_ids: Default::default(),
            response_id: id,
            session_key,
            reasoning_needs_nl: false,
            subagent_order: Vec::new(),
            subagent_status: Default::default(),
            subagent_panel_rows: 0,
            artifact_open: HashMap::new(),
            sealed_answers: Vec::new(),
            last_answer: String::new(),
            error_tracker: CompatErrorTracker::default(),
            terminal_emitted: false,
        }
    }

    fn flush_open_artifact_markdown(&mut self) -> Option<String> {
        let text = close_open_artifact_fences(&mut self.artifact_open);
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    fn note_answer_text(&mut self, text: &str) {
        self.last_answer.push_str(text);
    }

    fn seal_answer_segment(&mut self) {
        if !self.last_answer.trim().is_empty() {
            self.sealed_answers
                .push(std::mem::take(&mut self.last_answer));
        } else {
            self.last_answer.clear();
        }
    }

    pub(super) fn final_answer(&self) -> String {
        if !self.last_answer.trim().is_empty() {
            self.last_answer.clone()
        } else {
            self.sealed_answers
                .iter()
                .rev()
                .find(|s| !s.trim().is_empty())
                .cloned()
                .unwrap_or_default()
        }
    }

    fn note_reasoning_tail(&mut self, text: &str) {
        self.reasoning_needs_nl = !text.is_empty() && !text.ends_with('\n');
    }

    /// Emit a standalone progress line into `reasoning_content`.
    ///
    /// Always uses a **leading** `\n` so lines stay separated even when the client
    /// trims trailing newlines from each SSE delta (common in OpenAI-style UIs).
    fn openai_progress_chunk(&mut self, line: &str) -> SseChunk {
        // Tool start/done close the subagent panel (leave final rows on screen).
        self.subagent_panel_rows = 0;
        let body = line.trim_matches(|c| c == '\n' || c == '\r');
        let text = if self.reasoning_needs_nl {
            format!("\n\n{body}\n")
        } else {
            format!("\n{body}\n")
        };
        self.reasoning_needs_nl = false;
        self.openai_chunk(json!({ "reasoning_content": text }), None)
    }

    /// True when `detail` looks like streamed answer/tree dump, not a short action.
    fn is_content_dump(detail: &str) -> bool {
        let t = detail.trim();
        if t.is_empty() {
            return false;
        }
        if t.contains('\n') || t.chars().count() > 72 {
            return true;
        }
        let first = t.chars().next().unwrap_or(' ');
        matches!(first, '#' | '├' | '│' | '└' | '`' | '*' | '-' | '—')
            || t.starts_with("##")
            || t.starts_with("```")
            || t.contains("目录树")
            || t.starts_with("import ")
            || t.starts_with("for ")
            || t.starts_with("time.sleep")
    }

    /// Short action-oriented status only (never dump file trees / long prose).
    fn subagent_status_text(state: &str, detail: &str) -> String {
        let d = detail.trim();
        let useful = !d.is_empty() && !Self::is_content_dump(d);
        let one = if useful {
            d.split_whitespace().collect::<Vec<_>>().join(" ")
        } else {
            String::new()
        };
        // Prefer verb phrases; drop pure content dumps → generic state.
        let raw = match state {
            "queued" => {
                if one.is_empty() {
                    "排队中".into()
                } else {
                    format!("排队中 · {one}")
                }
            }
            "running" => {
                if one.is_empty() {
                    "运行中".into()
                } else if one.starts_with("正在")
                    || one.starts_with("准备")
                    || one.starts_with("已完成")
                    || one.contains("执行")
                    || one.contains("分析")
                {
                    one
                } else {
                    // e.g. partial answer text — keep generic
                    "运行中".into()
                }
            }
            "completed" => "完成".into(),
            "failed" => {
                if one.is_empty() {
                    "失败".into()
                } else {
                    format!("失败 · {one}")
                }
            }
            other => {
                if one.is_empty() {
                    other.to_string()
                } else {
                    one
                }
            }
        };
        const MAX: usize = 48;
        if raw.chars().count() > MAX {
            let mut s: String = raw.chars().take(MAX).collect();
            s.push('…');
            s
        } else {
            raw
        }
    }

    /// Paint the full subagent panel (one row each) with ANSI cursor-up redraw.
    ///
    /// Multi-subagent concurrent updates cannot use a single `\r` (they stomp each
    /// other). Instead we keep N fixed rows and rewrite the whole block in place:
    ///
    /// ```text
    /// 子代理 explore#1: 正在执行 read
    /// 子代理 worker#2:  正在执行 bash find …
    /// 子代理 worker#3:  完成
    /// ```
    fn openai_subagent_panel_chunk(
        &mut self,
        label: &str,
        state: &str,
        detail: &str,
    ) -> Option<SseChunk> {
        let status = Self::subagent_status_text(state, detail);
        // Content-dump ticks while running: keep previous status (or "运行中").
        let status = if Self::is_content_dump(detail) && state == "running" {
            self.subagent_status
                .get(label)
                .cloned()
                .unwrap_or_else(|| "运行中".into())
        } else {
            status
        };
        if self.subagent_status.get(label).map(String::as_str) == Some(status.as_str()) {
            return None;
        }
        if !self.subagent_order.iter().any(|x| x == label) {
            self.subagent_order.push(label.to_string());
        }
        self.subagent_status.insert(label.to_string(), status);

        let mut body = String::new();
        if self.subagent_panel_rows > 0 {
            // Move cursor to the first row of the existing panel.
            body.push_str(&format!("\x1b[{}A", self.subagent_panel_rows));
        } else {
            // Open a new panel below current output.
            body.push('\n');
        }
        for id in &self.subagent_order {
            let st = self
                .subagent_status
                .get(id)
                .map(String::as_str)
                .unwrap_or("…");
            // \r start of line, \x1b[K clear to EOL, then newline.
            body.push_str(&format!("\r子代理 {id}: {st}\x1b[K\n"));
        }
        self.subagent_panel_rows = self.subagent_order.len();
        self.reasoning_needs_nl = false;
        Some(self.openai_chunk(json!({ "reasoning_content": body }), None))
    }

    fn tool_index_for(&mut self, call_id: &str) -> usize {
        if let Some(&idx) = self.tool_call_index.get(call_id) {
            return idx;
        }
        let idx = self.next_tool_index;
        self.next_tool_index += 1;
        self.tool_call_index.insert(call_id.to_string(), idx);
        idx
    }

    fn remember_tool(&mut self, call_id: &str, name: &str) -> usize {
        self.tool_names
            .insert(call_id.to_string(), name.to_string());
        self.tool_index_for(call_id)
    }

    fn fc_item_id(&mut self, call_id: &str) -> String {
        if let Some(id) = self.fc_item_ids.get(call_id) {
            return id.clone();
        }
        let id = format!("fc_{call_id}");
        self.fc_item_ids.insert(call_id.to_string(), id.clone());
        id
    }

    fn chat_tool_item(
        &mut self,
        call_id: &str,
        name: Option<&str>,
        status: &str,
        arguments: Option<&str>,
        output_delta: Option<&str>,
        output: Option<&str>,
        success: Option<bool>,
        duration_ms: Option<u64>,
        batch_id: Option<&str>,
        progress: Option<Value>,
        children: Option<Vec<Value>>,
    ) -> Value {
        let index = self.tool_index_for(call_id);
        let resolved_name = name
            .map(|s| s.to_string())
            .or_else(|| self.tool_names.get(call_id).cloned())
            .unwrap_or_default();
        let mut item = json!({
            "index": index,
            "id": call_id,
            "type": "function",
            "status": status,
        });
        if !resolved_name.is_empty() || arguments.is_some() {
            item["function"] = json!({
                "name": resolved_name,
                "arguments": arguments.unwrap_or(""),
            });
        }
        if let Some(d) = output_delta {
            item["output_delta"] = json!(d);
        }
        if let Some(o) = output {
            item["output"] = json!(o);
        }
        if let Some(s) = success {
            item["success"] = json!(s);
        }
        if let Some(ms) = duration_ms {
            item["duration_ms"] = json!(ms);
        }
        if let Some(b) = batch_id {
            item["batch_id"] = json!(b);
        }
        if let Some(p) = progress {
            item["progress"] = p;
        }
        if let Some(c) = children {
            item["children"] = json!(c);
        }
        item
    }

    pub(super) fn project(&mut self, event: ChatEvent) -> Vec<SseChunk> {
        // Stream and non-stream share this path: never drop fenced markdown
        // (```kjson / ```md / nested ticks) from the last answer. Artifact
        // events are rewritten to TextDelta *before* format projection.
        let mut out = Vec::new();
        if let Some(text) = apply_artifact_event(&event, &mut self.artifact_open) {
            out.extend(self.project_format(ChatEvent::TextDelta {
                content: text,
                message_id: None,
                part_id: None,
                part_seq: None,
                part_rev: None,
            }));
            return out;
        }
        if matches!(
            event,
            ChatEvent::Done { .. } | ChatEvent::Error { .. } | ChatEvent::Stopped
        ) {
            if let Some(text) = self.flush_open_artifact_markdown() {
                out.extend(self.project_format(ChatEvent::TextDelta {
                    content: text,
                    message_id: None,
                    part_id: None,
                    part_seq: None,
                    part_rev: None,
                }));
            }
        }
        out.extend(self.project_format(event));
        out
    }

    fn project_format(&mut self, event: ChatEvent) -> Vec<SseChunk> {
        self.error_tracker.observe(&event);
        match event {
            ChatEvent::TextDelta { ref content, .. } => self.note_answer_text(content),
            ChatEvent::ToolBatchStarted { .. }
            | ChatEvent::ToolCallStarted { .. }
            | ChatEvent::ToolCallResult { .. } => self.seal_answer_segment(),
            _ => {}
        }
        match self.format {
            WireFormat::OpenAiChat => self.project_openai_chat(event),
            WireFormat::OpenAiResponses => self.project_openai_responses(event),
            WireFormat::Anthropic => self.project_anthropic(event),
        }
    }

    /// 当底层事件流未发送任何终态事件便异常关闭时，兜底输出已捕获错误（或断流错误）与协议结束帧。
    pub(super) fn finish_if_closed_abruptly(&mut self) -> Vec<SseChunk> {
        if self.terminal_emitted {
            return Vec::new();
        }
        self.terminal_emitted = true;
        let mut out = Vec::new();
        if let Some(text) = self.flush_open_artifact_markdown() {
            out.extend(self.project_format(ChatEvent::TextDelta {
                content: text,
                message_id: None,
                part_id: None,
                part_seq: None,
                part_rev: None,
            }));
        }
        let err_msg = self.error_tracker.take_recorded_error().unwrap_or_else(|| {
            "Chat stream closed unexpectedly before completing the response.".to_string()
        });
        self.emit_terminal_with_error(&mut out, "", Some("stream_closed"), &err_msg);
        out
    }

    fn ensure_responses_started(&mut self, out: &mut Vec<SseChunk>) {
        if !self.started {
            self.started = true;
            out.push(self.responses_event(
                "response.created",
                json!({
                    "type": "response.created",
                    "response": {
                        "id": self.response_id,
                        "object": "response",
                        "created_at": self.created,
                        "model": self.model,
                        "status": "in_progress"
                    }
                }),
            ));
        }
    }

    fn ensure_anthropic_started(&mut self, out: &mut Vec<SseChunk>) {
        if !self.started {
            self.started = true;
            out.push(SseChunk {
                event: Some("message_start".into()),
                data: json!({
                    "type": "message_start",
                    "message": {
                        "id": self.id,
                        "type": "message",
                        "role": "assistant",
                        "model": self.model,
                        "content": [],
                        "stop_reason": null,
                        "stop_sequence": null,
                        "usage": { "input_tokens": 0, "output_tokens": 0 }
                    }
                })
                .to_string(),
            });
        }
    }

    fn close_open_anthropic_tool_blocks(&mut self, out: &mut Vec<SseChunk>) {
        if self.tool_blocks.is_empty() {
            return;
        }
        let mut indices: Vec<usize> = self.tool_blocks.drain().map(|(_, idx)| idx).collect();
        indices.sort_unstable();
        for idx in indices {
            out.push(SseChunk {
                event: Some("content_block_stop".into()),
                data: json!({ "type": "content_block_stop", "index": idx }).to_string(),
            });
        }
    }

    fn emit_terminal_with_error(
        &mut self,
        out: &mut Vec<SseChunk>,
        session_id: &str,
        stop_reason: Option<&str>,
        err_msg: &str,
    ) {
        let base_answer = self.final_answer();
        let delta_text = format_compat_error_delta(&base_answer, err_msg);
        let final_text = format_compat_error_response(&base_answer, err_msg);
        match self.format {
            WireFormat::OpenAiChat => {
                self.ensure_openai_started(out);
                self.reasoning_needs_nl = false;
                out.push(self.openai_chunk(
                    json!({
                        "content": delta_text,
                        "jeikcode": {
                            "type": "error",
                            "message": err_msg,
                        }
                    }),
                    None,
                ));
                out.push(self.openai_chunk(
                    json!({
                        "jeikcode": {
                            "type": "done",
                            "session_id": session_id,
                            "user": self.session_key,
                            "stop_reason": stop_reason,
                            "error": err_msg,
                            "final_content": final_text,
                        }
                    }),
                    None,
                ));
                out.push(SseChunk {
                    event: None,
                    data: json!({
                        "id": self.id,
                        "object": "chat.completion.chunk",
                        "created": self.created,
                        "model": self.model,
                        "choices": [{
                            "index": 0,
                            "delta": {},
                            "finish_reason": "stop",
                            "message": {
                                "role": "assistant",
                                "content": final_text,
                            }
                        }]
                    })
                    .to_string(),
                });
                out.push(SseChunk {
                    event: None,
                    data: "[DONE]".into(),
                });
            }
            WireFormat::OpenAiResponses => {
                self.ensure_responses_started(out);
                let text_item_id = format!("msg_{}", self.next_block);
                self.next_block += 1;
                out.push(self.responses_event(
                    "response.output_text.delta",
                    json!({
                        "type": "response.output_text.delta",
                        "delta": delta_text
                    }),
                ));
                let message_item = json!({
                    "id": text_item_id,
                    "type": "message",
                    "status": "completed",
                    "role": "assistant",
                    "content": [{
                        "type": "output_text",
                        "text": final_text
                    }]
                });
                out.push(self.responses_event(
                    "response.output_item.done",
                    json!({
                        "type": "response.output_item.done",
                        "response_id": self.response_id,
                        "output_index": self.next_tool_index,
                        "item": message_item.clone()
                    }),
                ));
                out.push(self.responses_event(
                    "response.completed",
                    json!({
                        "type": "response.completed",
                        "response": {
                            "id": self.response_id,
                            "object": "response",
                            "created_at": self.created,
                            "model": self.model,
                            "status": "completed",
                            "output_text": final_text,
                            "output": [message_item],
                            "jeikcode": {
                                "session_id": session_id,
                                "user": self.session_key,
                                "stop_reason": stop_reason,
                                "error": err_msg,
                                "final_content": final_text,
                            }
                        }
                    }),
                ));
            }
            WireFormat::Anthropic => {
                self.ensure_anthropic_started(out);
                if let Some(idx) = self.thinking_block.take() {
                    out.push(SseChunk {
                        event: Some("content_block_stop".into()),
                        data: json!({ "type": "content_block_stop", "index": idx }).to_string(),
                    });
                }
                if !self.tool_blocks.is_empty() {
                    if let Some(idx) = self.text_block.take() {
                        out.push(SseChunk {
                            event: Some("content_block_stop".into()),
                            data: json!({ "type": "content_block_stop", "index": idx }).to_string(),
                        });
                    }
                    self.close_open_anthropic_tool_blocks(out);
                }
                let text_block_idx = if let Some(idx) = self.text_block {
                    idx
                } else {
                    let idx = self.next_block;
                    self.next_block += 1;
                    self.text_block = Some(idx);
                    out.push(SseChunk {
                        event: Some("content_block_start".into()),
                        data: json!({
                            "type": "content_block_start",
                            "index": idx,
                            "content_block": { "type": "text", "text": "" }
                        })
                        .to_string(),
                    });
                    idx
                };
                out.push(SseChunk {
                    event: Some("content_block_delta".into()),
                    data: json!({
                        "type": "content_block_delta",
                        "index": text_block_idx,
                        "delta": {
                            "type": "text_delta",
                            "text": delta_text
                        }
                    })
                    .to_string(),
                });
                self.close_open_anthropic_blocks(out);
                out.push(SseChunk {
                    event: Some("message_delta".into()),
                    data: json!({
                        "type": "message_delta",
                        "delta": {
                            "stop_reason": "end_turn",
                            "stop_sequence": null
                        },
                        "usage": {
                            "output_tokens": 0
                        },
                        "jeikcode": {
                            "session_id": session_id,
                            "user": self.session_key,
                            "stop_reason": stop_reason,
                            "error": err_msg,
                            "final_content": final_text,
                        }
                    })
                    .to_string(),
                });
                out.push(SseChunk {
                    event: Some("message_stop".into()),
                    data: json!({ "type": "message_stop" }).to_string(),
                });
            }
        }
    }

    fn openai_chunk(&self, delta: Value, finish: Option<&str>) -> SseChunk {
        SseChunk {
            event: None,
            data: json!({
                "id": self.id,
                "object": "chat.completion.chunk",
                "created": self.created,
                "model": self.model,
                "choices": [{
                    "index": 0,
                    "delta": delta,
                    "finish_reason": finish
                }]
            })
            .to_string(),
        }
    }

    fn ensure_openai_started(&mut self, out: &mut Vec<SseChunk>) {
        if !self.started {
            self.started = true;
            out.push(self.openai_chunk(json!({"role": "assistant"}), None));
        }
    }

    fn task_children(name: &str, arguments: &str) -> Option<Vec<Value>> {
        if name != "task" {
            return None;
        }
        let ch = initial_children_from_task_args(arguments);
        if ch.is_empty() {
            None
        } else {
            Some(ch)
        }
    }

    fn project_openai_chat(&mut self, event: ChatEvent) -> Vec<SseChunk> {
        let mut out = Vec::new();
        match event {
            ChatEvent::ReasoningDelta { content, .. } => {
                self.ensure_openai_started(&mut out);
                // After a tool/subagent timeline line we already ended with `\n`.
                // Mid-stream model thinking is left as-is for continuity.
                self.note_reasoning_tail(&content);
                out.push(self.openai_chunk(json!({"reasoning_content": content}), None));
            }
            ChatEvent::TextDelta { content, .. } => {
                self.ensure_openai_started(&mut out);
                // Separate answer from reasoning/tool timeline.
                let text = if self.reasoning_needs_nl {
                    self.reasoning_needs_nl = false;
                    format!("\n{content}")
                } else {
                    content
                };
                out.push(self.openai_chunk(json!({"content": text}), None));
            }
            ChatEvent::ToolBatchStarted { calls } => {
                self.ensure_openai_started(&mut out);
                let batch_id = uuid::Uuid::new_v4().to_string();
                let mut items = Vec::new();
                for c in &calls {
                    self.remember_tool(&c.id, &c.name);
                    out.push(self.openai_progress_chunk(&format!("正在调用 {}", c.name)));
                    items.push(self.chat_tool_item(
                        &c.id,
                        Some(&c.name),
                        "in_progress",
                        Some(&c.arguments),
                        None,
                        None,
                        None,
                        None,
                        Some(&batch_id),
                        None,
                        Self::task_children(&c.name, &c.arguments),
                    ));
                }
                out.push(self.openai_chunk(
                    json!({
                        "tool_calls": items,
                        "jeikcode": {
                            "type": "tool_batch",
                            "batch_id": batch_id,
                            "count": calls.len()
                        }
                    }),
                    None,
                ));
            }
            ChatEvent::ToolCallStarted {
                id,
                name,
                arguments,
                ..
            } => {
                self.ensure_openai_started(&mut out);
                self.remember_tool(&id, &name);
                out.push(self.openai_progress_chunk(&format!("正在调用 {name}")));
                let item = self.chat_tool_item(
                    &id,
                    Some(&name),
                    "in_progress",
                    Some(&arguments),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    Self::task_children(&name, &arguments),
                );
                out.push(self.openai_chunk(json!({ "tool_calls": [item] }), None));
            }
            ChatEvent::ToolOutputChunk { id, chunk } => {
                self.ensure_openai_started(&mut out);
                let name = self.tool_names.get(&id).cloned();
                let item = self.chat_tool_item(
                    &id,
                    name.as_deref(),
                    "in_progress",
                    None,
                    Some(&chunk),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                );
                out.push(self.openai_chunk(json!({ "tool_calls": [item] }), None));
            }
            ChatEvent::ToolProgress { id, progress } => {
                self.ensure_openai_started(&mut out);
                let name = self.tool_names.get(&id).cloned();
                let parsed = parse_subtask_progress(&progress);
                let progress_json = parsed
                    .as_ref()
                    .map(progress_to_json)
                    .unwrap_or_else(|| json!({ "message": progress }));
                let children = parsed.as_ref().map(|p| {
                    vec![json!({
                        "id": p.subtask_id,
                        "state": p.state,
                        "label": p.label,
                        "message": p.message,
                        "model": p.model,
                        "tokens": p.tokens,
                    })]
                });
                // Mirror subagent progress: one row per subagent, refresh via \r.
                if let Some(p) = parsed.as_ref() {
                    let detail = if let Some(d) = p.description.as_ref().filter(|s| !s.is_empty()) {
                        d.clone()
                    } else if p.message.is_empty() {
                        String::new()
                    } else {
                        let raw = p.message.as_str();
                        raw.rsplit(" \u{b7} ")
                            .next()
                            .unwrap_or(raw)
                            .trim()
                            .to_string()
                    };
                    if let Some(chunk) =
                        self.openai_subagent_panel_chunk(&p.label, p.state, &detail)
                    {
                        out.push(chunk);
                    }
                } else if !progress.is_empty() {
                    // Non-subagent tool progress: keep sparse single lines.
                    let label = name.as_deref().unwrap_or("tool");
                    let one = progress.split_whitespace().collect::<Vec<_>>().join(" ");
                    out.push(self.openai_progress_chunk(&format!("  · {label}: {one}")));
                }
                let item = self.chat_tool_item(
                    &id,
                    name.as_deref(),
                    "in_progress",
                    None,
                    if parsed.is_none() {
                        Some(progress.as_str())
                    } else {
                        None
                    },
                    None,
                    None,
                    None,
                    None,
                    Some(progress_json),
                    children,
                );
                out.push(self.openai_chunk(json!({ "tool_calls": [item] }), None));
            }
            ChatEvent::ToolCallResult {
                id,
                name,
                output,
                success,
                duration_ms,
            } => {
                self.ensure_openai_started(&mut out);
                self.remember_tool(&id, &name);
                let status = if success { "完成" } else { "失败" };
                let extra = if duration_ms > 0 {
                    format!(" ({duration_ms}ms)")
                } else {
                    String::new()
                };
                out.push(self.openai_progress_chunk(&format!("工具 {name} {status}{extra}")));
                let item = self.chat_tool_item(
                    &id,
                    Some(&name),
                    if success { "completed" } else { "failed" },
                    Some(""),
                    None,
                    Some(&output),
                    Some(success),
                    Some(duration_ms),
                    None,
                    None,
                    None,
                );
                out.push(self.openai_chunk(json!({ "tool_calls": [item] }), None));
            }
            ChatEvent::Done {
                session_id,
                stop_reason,
                ..
            } => {
                if self.terminal_emitted {
                    return out;
                }
                self.terminal_emitted = true;
                let final_text = self.final_answer();
                if let Some(err_msg) = self
                    .error_tracker
                    .resolve_on_done(stop_reason.as_deref(), !final_text.trim().is_empty())
                {
                    self.emit_terminal_with_error(
                        &mut out,
                        &session_id,
                        stop_reason.as_deref(),
                        &err_msg,
                    );
                    return out;
                }
                self.ensure_openai_started(&mut out);
                out.push(self.openai_chunk(
                    json!({
                        "jeikcode": {
                            "type": "done",
                            "session_id": session_id,
                            "user": self.session_key,
                            "stop_reason": stop_reason,
                            "final_content": final_text,
                        }
                    }),
                    None,
                ));
                // Concat clients read `delta.content`. Clients that only inspect
                // the terminal chunk (same shape as non-stream `message`) still
                // get the last answer with markdown / fences intact.
                out.push(SseChunk {
                    event: None,
                    data: json!({
                        "id": self.id,
                        "object": "chat.completion.chunk",
                        "created": self.created,
                        "model": self.model,
                        "choices": [{
                            "index": 0,
                            "delta": {},
                            "finish_reason": "stop",
                            "message": {
                                "role": "assistant",
                                "content": final_text,
                            }
                        }]
                    })
                    .to_string(),
                });
                out.push(SseChunk {
                    event: None,
                    data: "[DONE]".into(),
                });
            }
            ChatEvent::Error { .. } => {
                if self.terminal_emitted {
                    return out;
                }
                self.terminal_emitted = true;
                let err_msg = self
                    .error_tracker
                    .take_recorded_error()
                    .unwrap_or_else(|| "An unknown error occurred.".to_string());
                self.emit_terminal_with_error(&mut out, "", Some("error"), &err_msg);
            }
            ChatEvent::Stopped => {
                if self.terminal_emitted {
                    return out;
                }
                self.terminal_emitted = true;
                if let Some(err_msg) = self.error_tracker.take_recorded_error() {
                    self.emit_terminal_with_error(&mut out, "", Some("stopped"), &err_msg);
                } else if self.final_answer().trim().is_empty() {
                    self.emit_terminal_with_error(
                        &mut out,
                        "",
                        Some("stopped"),
                        "Turn was interrupted before producing output.",
                    );
                } else {
                    self.ensure_openai_started(&mut out);
                    out.push(self.openai_chunk(json!({}), Some("stop")));
                    out.push(SseChunk {
                        event: None,
                        data: "[DONE]".into(),
                    });
                }
            }
            ChatEvent::RuntimeInfo { provider, model } => {
                self.ensure_openai_started(&mut out);
                out.push(self.openai_chunk(
                    json!({
                        "jeikcode": {
                            "type": "runtime_info",
                            "provider": provider,
                            "model": model
                        }
                    }),
                    None,
                ));
            }
            ChatEvent::Warning { message, .. } => {
                self.ensure_openai_started(&mut out);
                out.push(self.openai_chunk(
                    json!({ "jeikcode": { "type": "warning", "message": message } }),
                    None,
                ));
            }
            _ => {}
        }
        out
    }

    fn responses_event(&self, event: &str, data: Value) -> SseChunk {
        SseChunk {
            event: Some(event.into()),
            data: data.to_string(),
        }
    }

    fn project_openai_responses(&mut self, event: ChatEvent) -> Vec<SseChunk> {
        let mut out = Vec::new();
        if self.terminal_emitted
            && matches!(
                event,
                ChatEvent::Done { .. } | ChatEvent::Error { .. } | ChatEvent::Stopped
            )
        {
            return out;
        }
        self.ensure_responses_started(&mut out);
        match event {
            ChatEvent::ReasoningDelta { content, .. } => {
                out.push(self.responses_event(
                    "response.reasoning.delta",
                    json!({
                        "type": "response.reasoning.delta",
                        "delta": content
                    }),
                ));
            }
            ChatEvent::TextDelta { content, .. } => {
                out.push(self.responses_event(
                    "response.output_text.delta",
                    json!({
                        "type": "response.output_text.delta",
                        "delta": content
                    }),
                ));
            }
            ChatEvent::ToolBatchStarted { calls } => {
                for c in calls {
                    out.extend(self.responses_tool_started(&c.id, &c.name, &c.arguments));
                }
            }
            ChatEvent::ToolCallStarted {
                id,
                name,
                arguments,
                ..
            } => {
                out.extend(self.responses_tool_started(&id, &name, &arguments));
            }
            ChatEvent::ToolOutputChunk { id, chunk } => {
                let index = self.tool_index_for(&id);
                let item_id = self.fc_item_id(&id);
                out.push(self.responses_event(
                    "response.function_call_output.delta",
                    json!({
                        "type": "response.function_call_output.delta",
                        "response_id": self.response_id,
                        "item_id": item_id,
                        "output_index": index,
                        "call_id": id,
                        "delta": chunk
                    }),
                ));
            }
            ChatEvent::ToolProgress { id, progress } => {
                let index = self.tool_index_for(&id);
                let item_id = self.fc_item_id(&id);
                let parsed = parse_subtask_progress(&progress);
                let body = if let Some(p) = parsed {
                    json!({
                        "type": "response.function_call_progress",
                        "response_id": self.response_id,
                        "item_id": item_id,
                        "output_index": index,
                        "call_id": id,
                        "progress": progress_to_json(&p),
                        "children": [{
                            "id": p.subtask_id,
                            "state": p.state,
                            "label": p.label,
                            "message": p.message,
                            "model": p.model,
                            "tokens": p.tokens,
                        }]
                    })
                } else {
                    json!({
                        "type": "response.function_call_progress",
                        "response_id": self.response_id,
                        "item_id": item_id,
                        "output_index": index,
                        "call_id": id,
                        "progress": { "message": progress }
                    })
                };
                out.push(self.responses_event("response.function_call_progress", body));
            }
            ChatEvent::ToolCallResult {
                id,
                name,
                output,
                success,
                duration_ms,
            } => {
                self.remember_tool(&id, &name);
                let index = self.tool_index_for(&id);
                let item_id = self.fc_item_id(&id);
                out.push(self.responses_event(
                    "response.function_call_output.done",
                    json!({
                        "type": "response.function_call_output.done",
                        "response_id": self.response_id,
                        "item_id": item_id,
                        "output_index": index,
                        "call_id": id,
                        "name": name,
                        "output": output,
                        "success": success,
                        "duration_ms": duration_ms
                    }),
                ));
                out.push(self.responses_event(
                    "response.output_item.done",
                    json!({
                        "type": "response.output_item.done",
                        "response_id": self.response_id,
                        "output_index": index,
                        "item": {
                            "type": "function_call",
                            "id": item_id,
                            "call_id": id,
                            "name": name,
                            "status": if success { "completed" } else { "failed" }
                        }
                    }),
                ));
            }
            ChatEvent::Done {
                session_id,
                stop_reason,
                ..
            } => {
                self.terminal_emitted = true;
                let final_text = self.final_answer();
                if let Some(err_msg) = self
                    .error_tracker
                    .resolve_on_done(stop_reason.as_deref(), !final_text.trim().is_empty())
                {
                    self.emit_terminal_with_error(
                        &mut out,
                        &session_id,
                        stop_reason.as_deref(),
                        &err_msg,
                    );
                    return out;
                }
                out.push(self.responses_event(
                    "response.completed",
                    json!({
                        "type": "response.completed",
                        "response": {
                            "id": self.response_id,
                            "object": "response",
                            "status": "completed",
                            "model": self.model,
                            "output_text": final_text,
                            "jeikcode": {
                                "session_id": session_id,
                                "user": self.session_key,
                                "stop_reason": stop_reason,
                                "final_content": final_text,
                            }
                        }
                    }),
                ));
            }
            ChatEvent::Error { .. } => {
                self.terminal_emitted = true;
                let err_msg = self
                    .error_tracker
                    .take_recorded_error()
                    .unwrap_or_else(|| "An unknown error occurred.".to_string());
                self.emit_terminal_with_error(&mut out, "", Some("error"), &err_msg);
            }
            ChatEvent::Stopped => {
                if self.terminal_emitted {
                    return out;
                }
                self.terminal_emitted = true;
                let final_text = self.final_answer();
                if let Some(err_msg) = self.error_tracker.take_recorded_error() {
                    self.emit_terminal_with_error(&mut out, "", Some("stopped"), &err_msg);
                } else if final_text.trim().is_empty() {
                    self.emit_terminal_with_error(
                        &mut out,
                        "",
                        Some("stopped"),
                        "Turn was interrupted before producing output.",
                    );
                } else {
                    out.push(self.responses_event(
                        "response.completed",
                        json!({
                            "type": "response.completed",
                            "response": {
                                "id": self.response_id,
                                "object": "response",
                                "status": "completed",
                                "model": self.model,
                                "output_text": final_text,
                                "jeikcode": {
                                    "session_id": "",
                                    "user": self.session_key,
                                    "stop_reason": "cancelled",
                                    "final_content": final_text,
                                }
                            }
                        }),
                    ));
                }
            }
            _ => {}
        }
        out
    }

    fn responses_tool_started(
        &mut self,
        call_id: &str,
        name: &str,
        arguments: &str,
    ) -> Vec<SseChunk> {
        let index = self.remember_tool(call_id, name);
        let item_id = self.fc_item_id(call_id);
        let children = Self::task_children(name, arguments);
        let mut out = Vec::new();
        let mut item = json!({
            "type": "function_call",
            "id": item_id,
            "call_id": call_id,
            "name": name,
            "arguments": "",
            "status": "in_progress"
        });
        if let Some(c) = &children {
            item["children"] = json!(c);
        }
        out.push(self.responses_event(
            "response.output_item.added",
            json!({
                "type": "response.output_item.added",
                "response_id": self.response_id,
                "output_index": index,
                "item": item
            }),
        ));
        let item_id = self.fc_item_id(call_id);
        out.push(self.responses_event(
            "response.function_call_arguments.done",
            json!({
                "type": "response.function_call_arguments.done",
                "response_id": self.response_id,
                "item_id": item_id,
                "output_index": index,
                "call_id": call_id,
                "arguments": arguments
            }),
        ));
        out
    }

    fn close_open_anthropic_blocks(&mut self, out: &mut Vec<SseChunk>) {
        if let Some(idx) = self.thinking_block.take() {
            out.push(SseChunk {
                event: Some("content_block_stop".into()),
                data: json!({ "type": "content_block_stop", "index": idx }).to_string(),
            });
        }
        if let Some(idx) = self.text_block.take() {
            out.push(SseChunk {
                event: Some("content_block_stop".into()),
                data: json!({ "type": "content_block_stop", "index": idx }).to_string(),
            });
        }
    }

    fn project_anthropic(&mut self, event: ChatEvent) -> Vec<SseChunk> {
        let mut out = Vec::new();
        if self.terminal_emitted
            && matches!(
                event,
                ChatEvent::Done { .. } | ChatEvent::Error { .. } | ChatEvent::Stopped
            )
        {
            return out;
        }
        self.ensure_anthropic_started(&mut out);

        match event {
            ChatEvent::ReasoningDelta { content, .. } => {
                if self.thinking_block.is_none() {
                    self.close_open_anthropic_blocks(&mut out);
                    let idx = self.next_block;
                    self.next_block += 1;
                    self.thinking_block = Some(idx);
                    out.push(SseChunk {
                        event: Some("content_block_start".into()),
                        data: json!({
                            "type": "content_block_start",
                            "index": idx,
                            "content_block": { "type": "thinking", "thinking": "" }
                        })
                        .to_string(),
                    });
                }
                if let Some(idx) = self.thinking_block {
                    out.push(SseChunk {
                        event: Some("content_block_delta".into()),
                        data: json!({
                            "type": "content_block_delta",
                            "index": idx,
                            "delta": { "type": "thinking_delta", "thinking": content }
                        })
                        .to_string(),
                    });
                }
            }
            ChatEvent::TextDelta { content, .. } => {
                if self.thinking_block.is_some() {
                    self.close_open_anthropic_blocks(&mut out);
                }
                if self.text_block.is_none() {
                    let idx = self.next_block;
                    self.next_block += 1;
                    self.text_block = Some(idx);
                    out.push(SseChunk {
                        event: Some("content_block_start".into()),
                        data: json!({
                            "type": "content_block_start",
                            "index": idx,
                            "content_block": { "type": "text", "text": "" }
                        })
                        .to_string(),
                    });
                }
                if let Some(idx) = self.text_block {
                    out.push(SseChunk {
                        event: Some("content_block_delta".into()),
                        data: json!({
                            "type": "content_block_delta",
                            "index": idx,
                            "delta": { "type": "text_delta", "text": content }
                        })
                        .to_string(),
                    });
                }
            }
            ChatEvent::ToolBatchStarted { calls } => {
                self.close_open_anthropic_blocks(&mut out);
                for c in calls {
                    out.extend(self.anthropic_tool_started(&c.id, &c.name, &c.arguments));
                }
            }
            ChatEvent::ToolCallStarted {
                id,
                name,
                arguments,
                ..
            } => {
                self.close_open_anthropic_blocks(&mut out);
                out.extend(self.anthropic_tool_started(&id, &name, &arguments));
            }
            ChatEvent::ToolOutputChunk { id, chunk } => {
                if let Some(&idx) = self.tool_blocks.get(&id) {
                    out.push(SseChunk {
                        event: Some("content_block_delta".into()),
                        data: json!({
                            "type": "content_block_delta",
                            "index": idx,
                            "delta": {
                                "type": "tool_output_delta",
                                "tool_use_id": id,
                                "partial_output": chunk
                            }
                        })
                        .to_string(),
                    });
                }
            }
            ChatEvent::ToolProgress { id, progress } => {
                if let Some(&idx) = self.tool_blocks.get(&id) {
                    let parsed = parse_subtask_progress(&progress);
                    let delta = if let Some(p) = parsed {
                        json!({
                            "type": "tool_progress",
                            "tool_use_id": id,
                            "progress": progress_to_json(&p),
                            "children": [{
                                "id": p.subtask_id,
                                "state": p.state,
                                "label": p.label,
                                "message": p.message,
                                "model": p.model,
                                "tokens": p.tokens,
                            }]
                        })
                    } else {
                        json!({
                            "type": "tool_progress",
                            "tool_use_id": id,
                            "progress": { "message": progress }
                        })
                    };
                    out.push(SseChunk {
                        event: Some("content_block_delta".into()),
                        data: json!({
                            "type": "content_block_delta",
                            "index": idx,
                            "delta": delta
                        })
                        .to_string(),
                    });
                }
            }
            ChatEvent::ToolCallResult {
                id,
                name,
                output,
                success,
                duration_ms,
            } => {
                if let Some(idx) = self.tool_blocks.remove(&id) {
                    out.push(SseChunk {
                        event: Some("content_block_delta".into()),
                        data: json!({
                            "type": "content_block_delta",
                            "index": idx,
                            "delta": {
                                "type": "tool_result",
                                "tool_use_id": id,
                                "name": name,
                                "content": output,
                                "is_error": !success,
                                "duration_ms": duration_ms
                            }
                        })
                        .to_string(),
                    });
                    out.push(SseChunk {
                        event: Some("content_block_stop".into()),
                        data: json!({ "type": "content_block_stop", "index": idx }).to_string(),
                    });
                }
            }
            ChatEvent::Done {
                session_id,
                stop_reason,
                ..
            } => {
                self.terminal_emitted = true;
                let final_text = self.final_answer();
                if let Some(err_msg) = self
                    .error_tracker
                    .resolve_on_done(stop_reason.as_deref(), !final_text.trim().is_empty())
                {
                    self.emit_terminal_with_error(
                        &mut out,
                        &session_id,
                        stop_reason.as_deref(),
                        &err_msg,
                    );
                    return out;
                }
                self.close_open_anthropic_blocks(&mut out);
                self.close_open_anthropic_tool_blocks(&mut out);
                out.push(SseChunk {
                    event: Some("message_delta".into()),
                    data: json!({
                        "type": "message_delta",
                        "delta": { "stop_reason": "end_turn", "stop_sequence": null },
                        "usage": { "output_tokens": 0 },
                        "jeikcode": {
                            "session_id": session_id,
                            "user": self.session_key,
                            "stop_reason": stop_reason,
                            "final_content": final_text,
                        }
                    })
                    .to_string(),
                });
                out.push(SseChunk {
                    event: Some("message_stop".into()),
                    data: json!({ "type": "message_stop" }).to_string(),
                });
            }
            ChatEvent::Error { .. } => {
                self.terminal_emitted = true;
                let err_msg = self
                    .error_tracker
                    .take_recorded_error()
                    .unwrap_or_else(|| "An unknown error occurred.".to_string());
                self.emit_terminal_with_error(&mut out, "", Some("error"), &err_msg);
            }
            ChatEvent::Stopped => {
                if self.terminal_emitted {
                    return out;
                }
                self.terminal_emitted = true;
                let final_text = self.final_answer();
                if let Some(err_msg) = self.error_tracker.take_recorded_error() {
                    self.emit_terminal_with_error(&mut out, "", Some("stopped"), &err_msg);
                } else if final_text.trim().is_empty() {
                    self.emit_terminal_with_error(
                        &mut out,
                        "",
                        Some("stopped"),
                        "Turn was interrupted before producing output.",
                    );
                } else {
                    self.close_open_anthropic_blocks(&mut out);
                    self.close_open_anthropic_tool_blocks(&mut out);
                    out.push(SseChunk {
                        event: Some("message_delta".into()),
                        data: json!({
                            "type": "message_delta",
                            "delta": { "stop_reason": "end_turn", "stop_sequence": null },
                            "usage": { "output_tokens": 0 },
                            "jeikcode": {
                                "session_id": "",
                                "user": self.session_key,
                                "stop_reason": "cancelled",
                                "final_content": final_text,
                            }
                        })
                        .to_string(),
                    });
                    out.push(SseChunk {
                        event: Some("message_stop".into()),
                        data: json!({ "type": "message_stop" }).to_string(),
                    });
                }
            }
            _ => {}
        }
        out
    }

    fn anthropic_tool_started(
        &mut self,
        call_id: &str,
        name: &str,
        arguments: &str,
    ) -> Vec<SseChunk> {
        self.tool_names
            .insert(call_id.to_string(), name.to_string());
        let idx = self.next_block;
        self.next_block += 1;
        self.tool_blocks.insert(call_id.to_string(), idx);
        let children = Self::task_children(name, arguments);
        let mut block = json!({
            "type": "tool_use",
            "id": call_id,
            "name": name,
            "input": {}
        });
        if let Some(c) = children {
            block["children"] = json!(c);
        }
        let mut out = Vec::new();
        out.push(SseChunk {
            event: Some("content_block_start".into()),
            data: json!({
                "type": "content_block_start",
                "index": idx,
                "content_block": block
            })
            .to_string(),
        });
        out.push(SseChunk {
            event: Some("content_block_delta".into()),
            data: json!({
                "type": "content_block_delta",
                "index": idx,
                "delta": {
                    "type": "input_json_delta",
                    "partial_json": arguments
                }
            })
            .to_string(),
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_queued_and_running_subtasks() {
        let q = parse_subtask_progress("\u{25cb} queued \u{b7} explore#1 \u{b7} glm \u{b7} auth")
            .unwrap();
        assert_eq!(q.subtask_id, "explore#1");
        assert_eq!(q.state, "queued");

        let r = parse_subtask_progress("\u{21bb} worker#2 \u{b7} deepseek \u{b7} fix bug").unwrap();
        assert_eq!(r.subtask_id, "worker#2");
        assert_eq!(r.state, "running");

        let d = parse_subtask_progress("\u{2713} done \u{b7} explore#1 \u{b7} glm").unwrap();
        assert_eq!(d.state, "completed");
    }

    #[test]
    fn parallel_tool_calls_keep_distinct_indexes() {
        let mut p = CompatProjector::openai_chat("c".into(), "m".into(), 1, None);
        let a = p.project(ChatEvent::ToolCallStarted {
            id: "call_a".into(),
            name: "read".into(),
            arguments: "{}".into(),
            message_id: None,
        });
        let b = p.project(ChatEvent::ToolCallStarted {
            id: "call_b".into(),
            name: "grep".into(),
            arguments: "{}".into(),
            message_id: None,
        });
        let out_a = p.project(ChatEvent::ToolOutputChunk {
            id: "call_a".into(),
            chunk: "A".into(),
        });
        let out_b = p.project(ChatEvent::ToolOutputChunk {
            id: "call_b".into(),
            chunk: "B".into(),
        });
        let joined: String = a
            .iter()
            .chain(b.iter())
            .chain(out_a.iter())
            .chain(out_b.iter())
            .map(|c| c.data.as_str())
            .collect();
        assert!(joined.contains("call_a"));
        assert!(joined.contains("call_b"));
        assert!(joined.contains("\"index\":0"));
        assert!(joined.contains("\"index\":1"));
        assert!(joined.contains("\"output_delta\":\"A\""));
        assert!(joined.contains("\"output_delta\":\"B\""));
    }

    /// Extract OpenAI chat `delta.reasoning_content` strings from projected chunks.
    fn reasoning_texts(chunks: &[SseChunk]) -> Vec<String> {
        let mut out = Vec::new();
        for c in chunks {
            let Ok(v) = serde_json::from_str::<Value>(&c.data) else {
                continue;
            };
            let Some(rc) = v
                .pointer("/choices/0/delta/reasoning_content")
                .and_then(|x| x.as_str())
            else {
                continue;
            };
            out.push(rc.to_string());
        }
        out
    }

    #[test]
    fn openai_subagent_panel_redraws_in_place() {
        // Concurrent subagents: each update rewrites the whole panel via CSI-A
        // (cursor up) instead of appending a new history line.
        let mut p = CompatProjector::openai_chat("c".into(), "m".into(), 1, None);
        let mut all = Vec::new();
        all.extend(p.project(ChatEvent::ToolCallStarted {
            id: "call_task".into(),
            name: "task".into(),
            arguments: "{}".into(),
            message_id: None,
        }));
        for (id, msg) in [
            ("explore#1", "排队中 · 搜目录"),
            ("worker#2", "排队中 · 找 py"),
            ("explore#1", "正在执行 read"),
            ("worker#2", "正在执行 bash find"),
            // content dump must NOT become a new stacked status
            ("explore#1", "## E:/Desktop 目录树\n├── a.lnk"),
            ("explore#1", "正在分析结果"),
            ("worker#2", "完成"),
        ] {
            let progress = if msg == "完成" {
                format!("\u{2713} done \u{b7} {id} \u{b7} auto")
            } else {
                format!("\u{21bb} {id} \u{b7} auto \u{b7} {msg}")
            };
            all.extend(p.project(ChatEvent::ToolProgress {
                id: "call_task".into(),
                progress,
            }));
        }

        let texts = reasoning_texts(&all);
        let panel_chunks: Vec<&String> = texts.iter().filter(|t| t.contains("子代理 ")).collect();
        assert!(!panel_chunks.is_empty(), "expected panel chunks: {texts:?}");
        // Later updates (after first panel paint) must include cursor-up CSI.
        let with_cup = panel_chunks.iter().filter(|t| t.contains("\x1b[")).count();
        assert!(
            with_cup >= 1,
            "expected ANSI cursor-up panel redraw: {panel_chunks:?}"
        );
        // Directory tree dump must not appear as a status row.
        let joined = texts.join("");
        assert!(
            !joined.contains("目录树") && !joined.contains("├──"),
            "content dump leaked into panel: {joined}"
        );
        // Both agents appear in the latest panel snapshot.
        let last = panel_chunks.last().unwrap();
        assert!(
            last.contains("explore#1") && last.contains("worker#2"),
            "panel should list both agents: {last}"
        );
    }

    #[test]
    fn subagent_progress_on_parent_task() {
        let mut p = CompatProjector::openai_chat("c".into(), "m".into(), 1, None);
        let _ = p.project(ChatEvent::ToolCallStarted {
            id: "task_1".into(),
            name: "task".into(),
            arguments: r#"{"tasks":[{"description":"d","prompt":"p","subagent_type":"explore"}]}"#
                .into(),
            message_id: None,
        });
        let prog = p.project(ChatEvent::ToolProgress {
            id: "task_1".into(),
            progress: "\u{21bb} explore#1 \u{b7} glm \u{b7} look".into(),
        });
        let joined: String = prog.iter().map(|c| c.data.as_str()).collect();
        assert!(joined.contains("explore#1"));
        assert!(joined.contains("\"state\":\"running\""));
        assert!(joined.contains("\"progress\""));
    }

    #[test]
    fn responses_uses_output_item_and_call_id() {
        let mut p = CompatProjector::openai_responses("resp".into(), "m".into(), 1, None);
        let chunks = p.project(ChatEvent::ToolCallStarted {
            id: "call_x".into(),
            name: "bash".into(),
            arguments: r#"{"command":"ls"}"#.into(),
            message_id: None,
        });
        let joined: String = chunks.iter().map(|c| c.data.as_str()).collect();
        assert!(
            joined.contains("response.output_item.added")
                || chunks[0].event.as_deref() == Some("response.created")
                || chunks
                    .iter()
                    .any(|c| c.event.as_deref() == Some("response.output_item.added"))
        );
        assert!(chunks
            .iter()
            .any(|c| c.event.as_deref() == Some("response.output_item.added")));
        assert!(joined.contains("call_x"));
        assert!(joined.contains("function_call"));
    }

    #[test]
    fn anthropic_parallel_two_tool_use_blocks() {
        let mut p = CompatProjector::anthropic("msg".into(), "m".into(), None);
        let a = p.project(ChatEvent::ToolCallStarted {
            id: "toolu_1".into(),
            name: "read".into(),
            arguments: "{}".into(),
            message_id: None,
        });
        let b = p.project(ChatEvent::ToolCallStarted {
            id: "toolu_2".into(),
            name: "grep".into(),
            arguments: "{}".into(),
            message_id: None,
        });
        let joined: String = a.iter().chain(b.iter()).map(|c| c.data.as_str()).collect();
        assert!(joined.contains("toolu_1"));
        assert!(joined.contains("toolu_2"));
        assert!(joined.contains("tool_use"));
        assert!(joined.contains("\"index\":0") || joined.contains("\"index\": 0"));
    }

    fn openai_content_deltas(chunks: &[SseChunk]) -> String {
        let mut out = String::new();
        for c in chunks {
            let Ok(v) = serde_json::from_str::<Value>(&c.data) else {
                continue;
            };
            if let Some(s) = v
                .pointer("/choices/0/delta/content")
                .and_then(|x| x.as_str())
            {
                out.push_str(s);
            }
        }
        out
    }

    #[test]
    fn openai_restores_fenced_code_from_artifact_events() {
        let mut p = CompatProjector::openai_chat("c".into(), "m".into(), 1, None);
        let mut all = Vec::new();
        all.extend(p.project(ChatEvent::TextDelta {
            content: "分布：\n\n".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        }));
        all.extend(p.project(ChatEvent::ArtifactStart {
            id: "artifact_1".into(),
            artifact_type: "code".into(),
            language: Some("python".into()),
            title: Some("python".into()),
            fence_len: 3,
        }));
        all.extend(p.project(ChatEvent::ArtifactContent {
            id: "artifact_1".into(),
            content: "print(1)\n".into(),
        }));
        all.extend(p.project(ChatEvent::ArtifactEnd {
            id: "artifact_1".into(),
        }));
        all.extend(p.project(ChatEvent::TextDelta {
            content: "\n---\n\n### 方式二".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        }));
        let text = openai_content_deltas(&all);
        assert!(
            text.contains("```python\nprint(1)\n```\n"),
            "expected restored fence, got {text:?}"
        );
        assert!(text.contains("分布："));
        assert!(text.contains("方式二"));
    }

    #[test]
    fn openai_skips_create_file_html_artifacts() {
        let mut p = CompatProjector::openai_chat("c".into(), "m".into(), 1, None);
        let mut all = Vec::new();
        all.extend(p.project(ChatEvent::ArtifactStart {
            id: "file-abc".into(),
            artifact_type: "html".into(),
            language: Some("html".into()),
            title: Some("index.html".into()),
            fence_len: 3,
        }));
        all.extend(p.project(ChatEvent::ArtifactContent {
            id: "file-abc".into(),
            content: "<html></html>".into(),
        }));
        all.extend(p.project(ChatEvent::ArtifactEnd {
            id: "file-abc".into(),
        }));
        let text = openai_content_deltas(&all);
        assert!(
            text.is_empty(),
            "file artifacts must not enter content: {text:?}"
        );
    }

    #[test]
    fn openai_emits_raw_html_tag_artifacts() {
        let mut p = CompatProjector::openai_chat("c".into(), "m".into(), 1, None);
        let mut all = Vec::new();
        all.extend(p.project(ChatEvent::ArtifactStart {
            id: "artifact_2".into(),
            artifact_type: "html".into(),
            language: None,
            title: None,
            fence_len: 3,
        }));
        all.extend(p.project(ChatEvent::ArtifactContent {
            id: "artifact_2".into(),
            content: "<html>hi</html>".into(),
        }));
        all.extend(p.project(ChatEvent::ArtifactEnd {
            id: "artifact_2".into(),
        }));
        let text = openai_content_deltas(&all);
        assert_eq!(text, "<html>hi</html>");
    }

    #[test]
    fn openai_keeps_kjson_md_and_plain_fences_in_last_message() {
        let mut p = CompatProjector::openai_chat("c".into(), "m".into(), 1, None);
        let mut all = Vec::new();
        all.extend(p.project(ChatEvent::TextDelta {
            content: "说明：\n\n".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        }));
        for (id, lang, body) in [
            ("a1", "kjson", "{\n  \"a\": 1\n}\n"),
            ("a2", "md", "# 标题\n"),
            ("a3", "json", "{\"b\":2}\n"),
        ] {
            all.extend(p.project(ChatEvent::ArtifactStart {
                id: id.into(),
                artifact_type: "code".into(),
                language: Some(lang.into()),
                title: Some(lang.into()),
                fence_len: 3,
            }));
            all.extend(p.project(ChatEvent::ArtifactContent {
                id: id.into(),
                content: body.into(),
            }));
            all.extend(p.project(ChatEvent::ArtifactEnd { id: id.into() }));
        }
        let text = openai_content_deltas(&all);
        assert!(text.contains("```kjson\n{\n  \"a\": 1\n}\n```\n"), "{text}");
        assert!(text.contains("```md\n# 标题\n```\n"), "{text}");
        assert!(text.contains("```json\n{\"b\":2}\n```\n"), "{text}");
        assert!(text.contains("说明："), "{text}");
    }

    #[test]
    fn openai_stream_done_carries_full_last_answer_markdown() {
        let mut p = CompatProjector::openai_chat("c".into(), "m".into(), 1, None);
        let mut all = Vec::new();
        all.extend(p.project(ChatEvent::TextDelta {
            content: "# 标题\n\n".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        }));
        all.extend(p.project(ChatEvent::ArtifactStart {
            id: "a1".into(),
            artifact_type: "code".into(),
            language: Some("kjson".into()),
            title: Some("kjson".into()),
            fence_len: 3,
        }));
        all.extend(p.project(ChatEvent::ArtifactContent {
            id: "a1".into(),
            content: "{\"x\":1}\n".into(),
        }));
        all.extend(p.project(ChatEvent::ArtifactEnd { id: "a1".into() }));
        all.extend(p.project(ChatEvent::Done {
            tokens: 1,
            tool_calls: 0,
            session_id: "s".into(),
            stop_reason: Some("stopped".into()),
            message: None,
            message_id: None,
            explained_by_event_id: None,
            elapsed_ms: None,
        }));
        let deltas = openai_content_deltas(&all);
        assert!(deltas.contains("# 标题"), "{deltas}");
        assert!(deltas.contains("```kjson\n{\"x\":1}\n```\n"), "{deltas}");

        let finish = all
            .iter()
            .rev()
            .find(|c| c.data.contains("finish_reason"))
            .expect("finish chunk");
        let v: Value = serde_json::from_str(&finish.data).unwrap();
        let msg = v
            .pointer("/choices/0/message/content")
            .and_then(|x| x.as_str());
        assert_eq!(
            msg,
            Some("# 标题\n\n```kjson\n{\"x\":1}\n```\n"),
            "{}",
            finish.data
        );
    }

    const SAMPLE_RATE_LIMIT_RAW: &str = r#"{"error":{"code":null,"message":"command: You've reached your weekly usage limit for your plan. Your limit resets at 2026-12-02T10:20:24.878Z. Please wait for the window to reset or upgrade your plan to continue.","param":null,"type":"rate_limit_error"}}"#;

    fn sample_done(stop_reason: Option<&str>, message: Option<&str>) -> ChatEvent {
        ChatEvent::Done {
            tokens: 0,
            tool_calls: 0,
            session_id: "sess-1".into(),
            stop_reason: stop_reason.map(str::to_string),
            message: message.map(str::to_string),
            message_id: None,
            explained_by_event_id: None,
            elapsed_ms: None,
        }
    }

    fn sample_rate_limited(auto_resuming: bool, server_message: Option<&str>) -> ChatEvent {
        ChatEvent::RateLimited {
            reset_at_display: String::new(),
            reset_label: String::new(),
            secs_until_reset: None,
            auto_resuming,
            server_message: server_message.map(str::to_string),
            message_id: None,
            event_id: None,
        }
    }

    fn anthropic_text_deltas(chunks: &[SseChunk]) -> String {
        let mut out = String::new();
        for c in chunks {
            let Ok(v) = serde_json::from_str::<Value>(&c.data) else {
                continue;
            };
            if v.pointer("/delta/type").and_then(|x| x.as_str()) == Some("text_delta") {
                if let Some(s) = v.pointer("/delta/text").and_then(|x| x.as_str()) {
                    out.push_str(s);
                }
            }
        }
        out
    }

    fn responses_text_deltas(chunks: &[SseChunk]) -> String {
        let mut out = String::new();
        for c in chunks {
            let Ok(v) = serde_json::from_str::<Value>(&c.data) else {
                continue;
            };
            if v.get("type").and_then(|x| x.as_str()) == Some("response.output_text.delta") {
                if let Some(s) = v.get("delta").and_then(|x| x.as_str()) {
                    out.push_str(s);
                }
            }
        }
        out
    }

    #[test]
    fn openai_stream_surfaces_rate_limit_pause_and_guidance() {
        let mut p = CompatProjector::openai_chat("c".into(), "m".into(), 1, Some("u1".into()));
        let mut all = Vec::new();
        all.extend(p.project(sample_rate_limited(false, Some(SAMPLE_RATE_LIMIT_RAW))));
        all.extend(p.project(sample_done(Some("rate_limited"), None)));

        let expected = format!("{SAMPLE_RATE_LIMIT_RAW}\n\n{COMPAT_ERROR_GUIDANCE}");
        let deltas = openai_content_deltas(&all);
        assert_eq!(deltas, expected);

        let finish = all
            .iter()
            .rev()
            .find(|c| {
                c.data.contains("finish_reason") && !c.data.contains("\"finish_reason\":null")
            })
            .expect("finish chunk");
        let v: Value = serde_json::from_str(&finish.data).unwrap();
        assert_eq!(
            v.pointer("/choices/0/message/content")
                .and_then(|x| x.as_str()),
            Some(expected.as_str())
        );
        assert_eq!(all.last().map(|c| c.data.as_str()), Some("[DONE]"));
        assert_eq!(
            all.iter().filter(|c| c.data == "[DONE]").count(),
            1,
            "must emit [DONE] exactly once"
        );
    }

    #[test]
    fn responses_stream_surfaces_rate_limit_and_provider_error_with_guidance() {
        // 限流暂停场景
        let mut p =
            CompatProjector::openai_responses("resp-1".into(), "m".into(), 1, Some("u1".into()));
        let mut all = Vec::new();
        all.extend(p.project(sample_rate_limited(false, Some(SAMPLE_RATE_LIMIT_RAW))));
        all.extend(p.project(sample_done(Some("rate_limited"), None)));

        let expected = format!("{SAMPLE_RATE_LIMIT_RAW}\n\n{COMPAT_ERROR_GUIDANCE}");
        assert_eq!(responses_text_deltas(&all), expected);
        let completed = all
            .iter()
            .find(|c| c.event.as_deref() == Some("response.completed"))
            .expect("response.completed");
        let v: Value = serde_json::from_str(&completed.data).unwrap();
        assert_eq!(
            v.pointer("/response/output_text").and_then(|x| x.as_str()),
            Some(expected.as_str())
        );
        assert_eq!(
            v.pointer("/response/output/0/content/0/text")
                .and_then(|x| x.as_str()),
            Some(expected.as_str())
        );
        assert_eq!(
            v.pointer("/response/jeikcode/stop_reason")
                .and_then(|x| x.as_str()),
            Some("rate_limited")
        );

        // ProviderError（ChatRuntimeProjector 通过 SystemNotice + Done(provider_error) 投递）
        let mut p2 = CompatProjector::openai_responses("resp-2".into(), "m".into(), 1, None);
        let mut all2 = Vec::new();
        all2.extend(p2.project(ChatEvent::SystemNotice {
            session_id: "sess-1".into(),
            event_id: "err-open:1:r1".into(),
            part_id: "err-open:1:r1:1:notice".into(),
            kind: jeikcode_kernel::event::NoticeKind::Error,
            severity: jeikcode_kernel::event::NoticeSeverity::Error,
            status: jeikcode_kernel::event::NoticeStatus::Settled,
            revision: 1,
            text: "HTTP 401 Unauthorized".into(),
            anchor_message_id: None,
            anchor_part_id: None,
            created_at: None,
        }));
        all2.extend(p2.project(sample_done(
            Some("provider_error"),
            Some("HTTP 401 Unauthorized"),
        )));
        let expected2 = format!("HTTP 401 Unauthorized\n\n{COMPAT_ERROR_GUIDANCE}");
        assert_eq!(responses_text_deltas(&all2), expected2);
    }

    #[test]
    fn anthropic_stream_surfaces_rate_limit_and_closes_prior_blocks() {
        let mut p = CompatProjector::anthropic("msg-1".into(), "m".into(), Some("u1".into()));
        let mut all = Vec::new();
        all.extend(p.project(sample_rate_limited(false, Some(SAMPLE_RATE_LIMIT_RAW))));
        all.extend(p.project(sample_done(Some("rate_limited"), None)));

        let expected = format!("{SAMPLE_RATE_LIMIT_RAW}\n\n{COMPAT_ERROR_GUIDANCE}");
        assert_eq!(anthropic_text_deltas(&all), expected);
        assert!(all
            .iter()
            .any(|c| c.event.as_deref() == Some("message_stop")));

        // 思考块 + 工具调用块尚未关闭时触发报错：必须先补发 content_block_stop 再开启 text 块
        let mut p2 = CompatProjector::anthropic("msg-2".into(), "m".into(), None);
        let mut all2 = Vec::new();
        all2.extend(p2.project(ChatEvent::ReasoningDelta {
            content: "thinking".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        }));
        all2.extend(p2.project(ChatEvent::ToolCallStarted {
            id: "toolu_1".into(),
            name: "bash".into(),
            arguments: "{}".into(),
            message_id: None,
        }));
        all2.extend(p2.project(ChatEvent::Error {
            message: "connection reset".into(),
            message_id: None,
            event_id: None,
        }));

        let expected2 = format!("connection reset\n\n{COMPAT_ERROR_GUIDANCE}");
        assert_eq!(anthropic_text_deltas(&all2), expected2);
        let starts = all2
            .iter()
            .filter(|c| c.event.as_deref() == Some("content_block_start"))
            .count();
        let stops = all2
            .iter()
            .filter(|c| c.event.as_deref() == Some("content_block_stop"))
            .count();
        assert_eq!(
            starts, stops,
            "every opened Anthropic block must be stopped"
        );
    }

    #[test]
    fn auto_resuming_rate_limit_recovery_emits_no_error() {
        for format in [
            WireFormat::OpenAiChat,
            WireFormat::OpenAiResponses,
            WireFormat::Anthropic,
        ] {
            let mut p = CompatProjector::new(format, "id-1".into(), "m".into(), 1, None);
            let mut all = Vec::new();
            all.extend(p.project(sample_rate_limited(true, None)));
            all.extend(p.project(ChatEvent::TextDelta {
                content: "连通".into(),
                message_id: None,
                part_id: None,
                part_seq: None,
                part_rev: None,
            }));
            all.extend(p.project(sample_done(Some("stopped"), None)));

            let joined = match format {
                WireFormat::OpenAiChat => openai_content_deltas(&all),
                WireFormat::OpenAiResponses => responses_text_deltas(&all),
                WireFormat::Anthropic => anthropic_text_deltas(&all),
            };
            assert_eq!(joined, "连通", "format={format:?}");
            assert!(!joined.contains(COMPAT_ERROR_GUIDANCE));
        }
    }

    #[test]
    fn partial_text_preserved_before_error_across_all_stream_formats() {
        for format in [
            WireFormat::OpenAiChat,
            WireFormat::OpenAiResponses,
            WireFormat::Anthropic,
        ] {
            let mut p = CompatProjector::new(format, "id-2".into(), "m".into(), 1, None);
            let mut all = Vec::new();
            all.extend(p.project(ChatEvent::TextDelta {
                content: "partial".into(),
                message_id: None,
                part_id: None,
                part_seq: None,
                part_rev: None,
            }));
            all.extend(p.project(sample_done(Some("provider_error"), Some("HTTP 502"))));

            let joined = match format {
                WireFormat::OpenAiChat => openai_content_deltas(&all),
                WireFormat::OpenAiResponses => responses_text_deltas(&all),
                WireFormat::Anthropic => anthropic_text_deltas(&all),
            };
            let expected = format!("partial\n\nHTTP 502\n\n{COMPAT_ERROR_GUIDANCE}");
            assert_eq!(joined, expected, "format={format:?}");
        }
    }

    #[test]
    fn policy_denied_and_abrupt_stream_close_and_cancelled_dedup() {
        // policy_denied：仅 SystemNotice(Error) 无 Done.message，仍须输出报错与引导
        let mut p = CompatProjector::openai_chat("c-policy".into(), "m".into(), 1, None);
        let mut all = Vec::new();
        all.extend(p.project(ChatEvent::SystemNotice {
            session_id: "sess-1".into(),
            event_id: "err-policy:1".into(),
            part_id: "err-policy:1:1:notice".into(),
            kind: jeikcode_kernel::event::NoticeKind::Error,
            severity: jeikcode_kernel::event::NoticeSeverity::Error,
            status: jeikcode_kernel::event::NoticeStatus::Settled,
            revision: 1,
            text: "policy denied".into(),
            anchor_message_id: None,
            anchor_part_id: None,
            created_at: None,
        }));
        all.extend(p.project(sample_done(Some("policy_denied"), None)));
        assert_eq!(
            openai_content_deltas(&all),
            format!("policy denied\n\n{COMPAT_ERROR_GUIDANCE}")
        );

        // 流未收终态即意外关闭时，finish_if_closed_abruptly 必须兜底补全报错与终态帧
        let mut abrupt = CompatProjector::openai_chat("c-abrupt".into(), "m".into(), 1, None);
        let tail = abrupt.finish_if_closed_abruptly();
        assert!(openai_content_deltas(&tail).contains(COMPAT_ERROR_GUIDANCE));
        assert_eq!(tail.last().map(|c| c.data.as_str()), Some("[DONE]"));

        // Done(cancelled) 后紧跟 Stopped 时，绝不重复发射 [DONE]
        let mut cancel_p = CompatProjector::openai_chat("c-cancel".into(), "m".into(), 1, None);
        let mut c_all = Vec::new();
        c_all.extend(cancel_p.project(sample_done(Some("cancelled"), None)));
        c_all.extend(cancel_p.project(ChatEvent::Stopped));
        assert_eq!(c_all.iter().filter(|c| c.data == "[DONE]").count(), 1);

        // 无任何输出即被 Stopped 中断时，三端均应返回明确中断提示，避免静默空回复
        let mut empty_openai = CompatProjector::openai_chat("c-stop".into(), "m".into(), 1, None);
        let stop_openai = empty_openai.project(ChatEvent::Stopped);
        assert!(openai_content_deltas(&stop_openai).contains("interrupted before producing output"));

        let mut partial_anthropic = CompatProjector::anthropic("c-part".into(), "m".into(), None);
        let _ = partial_anthropic.project(ChatEvent::TextDelta {
            content: "half answer".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        });
        let stop_partial = partial_anthropic.project(ChatEvent::Stopped);
        let joined: String = stop_partial.iter().map(|c| c.data.as_str()).collect();
        assert!(joined.contains("half answer"));
        assert!(!joined.contains("interrupted before producing output"));
    }
}
