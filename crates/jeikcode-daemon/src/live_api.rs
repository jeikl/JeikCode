//! daemon `/live` transport and the shared `/chat` turn-construction helpers.

// This module runs IN the TUI process under `/webui`, so any write to the real
// stdout/stderr corrupts the terminal — diagnostics MUST use the file-sink
// `ctrace!`. These denies catch the common console-print forms when clippy runs;
// the `no_console_prints_in_live_path` test is the always-on backstop (clippy is
// not currently wired into CI). Inert (not an error) under a plain `cargo build`.
#![deny(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use jeikcode_capabilities::mcp::McpRegistry;
use jeikcode_capabilities::tools::PermissionDecision;
use jeikcode_coding::runtime::{CodingRuntimeEvent, CompactionCompletion};
use jeikcode_config::config::Config;
use jeikcode_kernel::message::{ImageContent, Message as KernelMessage, SessionSnapshot};
use tokio::sync::{broadcast, mpsc, Mutex};
use tokio_util::sync::CancellationToken;

#[cfg(test)]
use std::sync::OnceLock;

/// One `/sync` live-wire SSE payload.
///
/// Every frame carries an explicit `replay` boolean. `true` marks a frame from
/// the snapshot/replay head — the WebUI must merge it idempotently. `false` is
/// a true live delta and must be painted verbatim. The explicit false matters:
/// clients must never infer replay from `seq` presence, because live frames now
/// carry the same session seq (that heuristic moved live steers to an old anchor).
fn live_wire_frame_json<W: serde::Serialize>(wire: &W, replay: bool) -> String {
    let mut val = match serde_json::to_value(wire) {
        Ok(val) => val,
        Err(error) => {
            crate::ctrace!(
                "LIVE",
                "live_stream: serde_json serialization failed: {error}"
            );
            serde_json::json!({
                "type": "error",
                "message": format!("live event serialization failed: {error}"),
            })
        }
    };
    if let serde_json::Value::Object(ref mut map) = val {
        map.insert("replay".to_string(), serde_json::Value::Bool(replay));
    }
    serde_json::to_string(&val).unwrap_or_default()
}

#[cfg(test)]
mod live_wire_replay_flag_tests {
    use super::live_wire_frame_json;

    #[test]
    fn every_live_frame_carries_an_explicit_replay_boolean() {
        let wire = serde_json::json!({ "type": "steered", "inputs": [] });
        let live: serde_json::Value =
            serde_json::from_str(&live_wire_frame_json(&wire, false)).unwrap();
        assert_eq!(live["replay"], serde_json::Value::Bool(false));
        let replay: serde_json::Value =
            serde_json::from_str(&live_wire_frame_json(&wire, true)).unwrap();
        assert_eq!(replay["replay"], serde_json::Value::Bool(true));
    }
}

/// Truncate a value for the file-sink diagnostic log at a char boundary (CJK-safe).
fn log_truncate_live(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_string();
    }
    let mut out = String::with_capacity(max + 3);
    for ch in value.chars().take(max) {
        out.push(ch);
    }
    out.push('…');
    out
}

pub(crate) use crate::approval_mode::ApprovalMode;

pub(crate) fn fallback_approval_decision(mode: ApprovalMode) -> PermissionDecision {
    match mode {
        // AcceptEdits auto-approval is implemented by WriteApprovalGate. Any
        // request that still reaches the driver requires a real approver
        // (for example bash or a sensitive path), so missing responders must
        // fail closed.
        ApprovalMode::AcceptEdits | ApprovalMode::Plan => PermissionDecision::Deny,
        ApprovalMode::Build | ApprovalMode::Auto => PermissionDecision::AllowOnce,
    }
}

/// Web/TUI 共同显示并下发给 Coding Runtime 的审批模式。
/// 进程生命周期默认：每次显式模式切换都会更新；重启后回到 Build，除非系统设置指定全局。
static LIVE_APPROVAL_MODE: StdMutex<ApprovalMode> = StdMutex::new(ApprovalMode::Build);

/// 按 session_id 隔离记录的审批模式表；未单独配置的会话回退到 `LIVE_APPROVAL_MODE`。
static SESSION_APPROVAL_MODES: StdMutex<Option<HashMap<String, ApprovalMode>>> =
    StdMutex::new(None);

/// 已知磁盘上也没有持久化模式的会话（负缓存）。避免会话列表逐行渲染时反复
/// 扫描会话目录做无意义的磁盘回填。`live_set_session_approval_mode` 会清除对应项。
static SESSION_APPROVAL_MODE_MISSES: std::sync::LazyLock<
    StdMutex<std::collections::HashSet<String>>,
> = std::sync::LazyLock::new(|| StdMutex::new(std::collections::HashSet::new()));

/// 全局模式开关（默认关闭）。
///
/// 开启后 **所有会话** 统一使用 `LIVE_APPROVAL_MODE`，各自记录的会话级模式暂时忽略；
/// 关闭后各会话恢复自己的模式。只影响交互式会话（WebUI / TUI），
/// `/v1/*` 等 API 端点始终由 `force_approval_mode` 决定，与本开关无关。
static GLOBAL_APPROVAL_OVERRIDE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 全局模式开关当前是否开启。
pub(crate) fn live_global_mode_enabled() -> bool {
    GLOBAL_APPROVAL_OVERRIDE.load(std::sync::atomic::Ordering::Acquire)
}

/// 切换全局模式开关。`mode` 提供时同时把该模式设为全局模式。
pub(crate) fn live_set_global_mode_enabled(enabled: bool, mode: Option<ApprovalMode>) {
    GLOBAL_APPROVAL_OVERRIDE.store(enabled, std::sync::atomic::Ordering::Release);
    if let Some(mode) = mode {
        *LIVE_APPROVAL_MODE.lock().unwrap_or_else(|e| e.into_inner()) = mode;
    }
}

/// 读取当前全局生效的审批模式。`pub(crate)` 以便 `/chat` 路径（非 sync webui）也据此
/// 选择 PermissionDecider——否则模式 pill 只在 sync 模式生效。
pub(crate) fn live_current_approval_mode() -> ApprovalMode {
    *LIVE_APPROVAL_MODE.lock().unwrap_or_else(|e| e.into_inner())
}

/// 读取指定 session 的审批模式；若未单独指定则回退到全局默认模式。
///
/// 性能：内存命中为 O(1)；磁盘回填只做一次（命中后写入内存，未命中则记入
/// 负缓存，避免会话列表逐行渲染时反复扫描会话目录）。
pub(crate) fn live_session_approval_mode(session_id: Option<&str>) -> ApprovalMode {
    // 全局开关开启：所有会话统一跟随全局模式，忽略会话级记录。
    if live_global_mode_enabled() {
        return live_current_approval_mode();
    }
    let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return live_current_approval_mode();
    };
    if let Some(mode) = cached_session_approval_mode(sid) {
        return mode;
    }
    if session_approval_mode_known_absent(sid) {
        return live_current_approval_mode();
    }
    // 磁盘回填需要定位会话所属项目桶（仅首次、且不在列表热路径上）。
    let resolved = crate::resolve_session_by_id(sid).ok().flatten();
    let Some(resolved) = resolved else {
        mark_session_approval_mode_absent(sid);
        return live_current_approval_mode();
    };
    let manager =
        jeikcode_capabilities::session::SessionManager::for_project(&resolved.meta.working_dir);
    if let Ok(meta) = manager.read_meta(sid) {
        if let Some(mode) = parse_approval_mode_wire(meta.approval_mode.as_deref()) {
            remember_session_approval_mode(sid, mode);
            return mode;
        }
    }
    mark_session_approval_mode_absent(sid);
    live_current_approval_mode()
}

pub(crate) fn parse_approval_mode_wire(raw: Option<&str>) -> Option<ApprovalMode> {
    match raw?.trim().to_ascii_lowercase().as_str() {
        "build" => Some(ApprovalMode::Build),
        "accept_edits" => Some(ApprovalMode::AcceptEdits),
        "bypass" | "auto" => Some(ApprovalMode::Auto),
        "plan" => Some(ApprovalMode::Plan),
        _ => None,
    }
}

/// 已知 working_dir 时的会话模式解析：只读该会话的 meta，不做任何目录扫描。
fn live_session_approval_mode_in_dir(working_dir: &Path, session_id: &str) -> ApprovalMode {
    if live_global_mode_enabled() {
        return live_current_approval_mode();
    }
    if let Some(mode) = cached_session_approval_mode(session_id) {
        return mode;
    }
    if session_approval_mode_known_absent(session_id) {
        return live_current_approval_mode();
    }
    let manager = jeikcode_capabilities::session::SessionManager::for_project(working_dir);
    if let Ok(meta) = manager.read_meta(session_id) {
        if let Some(mode) = parse_approval_mode_wire(meta.approval_mode.as_deref()) {
            remember_session_approval_mode(session_id, mode);
            return mode;
        }
    }
    mark_session_approval_mode_absent(session_id);
    live_current_approval_mode()
}

/// Asynchronous version of [`live_session_approval_mode`] for async request handlers:
/// checks memory cache first and offloads disk backfill (`resolve_session_by_id` +
/// `read_meta`) onto `spawn_blocking`.
pub(crate) async fn live_session_approval_mode_async(session_id: Option<&str>) -> ApprovalMode {
    if live_global_mode_enabled() {
        return live_current_approval_mode();
    }
    let Some(sid) = session_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return live_current_approval_mode();
    };
    if let Some(mode) = cached_session_approval_mode(&sid) {
        return mode;
    }
    if session_approval_mode_known_absent(&sid) {
        return live_current_approval_mode();
    }
    crate::spawn_blocking_isolated(move || live_session_approval_mode(Some(&sid)))
        .await
        .unwrap_or_else(|_| live_current_approval_mode())
}

/// Asynchronous version of [`live_session_approval_mode_in_dir`] for async handlers:
/// avoids reading session metadata synchronously on Tokio worker threads.
async fn live_session_approval_mode_in_dir_async(
    working_dir: std::path::PathBuf,
    session_id: String,
) -> ApprovalMode {
    if live_global_mode_enabled() {
        return live_current_approval_mode();
    }
    if let Some(mode) = cached_session_approval_mode(&session_id) {
        return mode;
    }
    if session_approval_mode_known_absent(&session_id) {
        return live_current_approval_mode();
    }
    crate::spawn_blocking_isolated(move || {
        live_session_approval_mode_in_dir(&working_dir, &session_id)
    })
    .await
    .unwrap_or_else(|_| live_current_approval_mode())
}

fn cached_session_approval_mode(sid: &str) -> Option<ApprovalMode> {
    let guard = SESSION_APPROVAL_MODES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.as_ref().and_then(|map| map.get(sid).copied())
}

/// 仅查内存热态（不触及磁盘）：供会话列表/增量行等热路径使用。
pub(crate) fn live_session_approval_mode_cached(session_id: Option<&str>) -> Option<ApprovalMode> {
    // 全局开关开启时没有“会话级真相”：返回 None 让调用方落到全局模式，
    // 否则旧的会话级缓存会反向覆盖全局选择。
    if live_global_mode_enabled() {
        return None;
    }
    session_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(cached_session_approval_mode)
}

/// 一个会话在 UI 上应该显示的审批模式线格值。
///
/// 全局开关优先：开启时任何会话行/详情都必须报全局值，否则客户端冷启动会
/// 从磁盘读到**自己原来的旧模式**，短暂闪回后再被广播纠正。
/// 关闭时：磁盘记录 > 内存热态 > 进程默认。
pub(crate) fn live_display_approval_mode_wire(session_id: &str, meta_mode: Option<&str>) -> String {
    if live_global_mode_enabled() {
        return live_current_approval_mode().wire().to_string();
    }
    parse_approval_mode_wire(meta_mode)
        .or_else(|| live_session_approval_mode_cached(Some(session_id)))
        .unwrap_or_else(live_current_approval_mode)
        .wire()
        .to_string()
}

fn remember_session_approval_mode(sid: &str, mode: ApprovalMode) {
    let mut guard = SESSION_APPROVAL_MODES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard
        .get_or_insert_with(HashMap::new)
        .insert(sid.to_string(), mode);
    if let Ok(mut misses) = SESSION_APPROVAL_MODE_MISSES.lock() {
        misses.remove(sid);
    }
}

fn session_approval_mode_known_absent(sid: &str) -> bool {
    SESSION_APPROVAL_MODE_MISSES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(sid)
}

fn mark_session_approval_mode_absent(sid: &str) {
    SESSION_APPROVAL_MODE_MISSES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(sid.to_string());
}

/// Force the process-wide live approval mode (used by `serve --yolo` → Auto).
pub(crate) fn live_set_approval_mode(mode: ApprovalMode) {
    *LIVE_APPROVAL_MODE.lock().unwrap_or_else(|e| e.into_inner()) = mode;
}

/// 设置指定 session 的审批模式，并同步更新进程生命周期默认。
///
/// 会话切换只写内存：不写 `desktop-settings.json`，因此 daemon 重启后仍按
/// 系统设置（未显式设置则 Build）启动；但在当前进程内，新会话、无 session 的
/// `/approval_mode` 和未单独记录的会话都会继承最后一次显式选择。
pub(crate) fn live_set_session_approval_mode(session_id: Option<&str>, mode: ApprovalMode) {
    if let Some(sid) = session_id.filter(|s| !s.trim().is_empty()) {
        remember_session_approval_mode(sid.trim(), mode);
    }
    *LIVE_APPROVAL_MODE.lock().unwrap_or_else(|e| e.into_inner()) = mode;
}

/// 清除指定 session 的隔离审批模式记录（在会话删除时释放内存）。
pub(crate) fn live_clear_session_approval_mode(session_id: &str) {
    let sid = session_id.trim();
    if !sid.is_empty() {
        let mut guard = SESSION_APPROVAL_MODES
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(map) = guard.as_mut() {
            map.remove(sid);
        }
        drop(guard);
        SESSION_APPROVAL_MODE_MISSES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(sid);
    }
}

/// Format a `request_user_input` payload as a user-visible final answer so API
/// clients can reply in the **next** message (A/B/C/D or free text) instead of
/// hanging on a modal. Used when the tool is unmounted (YOLO) or no UI responder
/// is available.
pub(crate) fn format_user_input_as_final_answer(payload: &serde_json::Value) -> String {
    fn one_question(q: &serde_json::Value, index: Option<usize>) -> String {
        let header = q
            .get("header")
            .and_then(|v| v.as_str())
            .unwrap_or("需要你的确认");
        let question = q.get("question").and_then(|v| v.as_str()).unwrap_or("");
        let mut out = String::new();
        if let Some(i) = index {
            out.push_str(&format!("### 问题 {}\n", i + 1));
        }
        if !header.is_empty() {
            out.push_str(&format!("**{header}**\n\n"));
        }
        if !question.is_empty() {
            out.push_str(question);
            out.push_str("\n\n");
        }
        if let Some(opts) = q.get("options").and_then(|o| o.as_array()) {
            const LETTERS: &[&str] = &["A", "B", "C", "D", "E", "F", "G", "H"];
            for (i, opt) in opts.iter().enumerate() {
                let letter = LETTERS.get(i).copied().unwrap_or("?");
                let label = opt
                    .get("label")
                    .and_then(|v| v.as_str())
                    .or_else(|| opt.get("id").and_then(|v| v.as_str()))
                    .or_else(|| opt.as_str())
                    .unwrap_or("(选项)");
                let desc = opt
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if desc.is_empty() {
                    out.push_str(&format!("- **{letter}.** {label}\n"));
                } else {
                    out.push_str(&format!("- **{letter}.** {label} — {desc}\n"));
                }
            }
            out.push('\n');
        }
        out
    }

    let mut body = String::from(
        "【需要你的回复才能继续】\n\n当前为自动化/API 模式，无法弹出确认框。请阅读下方问题后，**再发一条消息**回复选项字母（如 `A`）或你的选择说明。\n\n",
    );

    if let Some(questions) = payload.get("questions").and_then(|q| q.as_array()) {
        if questions.is_empty() {
            body.push_str(&one_question(payload, None));
        } else if questions.len() == 1 {
            body.push_str(&one_question(&questions[0], None));
        } else {
            for (i, q) in questions.iter().enumerate() {
                body.push_str(&one_question(q, Some(i)));
                body.push('\n');
            }
        }
    } else {
        body.push_str(&one_question(payload, None));
    }

    body.push_str("---\n请直接回复本会话（同一 `user`）继续。");
    body
}

/// Build a `declined: true` tool response for residual `request_user_input`.
/// Batch payloads (`questions` array len > 1) use `{ responses: [...] }`;
/// single-question payloads use the flat `UserInputResponse` shape.
pub(crate) fn residual_user_input_decline(
    payload: &serde_json::Value,
    handoff: &str,
) -> serde_json::Value {
    let one = serde_json::json!({
        "declined": true,
        "selected": [],
        "text": handoff,
    });
    if let Some(qs) = payload.get("questions").and_then(|q| q.as_array()) {
        if qs.len() > 1 {
            let responses: Vec<serde_json::Value> = qs.iter().map(|_| one.clone()).collect();
            return serde_json::json!({ "responses": responses });
        }
    }
    one
}

fn native_runtime_mode(mode: ApprovalMode) -> jeikcode_coding::RuntimeMode {
    match mode {
        ApprovalMode::Plan => jeikcode_coding::RuntimeMode::Plan,
        ApprovalMode::Auto => jeikcode_coding::RuntimeMode::Auto,
        ApprovalMode::AcceptEdits => jeikcode_coding::RuntimeMode::AcceptEdits,
        ApprovalMode::Build => jeikcode_coding::RuntimeMode::Build,
    }
}

/// 当前审批模式的线格字符串（"build" / "accept_edits" / "bypass" / "plan"），
/// 供 Snapshot / 广播使用。
fn live_current_mode_wire() -> String {
    live_current_approval_mode().wire().to_string()
}

/// Coding Runtime 是工作目录的唯一运行时所有者；未绑定时使用 daemon 项目状态。
fn live_current_working_dir(fallback: &Path) -> std::path::PathBuf {
    crate::native_live::binding()
        .map(|binding| binding.working_dir)
        .unwrap_or_else(|_| fallback.to_path_buf())
}

/// Event source for one `/chat` turn. Owned runtimes expose the native event
/// receiver. Observed unique runtimes (TUI / another tab already holds the
/// lease) fan out through the session registry — this view never acquires a
/// second storage lock and never shuts the shared handle down.
enum ChatTurnEventSource {
    Owned(jeikcode_coding::CodingRuntimeEvents),
    Observed {
        session_id: String,
        rx: tokio::sync::broadcast::Receiver<jeikcode_coding::SequencedSessionEvent>,
        last_sequence: Option<u64>,
        replay: std::collections::VecDeque<jeikcode_coding::SequencedSessionEvent>,
    },
}

impl ChatTurnEventSource {
    fn observed(
        session_id: String,
        rx: tokio::sync::broadcast::Receiver<jeikcode_coding::SequencedSessionEvent>,
        initial_replay: &[jeikcode_coding::SequencedSessionEvent],
    ) -> Self {
        // Pre-subscription journal entries are not part of this new turn's
        // driver stream; remember the watermark so a later broadcast lag can
        // replay only genuinely missing events.
        let last_sequence = initial_replay.iter().map(|e| e.sequence).max();
        Self::Observed {
            session_id,
            rx,
            last_sequence,
            replay: std::collections::VecDeque::new(),
        }
    }

    fn refill_observed_replay(
        session_id: &str,
        last_sequence: &mut Option<u64>,
        replay: &mut std::collections::VecDeque<jeikcode_coding::SequencedSessionEvent>,
    ) {
        let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
        let mut missing: Vec<_> = reg
            .replay_events(&session_id.to_string())
            .into_iter()
            .filter(|event| last_sequence.is_none_or(|seq| event.sequence > seq))
            .collect();
        missing.sort_by_key(|event| event.sequence);
        for event in missing {
            if last_sequence.is_some_and(|seq| event.sequence <= seq) {
                continue;
            }
            replay.push_back(event);
        }
    }

    fn pop_observed_runtime(
        last_sequence: &mut Option<u64>,
        replay: &mut std::collections::VecDeque<jeikcode_coding::SequencedSessionEvent>,
    ) -> Option<Option<CodingRuntimeEvent>> {
        let Some(sequenced) = replay.pop_front() else {
            return None;
        };
        if last_sequence.is_some_and(|seq| sequenced.sequence <= seq) {
            return Some(None);
        }
        *last_sequence = Some(sequenced.sequence);
        Some(sequenced.runtime)
    }

    async fn recv(&mut self) -> Option<CodingRuntimeEvent> {
        match self {
            Self::Owned(rx) => rx.recv().await.map(|envelope| envelope.event),
            Self::Observed {
                session_id,
                rx,
                last_sequence,
                replay,
            } => loop {
                if let Some(runtime) = Self::pop_observed_runtime(last_sequence, replay) {
                    if let Some(event) = runtime {
                        return Some(event);
                    }
                    continue;
                }
                match rx.recv().await {
                    Ok(sequenced) => {
                        if last_sequence.is_some_and(|seq| sequenced.sequence <= seq) {
                            continue;
                        }
                        *last_sequence = Some(sequenced.sequence);
                        if let Some(event) = sequenced.runtime {
                            return Some(event);
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        Self::refill_observed_replay(session_id, last_sequence, replay);
                    }
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            },
        }
    }

    fn try_recv(&mut self) -> Option<CodingRuntimeEvent> {
        match self {
            Self::Owned(rx) => rx.try_recv().ok().map(|envelope| envelope.event),
            Self::Observed {
                session_id,
                rx,
                last_sequence,
                replay,
            } => loop {
                if let Some(runtime) = Self::pop_observed_runtime(last_sequence, replay) {
                    if let Some(event) = runtime {
                        return Some(event);
                    }
                    continue;
                }
                match rx.try_recv() {
                    Ok(sequenced) => {
                        if last_sequence.is_some_and(|seq| sequenced.sequence <= seq) {
                            continue;
                        }
                        *last_sequence = Some(sequenced.sequence);
                        if let Some(event) = sequenced.runtime {
                            return Some(event);
                        }
                    }
                    Err(broadcast::error::TryRecvError::Lagged(_)) => {
                        Self::refill_observed_replay(session_id, last_sequence, replay);
                    }
                    Err(broadcast::error::TryRecvError::Empty)
                    | Err(broadcast::error::TryRecvError::Closed) => return None,
                }
            },
        }
    }
}

struct PreparedChatTurn {
    handle: jeikcode_coding::CodingRuntimeHandle,
    events: ChatTurnEventSource,
    coding_cfg: jeikcode_coding::CodingAgentConfig,
    owned_task: Option<tokio::task::JoinHandle<jeikcode_coding::RuntimeExit>>,
}

/// Cache the freshly started owned runtime's provider/session fingerprint so the
/// next `/chat` turn (or compat endpoint turn) does not needlessly reassemble the
/// provider on every request. Model/effort switches still invalidate the
/// fingerprint through `/live/provider` / `/live/reasoning_effort`.
fn cache_owned_runtime_provider_fingerprint(
    session_id: &str,
    working_dir: &Path,
    provider_name: &str,
) {
    if provider_name.trim().is_empty() {
        return;
    }
    let Ok(config) = Config::load(&Config::default_path()) else {
        return;
    };
    if !config.selection_exists(provider_name) {
        return;
    }
    if let Ok(fingerprint) = crate::native_live::session_provider_fingerprint(
        &config,
        provider_name,
        working_dir,
        Some(session_id),
    ) {
        jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global()
            .set_provider_fingerprint(&session_id.to_string(), Some(fingerprint));
    }
}

fn observe_existing_chat_turn(
    session_id: &str,
    working_dir: PathBuf,
    handle: jeikcode_coding::CodingRuntimeHandle,
    coding_cfg: jeikcode_coding::CodingAgentConfig,
) -> Result<PreparedChatTurn, String> {
    let key = session_id.to_string();
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let _ = reg.open_or_attach(key.clone(), working_dir.clone());
    let _ = reg.bind_handle(&key, handle.clone(), None);
    let (replay, rx) = reg
        .subscribe_or_empty(&key, working_dir, None)
        .map_err(|error| error.to_string())?;
    Ok(PreparedChatTurn {
        handle,
        events: ChatTurnEventSource::observed(session_id.to_string(), rx, &replay),
        coding_cfg,
        owned_task: None,
    })
}

async fn reassemble_observed_provider_if_needed(
    session_id: &str,
    handle: &jeikcode_coding::CodingRuntimeHandle,
    next: &jeikcode_coding::CodingAgentConfig,
) -> Result<(), String> {
    if next.provider_name.is_empty() {
        return Ok(());
    }
    let config = match Config::load(&Config::default_path()) {
        Ok(config) => config,
        Err(_) => return Ok(()),
    };
    if !config.selection_exists(&next.provider_name) {
        return Ok(());
    }
    let requested_fp = match crate::native_live::session_provider_fingerprint(
        &config,
        &next.provider_name,
        &next.working_dir,
        Some(session_id),
    ) {
        Ok(fp) => fp,
        Err(_) => return Ok(()),
    };
    let key = session_id.to_string();
    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let cached_fp = reg.provider_fingerprint(&key);
    let execution = crate::native_live::join_for_provider(Some(session_id)).ok();
    let already = execution
        .as_ref()
        .map(|join| {
            !provider_reload_required(
                &join.binding.provider,
                &join.binding.provider_fingerprint,
                &next.provider_name,
                &requested_fp,
            )
        })
        .or_else(|| cached_fp.map(|fp| fp == requested_fp))
        .unwrap_or(false);
    if already {
        return Ok(());
    }
    // Explicit WebUI model switch (or a /chat body carrying a different
    // provider) must reassemble the unique runtime. Do not spawn a second one.
    match handle.status().phase {
        jeikcode_coding::RuntimePhase::InTurn
        | jeikcode_coding::RuntimePhase::WaitingApproval
        | jeikcode_coding::RuntimePhase::Reconfiguring => {
            return Err("a turn is running; stop it before switching the model".into());
        }
        _ => {}
    }
    handle
        .reassemble_provider(next.clone())
        .await
        .map_err(|error| format!("切换模型失败：{error}"))?;
    reg.set_provider_fingerprint(&key, Some(requested_fp));
    Ok(())
}

async fn prepare_chat_turn_runtime(
    session_id: &str,
    runtime_cfg: jeikcode_coding::CodingRuntimeConfig,
    prefix: SessionSnapshot,
) -> Result<PreparedChatTurn, String> {
    let coding_cfg = crate::kernel_runtime::coding_config_from_runtime(&runtime_cfg);
    let working_dir = runtime_cfg.working_dir.clone();
    if let Some(handle) = crate::native_live::existing_runner_handle(session_id) {
        reassemble_observed_provider_if_needed(session_id, &handle, &coding_cfg).await?;
        return observe_existing_chat_turn(session_id, working_dir, handle, coding_cfg);
    }

    match crate::start_native_runtime_with_session(
        runtime_cfg,
        jeikcode_coding::SessionMode::ExternalSnapshot {
            id: session_id.to_string(),
            snapshot: prefix,
        },
    )
    .await
    {
        Ok((runtime, started_cfg)) => {
            let jeikcode_coding::CodingRuntime {
                handle,
                events,
                task,
                ..
            } = runtime;
            Ok(PreparedChatTurn {
                handle,
                events: ChatTurnEventSource::Owned(events),
                coding_cfg: started_cfg,
                owned_task: Some(task),
            })
        }
        Err(error) if crate::native_live::runtime_start_is_session_in_use(&error) => {
            let handle = crate::native_live::wait_for_existing_runner_handle(session_id)
                .await
                .ok_or_else(|| {
                    format!(
                        "session {session_id:?} is already in use by another runtime; \
                         observer attach failed (TUI / another view still holds the unique runtime)"
                    )
                })?;
            reassemble_observed_provider_if_needed(session_id, &handle, &coding_cfg).await?;
            observe_existing_chat_turn(session_id, working_dir, handle, coding_cfg)
        }
        Err(error) => Err(error.to_string()),
    }
}

fn send_chat_start_failure(
    events: &mpsc::UnboundedSender<CodingRuntimeEvent>,
    message: impl Into<String>,
) {
    let _ = events.send(CodingRuntimeEvent::TurnFinished(
        jeikcode_coding::TurnCompletion::SnapshotUnavailable {
            turn_id: 0,
            reason: jeikcode_kernel::event::StopReason::ProviderError,
            error: jeikcode_coding::RuntimeSnapshotError {
                message: message.into(),
            },
            stats: jeikcode_coding::RuntimeTurnStats::default(),
        },
    ));
}

struct AuthoritativeTerminal {
    snapshot: SessionSnapshot,
}

/// 设置 live 视图审批模式；已绑定 runtime 的调用方另行下发 `SetMode`。
pub fn live_set_mode(mode: ApprovalMode) {
    live_set_mode_for_session(None, mode);
}

/// 设置 live 视图审批模式（可指定 session_id）；若命中活跃 binding 则下发 `SetMode`，
/// 同时持久化至会话元数据并通过全局事件总线广播给所有异地客户端。
///
/// 全局开关开启时，任何切换都被提升为全局切换：不写会话级记录、不落盘、
/// 广播也不带 session_id（所有实例将整条视线对齐到同一模式）。
pub fn live_set_mode_for_session(session_id: Option<&str>, mode: ApprovalMode) {
    let target: Option<&str> = if live_global_mode_enabled() {
        None
    } else {
        session_id.filter(|s| !s.trim().is_empty())
    };
    live_set_session_approval_mode(target, mode);
    if let Some(sid) = target {
        let sid = sid.trim();
        if let Ok(Some(resolved)) = crate::resolve_session_by_id(sid) {
            let _ = jeikcode_capabilities::session::SessionManager::for_project(
                &resolved.meta.working_dir,
            )
            .update_meta(sid, |meta| {
                meta.approval_mode = Some(mode.wire().to_string());
            });
        }
    }
    if let Ok(binding) = crate::native_live::binding() {
        let affects_binding = match target {
            Some(sid) => binding.session_id == sid,
            None => true,
        };
        if affects_binding {
            let _ = crate::native_live::publish_unsequenced(
                &binding,
                jeikcode_coding::CodingRuntimeEvent::ModeChanged {
                    mode: native_runtime_mode(mode),
                },
            );
        }
    }
    crate::publish_global(crate::GlobalWireEvent::SessionMode {
        session_id: target.map(str::to_string),
        mode: mode.wire().to_string(),
    });
}

/// 记录已解析出的新会话默认/请求审批模式（若全局开关关闭），避免首发写入磁盘前被
/// 负缓存挡回 `Build`。
pub(crate) fn live_remember_session_mode(session_id: &str, mode: ApprovalMode) {
    if live_global_mode_enabled() {
        return;
    }
    let sid = session_id.trim();
    if !sid.is_empty() {
        remember_session_approval_mode(sid, mode);
    }
}

#[cfg(test)]
pub(crate) struct ScopedApprovalModeForTest {
    _guard: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl ScopedApprovalModeForTest {
    pub(crate) fn new() -> Self {
        static LOCK: OnceLock<StdMutex<()>> = OnceLock::new();
        let guard = LOCK
            .get_or_init(|| StdMutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        live_set_global_mode_enabled(false, None);
        live_set_mode(ApprovalMode::Build);
        if let Ok(mut map) = SESSION_APPROVAL_MODES.lock() {
            *map = None;
        }
        if let Ok(mut misses) = SESSION_APPROVAL_MODE_MISSES.lock() {
            misses.clear();
        }
        Self { _guard: guard }
    }
}

#[cfg(test)]
impl Drop for ScopedApprovalModeForTest {
    fn drop(&mut self) {
        live_set_global_mode_enabled(false, None);
        live_set_mode(ApprovalMode::Build);
        if let Ok(mut map) = SESSION_APPROVAL_MODES.lock() {
            *map = None;
        }
        if let Ok(mut misses) = SESSION_APPROVAL_MODE_MISSES.lock() {
            misses.clear();
        }
    }
}

/// 同步 daemon 的项目视图状态；运行时切换由 CodingRuntime 的可等待接口负责。
pub fn live_set_working_dir(dir: std::path::PathBuf) {
    let dir = crate::normalize_working_dir_case(dir);

    if let Some(store) = crate::DAEMON_PROJECT.lock().unwrap().as_ref() {
        let store = store.clone();
        let dir = dir.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut project = store.write().await;
                let old_dir = project.working_dir.clone();
                if old_dir != dir {
                    project.previous_dir = Some(old_dir);
                    project.working_dir = dir.clone();
                    project.name = dir
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "project".to_string());
                    let new_key = jeikcode_capabilities::pathnorm::path_case_key(&dir);
                    project
                        .recent_dirs
                        .retain(|d| jeikcode_capabilities::pathnorm::path_case_key(d) != new_key);
                    project.recent_dirs.insert(0, dir.clone());
                    project.recent_dirs.truncate(5);
                }
            });
        } else {
            let mut project = store.blocking_write();
            let old_dir = project.working_dir.clone();
            if old_dir != dir {
                project.previous_dir = Some(old_dir);
                project.working_dir = dir.clone();
                project.name = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "project".to_string());
                let new_key = jeikcode_capabilities::pathnorm::path_case_key(&dir);
                project
                    .recent_dirs
                    .retain(|d| jeikcode_capabilities::pathnorm::path_case_key(d) != new_key);
                project.recent_dirs.insert(0, dir.clone());
                project.recent_dirs.truncate(5);
            }
        }
    }
}

/// 请求当前 Coding Runtime 恢复指定会话。
pub async fn live_switch_session(
    session_id: String,
) -> Result<jeikcode_coding::SessionChanged, crate::live_hub::HubError> {
    crate::native_live::resume_session(session_id).await
}

/// 当前生效的 provider 名由绑定 runtime 投影；未绑定时才回退共享启动默认。
fn live_current_provider() -> String {
    if let Ok(binding) = crate::native_live::binding() {
        return binding.provider;
    }
    Config::load(&Config::default_path())
        .map(|c| c.default_provider)
        .unwrap_or_default()
}

/// Resolve the effective provider key: an explicit `provider_name` override wins,
/// otherwise the config's `default_provider`. Shared by the `/compact` and
/// `/context` commands so both select the same model for the same input.
pub(crate) fn resolve_provider_name(config: &Config, provider_name: Option<&str>) -> String {
    provider_name
        .map(|s| s.to_string())
        // Prefer the canonical selection (`default_model` then legacy
        // `default_provider`) so a new-schema default resolves correctly.
        .or_else(|| config.effective_model_selection())
        .unwrap_or_default()
}

// ============================================================================
/// Split a kernel user message into (text, images). Non-user messages yield empty.
fn extract_user_input(m: &KernelMessage) -> (String, Vec<ImageContent>) {
    use jeikcode_kernel::message::Role;
    if m.role == Role::User {
        (m.text.clone(), m.images.clone())
    } else {
        (String::new(), Vec::new())
    }
}

fn chat_turn_input(
    message: Option<&KernelMessage>,
    id: Option<String>,
) -> jeikcode_coding::UserInput {
    let (text, images) = message.map(extract_user_input).unwrap_or_default();
    jeikcode_coding::UserInput {
        text,
        images,
        id,
        display_text: message.and_then(|message| message.display_text.clone()),
    }
}

#[cfg(test)]
mod chat_turn_input_tests {
    use super::*;

    #[test]
    fn reference_payload_survives_submission_and_snapshot_roundtrip_without_leaking_into_display() {
        let mut message = KernelMessage::user("question\n\nReferenced context: secret history");
        message.display_text = Some("question".into());
        let input = chat_turn_input(Some(&message), Some("request-id".into()));
        assert!(input.text.contains("secret history"));
        assert_eq!(input.display_text.as_deref(), Some("question"));
        assert_eq!(input.id.as_deref(), Some("request-id"));
        let snapshot = SessionSnapshot::new(vec![message]);
        let restored: SessionSnapshot =
            serde_json::from_str(&serde_json::to_string(&snapshot).unwrap()).unwrap();
        let recovered = chat_turn_input(restored.messages.last(), None);
        assert!(recovered.text.contains("secret history"));
        assert_eq!(recovered.display_text.as_deref(), Some("question"));
    }
}

/// Re-attach the VL-stripped originals onto the terminal snapshot. The runtime
/// strips image bytes from the caption it sends a text-only model, so the
/// authoritative terminal messages come back image-less; match each real user
/// turn (in order, skipping synthetics/system) to its `turn_base` twin and copy
/// the original text+images back so the persisted/display conversation keeps the
/// thumbnail. Operates directly on kernel messages (image bytes live in
/// `Message::images`, not a MultiPart wrapper).
fn restore_images_from_turn_base(
    mut messages: Vec<KernelMessage>,
    turn_base: &[KernelMessage],
) -> Vec<KernelMessage> {
    use jeikcode_kernel::message::Role;

    let final_user_indexes: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter_map(|(idx, msg)| (msg.role == Role::User && !msg.synthetic).then_some(idx))
        .collect();
    let mut final_user_indexes = final_user_indexes.into_iter();

    for original in turn_base
        .iter()
        .filter(|msg| msg.role == Role::User && !msg.synthetic)
    {
        let Some(idx) = final_user_indexes.next() else {
            continue;
        };
        if original.images.is_empty() {
            continue;
        }

        let Some(final_message) = messages.get_mut(idx) else {
            continue;
        };
        // Only restore when the terminal message lost its images (the common
        // VL-strip case); if it already carries images leave it untouched.
        if !final_message.images.is_empty() {
            continue;
        }
        if !original.text.is_empty() {
            final_message.text = original.text.clone();
        }
        if final_message.display_text.is_none() {
            final_message.display_text = original
                .display_text
                .clone()
                .or_else(|| (!original.text.is_empty()).then(|| original.text.clone()));
        }
        final_message.images = original.images.clone();
    }

    messages
}

fn install_authoritative_terminal_snapshot(
    buffer: &mut Vec<KernelMessage>,
    mut snapshot: SessionSnapshot,
    turn_base: &[KernelMessage],
) {
    snapshot.messages = restore_images_from_turn_base(snapshot.messages, turn_base);
    *buffer = snapshot.messages;
}
fn committed_compaction_snapshot(
    event: &CodingRuntimeEvent,
) -> Result<Option<SessionSnapshot>, &'static str> {
    let CodingRuntimeEvent::CompactionFinished {
        completion: CompactionCompletion::Completed(outcome),
    } = event
    else {
        return Ok(None);
    };
    if !outcome.committed || !outcome.is_manual() {
        return Ok(None);
    }
    let snapshot = outcome
        .committed_snapshot
        .as_deref()
        .ok_or("compact completed without a resumable session snapshot")?;
    Ok(Some(snapshot.clone()))
}

/// Derive the native runtime config for a `/chat` request.
pub(crate) fn chat_runtime_config(
    config: &Config,
    provider_name: &str,
    working_dir: &Path,
) -> jeikcode_coding::CodingRuntimeConfig {
    // Resolve through the boundary so a new-schema / folded-CodingPlan selection
    // (which no longer lives in `config.providers`) still builds a runtime.
    let resolved = config.provider_config_for_selection(provider_name);
    let p = resolved.as_ref();
    jeikcode_coding::CodingRuntimeConfig {
        api_key: p.and_then(|p| p.api_key.clone()).unwrap_or_default(),
        base_url: p.and_then(|p| p.base_url.clone()).unwrap_or_default(),
        model: p.map(|p| p.model.clone()).unwrap_or_default(),
        preferred_language: Some(jeikcode_config::i18n::resolve_initial_locale(
            None,
            config.language,
        )),
        provider_name: provider_name.to_string(),
        working_dir: working_dir.to_path_buf(),
        context_window: p.map(|p| p.context_window as u32).unwrap_or(128_000),
        max_tokens: p.and_then(|p| p.max_tokens).map(|m| m as u32),
        mcp: true,
        reasoning_history: p.and_then(|p| p.reasoning_history.clone()),
        reasoning_effort: p.and_then(|p| p.reasoning_effort.clone()),
        provider_type: p
            .map(|p| p.provider_type.clone())
            .unwrap_or_else(|| "openai".into()),
        thinking_enabled: p.and_then(|p| p.thinking_enabled),
        thinking_budget: p.and_then(|p| p.thinking_budget),
        thinking_type: p.and_then(|p| p.thinking_type.clone()),
        thinking_keep: p.and_then(|p| p.thinking_keep.clone()),
        reasoning_model: p.and_then(|p| p.reasoning_model),
        // The daemon answers `/chat` approvals at its own seam when an interactive
        // responder is registered; otherwise run_chat_turn_v2 applies the mode-specific,
        // fail-closed fallback. Keep the runtime round-trip enabled here.
        dangerously_skip_permissions: false,
        // Interactive cards park with no deadline once a responder is registered.
        // Headless turns never enter that wait.
        interactive: false,
        // HTTP/WebUI turns MUST be resumable: every interruption (manual stop,
        // steer, send-now, provider error, watchdog) commits the partial
        // conversation through SnapshotHook/DisplayHook. A rollback would make
        // the next message lose all prior thinking/tool context. The TUI keeps
        // the user-configurable knob; this interactive transport does not.
        keep_interrupted_context: true,
        user_agent: p.and_then(|p| p.user_agent.clone()),
        skip_tls_verify: p.map(|p| p.skip_tls_verify).unwrap_or(false),
        compact_threshold: {
            let shared = crate::api_config::shared_context_compaction_config();
            let val = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .compact_threshold;
            val
        },
        compaction_config: {
            let shared = crate::api_config::shared_context_compaction_config();
            let val = *shared.read().unwrap_or_else(|e| e.into_inner());
            val
        },
        shared_compaction_config: Some(crate::api_config::shared_context_compaction_config()),
        timeouts: jeikcode_coding::resolve_timeout_policy(&config.coding),
        first_token_timeout_retries: {
            std::env::var("JEIKCODE_FIRST_TOKEN_RETRIES")
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
                .unwrap_or(config.coding.first_token_timeout_retries)
        },
        subagent_config: Some(Arc::new(config.clone())),
        // Daemon path has no TUI checkpoint picker; keep the hard round-cap.
        round_cap_checkpoint: false,
        // WebUI/daemon projection is intentionally deferred; avoid a hidden
        // auxiliary model request until that driver renders the suggestion.
        next_prompt_suggestions: false,
        compat: p
            .map(|provider| provider.compat.clone())
            .unwrap_or_default(),
        pricing: p.and_then(|provider| {
            jeikcode_coding::resolve_provider_pricing(provider_name, provider)
        }),
        supports_vision: p.map(|provider| provider.accepts_images()).unwrap_or(false),
        extra_system_append: None,
        session_display_name: None,
        // 工具输出阈值按模型窗口自适应缩放；仅保留环境变量供测试/调试显式覆盖。
        tool_output_max_bytes: std::env::var("JEIKCODE_TOOL_OUTPUT_THRESHOLD_BYTES")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok()),
        tool_output_terminal_max_bytes: std::env::var(
            "JEIKCODE_TOOL_OUTPUT_TERMINAL_THRESHOLD_BYTES",
        )
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok()),
        tool_output_no_fold_tools: config.tools.tool_output.no_fold_tools.clone(),
        web_search_provider: Some(config.web_search.provider.clone()),
        web_search_api_key: config.web_search.api_key.clone(),
        shared_mcp_registry: None,
        http_policy: Default::default(),
        bash_wakeup_ladder_secs: config.tools.bash.normalized_wakeup_ladder(),
        bash_pty_pulse_interval_secs: config.tools.bash.normalized_pty_pulse_interval_secs(),
    }
}

/// Derive the runtime config for `/live`, whose UI has a complete request/respond
/// transport. Interactive requests park until an answer, cancellation, or shutdown.
pub(crate) fn live_runtime_config(
    config: &Config,
    provider_name: &str,
    working_dir: &Path,
) -> jeikcode_coding::CodingRuntimeConfig {
    let mut runtime = chat_runtime_config(config, provider_name, working_dir);
    runtime.interactive = true;
    runtime
}

fn apply_effort_override_fields(
    runtime: &mut jeikcode_coding::CodingRuntimeConfig,
    effort: &Option<String>,
    budget: Option<u32>,
) {
    if let Some(eff) = effort {
        runtime.reasoning_effort = Some(eff.clone());
        let lower = eff.trim().to_ascii_lowercase();
        if lower == "off" || lower == "none" {
            // 会话显式关闭思考：同步禁用开关，避免全局 default 仍启用导致误开思考。
            runtime.thinking_enabled = Some(false);
            runtime.thinking_type = Some("disabled".to_string());
            runtime.thinking_budget = Some(budget.unwrap_or(0));
        } else {
            // 会话显式指定思考强度：启用思考；若未传自定义预算则清空全局遗留预算（如 off 留下的 0），
            // 让 provider_factory 按当前 `reasoning_effort` 重新推导默认预算。
            runtime.thinking_enabled = Some(true);
            runtime.thinking_type = Some("enabled".to_string());
            runtime.thinking_budget = budget;
        }
    } else if let Some(b) = budget {
        runtime.thinking_budget = Some(b);
        if b == 0 {
            runtime.thinking_enabled = Some(false);
            runtime.thinking_type = Some("disabled".to_string());
        } else {
            runtime.thinking_enabled = Some(true);
            runtime.thinking_type = Some("enabled".to_string());
        }
    }
}

/// Overlay this session's own reasoning-effort choice onto its runtime config.
///
/// Effort is otherwise provider-wide in `config.toml`; scoping it to the session
/// keeps two concurrently running sessions on the same provider from silently
/// rewriting each other's thinking intensity.
pub(crate) fn apply_session_effort_override(
    runtime: &mut jeikcode_coding::CodingRuntimeConfig,
    working_dir: &Path,
    session_id: Option<&str>,
) {
    if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        // 直接读已知项目桶内的 meta：一次小块读，不做会话目录扫描；草稿会话尚无 meta.json 时回读草稿槽。
        let manager = jeikcode_capabilities::session::SessionManager::for_project(working_dir);
        if let Ok(meta) = manager.read_meta(sid) {
            apply_effort_override_fields(runtime, &meta.reasoning_effort, meta.thinking_budget);
        } else if let Some((effort, budget)) = crate::native_live::get_session_draft_effort(sid) {
            apply_effort_override_fields(runtime, &effort, budget);
        }
        apply_session_request_params(runtime, working_dir, Some(sid));
    }
}

/// Overlay the session's persistent request table onto an already-resolved runtime.
/// Uses the runtime's model defaults directly, so this path never reloads config.toml.
fn apply_session_request_params(
    runtime: &mut jeikcode_coding::CodingRuntimeConfig,
    working_dir: &Path,
    session_id: Option<&str>,
) {
    let Some(sid) = session_id.map(str::trim).filter(|value| !value.is_empty()) else {
        return;
    };
    let Ok(params) = jeikcode_capabilities::session::SessionManager::for_project(working_dir)
        .read_session_request_params(sid)
    else {
        return;
    };
    match jeikcode_capabilities::session::request_params::resolve_request_params(
        &runtime.model,
        &runtime.provider_type,
        &runtime.base_url,
        runtime.reasoning_model,
        runtime.thinking_enabled,
        runtime.context_window,
        runtime.reasoning_history.as_deref(),
        params.get(&runtime.provider_name),
    ) {
        Ok(request) => {
            runtime.context_window = request.context_window;
            runtime.reasoning_history = Some(request.reasoning_history);
        }
        Err(error) => tracing::warn!(session_id = sid, %error, "invalid session request params"),
    }
}

/// 统一构建“按会话隔离过思考强度/预算”的后台运行态配置。
pub(crate) fn session_chat_runtime_config(
    config: &Config,
    provider_name: &str,
    working_dir: &Path,
    session_id: Option<&str>,
) -> jeikcode_coding::CodingRuntimeConfig {
    let mut runtime = chat_runtime_config(config, provider_name, working_dir);
    apply_session_effort_override(&mut runtime, working_dir, session_id);
    runtime
}

/// 统一构建“按会话隔离过思考强度/预算”的交互式 live 运行态配置。
pub(crate) fn session_live_runtime_config(
    config: &Config,
    provider_name: &str,
    working_dir: &Path,
    session_id: Option<&str>,
) -> jeikcode_coding::CodingRuntimeConfig {
    let mut runtime = live_runtime_config(config, provider_name, working_dir);
    apply_session_effort_override(&mut runtime, working_dir, session_id);
    runtime
}

fn send_chat_runtime_error(
    events: &mpsc::UnboundedSender<CodingRuntimeEvent>,
    message: impl Into<String>,
) {
    let _ = events.send(CodingRuntimeEvent::Agent(
        jeikcode_kernel::event::AgentEvent::Error {
            message: message.into(),
            http_status: None,
            code: None,
        },
    ));
}

async fn await_chat_user_input_response(
    rx: tokio::sync::oneshot::Receiver<serde_json::Value>,
    request_timeout: Option<std::time::Duration>,
) -> serde_json::Value {
    match request_timeout {
        Some(timeout) => tokio::time::timeout(timeout, rx)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(serde_json::Value::Null),
        None => rx.await.unwrap_or(serde_json::Value::Null),
    }
}

enum ChatPermissionWaitOutcome {
    Submission(crate::permission_bridge::PermissionSubmissionEnvelope),
    TimedOut,
    Closed,
}

enum ChatPermissionDriverEvent {
    Cancelled,
    Response(ChatPermissionWaitOutcome),
    ModePoll,
}

async fn await_chat_permission_response(
    rx: tokio::sync::oneshot::Receiver<crate::permission_bridge::PermissionSubmissionEnvelope>,
    request_timeout: Option<std::time::Duration>,
) -> ChatPermissionWaitOutcome {
    match request_timeout {
        Some(timeout) => match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(submission)) => ChatPermissionWaitOutcome::Submission(submission),
            Ok(Err(_)) => ChatPermissionWaitOutcome::Closed,
            Err(_) => ChatPermissionWaitOutcome::TimedOut,
        },
        None => match rx.await {
            Ok(submission) => ChatPermissionWaitOutcome::Submission(submission),
            Err(_) => ChatPermissionWaitOutcome::Closed,
        },
    }
}

/// Wait until another view (TUI / a peer) answers the runtime-owned request
/// directly, which moves the runtime out of `WaitingApproval`. The `/chat`
/// driver must stop waiting for its own HTTP responder instead of re-responding
/// or stalling the turn.
async fn wait_for_external_request_resolution(handle: &jeikcode_coding::CodingRuntimeHandle) {
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        if handle.status().phase != jeikcode_coding::RuntimePhase::WaitingApproval {
            return;
        }
    }
}

async fn next_chat_permission_driver_event<F>(
    cancel: &CancellationToken,
    cancelled: bool,
    response: std::pin::Pin<&mut F>,
) -> ChatPermissionDriverEvent
where
    F: std::future::Future<Output = ChatPermissionWaitOutcome>,
{
    tokio::select! {
        // A user stop is fail-closed. If cancellation and an approval response
        // are already ready on the same poll, cancellation must win rather than
        // authorizing a tool nondeterministically.
        biased;
        _ = cancel.cancelled(), if !cancelled => ChatPermissionDriverEvent::Cancelled,
        outcome = response => ChatPermissionDriverEvent::Response(outcome),
        _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {
            ChatPermissionDriverEvent::ModePoll
        }
    }
}

async fn consume_chat_permission_if_running<F, T>(
    stop_gate: &Arc<tokio::sync::Mutex<bool>>,
    cancel: &CancellationToken,
    consume: F,
) -> Option<T>
where
    F: std::future::Future<Output = T>,
{
    // Hold the per-turn gate across runtime consumption. `/chat/stop` acquires
    // the same gate before it marks the turn stopped and signals cancellation.
    // Therefore exactly one side linearizes first: a stop that wins prevents
    // the approval future from being polled; an approval that wins is consumed
    // before the stop is allowed to become visible.
    let stopped = stop_gate.lock().await;
    if *stopped || cancel.is_cancelled() {
        return None;
    }
    Some(consume.await)
}

async fn persist_chat_mcp_approval(
    project_dir: &Path,
    shared_registry: Option<&Arc<McpRegistry>>,
    full_name: &str,
) {
    if !full_name.starts_with("mcp__") {
        return;
    }
    let session_pool = jeikcode_capabilities::mcp::SessionMcpPool::global();
    let split = match shared_registry {
        Some(registry) => registry.split_tool_name(full_name).await,
        None => None,
    }
    .or_else(|| {
        full_name
            .strip_prefix("mcp__")
            .and_then(|value| value.split_once("__"))
            .map(|(server, tool)| (server.to_string(), tool.to_string()))
    });
    let Some((server, tool)) = split else {
        return;
    };
    if let Err(error) =
        jeikcode_capabilities::mcp::config::add_auto_approved_tool(project_dir, &server, &tool)
    {
        tracing::warn!(%error, tool = %full_name, "persist MCP auto-approval failed");
    }
    if let Some(registry) = shared_registry {
        registry.mark_tool_auto_approved(full_name);
    }
    session_pool
        .mark_tool_auto_approved(project_dir, full_name)
        .await;
    let snapshot = jeikcode_capabilities::mcp::refresh_session_mcp_schema(project_dir).await;
    session_pool.hydrate_project(project_dir, &snapshot).await;
}

fn phase_blocks_new_turn(phase: jeikcode_coding::RuntimePhase) -> bool {
    matches!(
        phase,
        jeikcode_coding::RuntimePhase::InTurn
            | jeikcode_coding::RuntimePhase::WaitingApproval
            | jeikcode_coding::RuntimePhase::Reconfiguring
    )
}

fn turn_completion_id(completion: &jeikcode_coding::TurnCompletion) -> u64 {
    match completion {
        jeikcode_coding::TurnCompletion::Completed { turn_id, .. }
        | jeikcode_coding::TurnCompletion::SnapshotUnavailable { turn_id, .. } => *turn_id,
    }
}

/// Latest-wins: a new `/chat` or OpenAI compat message must start a **new**
/// turn. `submit` on an in-turn unique runtime (or a Resume that auto-replayed
/// the interrupted prompt) would STEER into the previous turn, so this HTTP
/// request would receive the first message's result.
async fn drain_cancelled_turn(
    handle: &jeikcode_coding::CodingRuntimeHandle,
    events: &mut ChatTurnEventSource,
    cancel: &CancellationToken,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if !phase_blocks_new_turn(handle.status().phase) {
            // Swallow a TurnFinished that is already queued so it cannot
            // complete the *new* request.
            while let Ok(Some(ev)) =
                tokio::time::timeout(Duration::from_millis(0), events.recv()).await
            {
                if matches!(ev, CodingRuntimeEvent::TurnFinished(_)) {
                    return;
                }
            }
            return;
        }
        if tokio::time::Instant::now() >= deadline {
            return;
        }
        tokio::select! {
            _ = cancel.cancelled() => return,
            ev = events.recv() => match ev {
                Some(CodingRuntimeEvent::TurnFinished(_)) | None => return,
                Some(_) => {}
            }
        }
    }
}

async fn submit_as_new_turn(
    handle: &jeikcode_coding::CodingRuntimeHandle,
    events: &mut ChatTurnEventSource,
    mut input: jeikcode_coding::UserInput,
    cancel: &CancellationToken,
) -> Result<u64, String> {
    // 身份契约：重试必须携带同一持久 id，避免无 id 请求在忙态重试时写入多条重复消息。
    if input.id.as_deref().is_none_or(|id| id.trim().is_empty()) {
        input.id = Some(format!("u-{}", uuid::Uuid::new_v4()));
    }
    for _ in 0..4 {
        if cancel.is_cancelled() {
            return Err("cancelled".into());
        }
        if phase_blocks_new_turn(handle.status().phase) {
            let _ = handle.cancel().await;
            drain_cancelled_turn(handle, events, cancel).await;
        }
        match handle.submit(input.clone()).await {
            Ok(jeikcode_coding::SubmitReceipt::Started { turn_id, .. }) => return Ok(turn_id),
            Ok(jeikcode_coding::SubmitReceipt::Steered { .. }) => {
                tracing::info!(
                    "chat submit steered into an active turn; cancelling so the new message starts its own turn"
                );
                let _ = handle.cancel().await;
                drain_cancelled_turn(handle, events, cancel).await;
            }
            Err(jeikcode_coding::RuntimeError::Busy) => {
                let _ = handle.cancel().await;
                drain_cancelled_turn(handle, events, cancel).await;
            }
            Err(error) => return Err(format!("发送用户消息失败：{error}")),
        }
    }
    Err("could not start a new turn after stopping the previous one".into())
}

/// Structured outcome of steering into an active or held-turn runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SteerOutcome {
    /// Folded/queued into an active `run_turn` (kernel will emit `AgentEvent::Steered`).
    Steered,
    /// Woke a sleeping `held_turn` (kernel emits `UserMessage`, NO `AgentEvent::Steered`).
    WokeHeldTurn,
}

/// One queued WebUI steer waiting for the running `/chat` turn to fold it in.
pub(crate) struct PendingChatSteer {
    pub text: String,
    pub display_text: Option<String>,
    pub images: Vec<ImageContent>,
    /// 客户端关联键 = 落盘消息 id（新契约下两者同值）。
    pub client_input_id: Option<String>,
    /// 是否立即打断当前输出/未提升前台命令并强制注入。
    pub urgent: bool,
    pub done: tokio::sync::oneshot::Sender<Result<SteerOutcome, String>>,
}

/// Control signal for steering or canceling steer in the active `/chat` turn.
pub(crate) enum ChatSteerSignal {
    Submit(PendingChatSteer),
    Cancel {
        text: Option<String>,
        message_id: Option<String>,
        done: tokio::sync::oneshot::Sender<Result<(), String>>,
    },
}

/// Submit into an already-running (or sleeping held-turn) turn and report whether
/// it woke a held turn. A `Started` receipt means the turn had already ended and
/// this call opened a new one — cancel that accident so a steer never becomes a
/// surprise extra turn.
pub(crate) async fn steer_into_running_turn(
    handle: &jeikcode_coding::CodingRuntimeHandle,
    text: String,
    images: Vec<ImageContent>,
    client_input_id: Option<String>,
    display_text: Option<String>,
    urgent: bool,
) -> Result<SteerOutcome, String> {
    if !phase_blocks_new_turn(handle.status().phase) && !handle.is_held_turn_sleeping() {
        return Err("turn is not running".into());
    }
    let input = jeikcode_coding::UserInput {
        text,
        images,
        id: client_input_id,
        display_text,
    };
    match handle.submit_steer_with_held_state(input, urgent).await {
        Ok((jeikcode_coding::SubmitReceipt::Steered { .. }, true)) => {
            Ok(SteerOutcome::WokeHeldTurn)
        }
        Ok((jeikcode_coding::SubmitReceipt::Steered { .. }, false)) => Ok(SteerOutcome::Steered),
        Ok((jeikcode_coding::SubmitReceipt::Started { .. }, _)) => {
            let _ = handle.cancel().await;
            Err("turn already finished".into())
        }
        Err(error) => Err(error.to_string()),
    }
}

/// Drive a native runtime over `conv` and forward its native events to the shared
/// `/chat` consumer. `permission_responders` registers exact `(session_id, approval_id)`
/// approval routes for `/chat/permission` (`None` = apply [`fallback_approval_decision`]
/// for the selected mode). The kernel
/// snapshot is written back to `conv` so the caller persists the completed turn.
/// `steer_rx` folds follow-ups into this same turn at the next round boundary.
fn configure_chat_runtime_interactivity(
    runtime_cfg: &mut jeikcode_coding::CodingRuntimeConfig,
    has_interactive_driver: bool,
) {
    // A shown approval or question card waits until the user answers or the
    // turn is cancelled. The 300s request timeout must not expire the card,
    // auto-deny the tool, or tell the model that no answer was provided.
    if has_interactive_driver {
        runtime_cfg.interactive = true;
    }
}

pub(crate) async fn run_chat_turn_v2(
    session_id: String,
    conv: Arc<Mutex<Vec<KernelMessage>>>,
    runtime_event_tx: mpsc::UnboundedSender<CodingRuntimeEvent>,
    cancel: CancellationToken,
    stop_gate: Arc<tokio::sync::Mutex<bool>>,
    mut runtime_cfg: jeikcode_coding::CodingRuntimeConfig,
    permission_responders: Option<crate::permission_bridge::PermissionResponders>,
    user_input_responders: Option<crate::permission_bridge::UserInputResponders>,
    approval_mode: ApprovalMode,
    steer_rx: mpsc::UnboundedReceiver<ChatSteerSignal>,
    client_input_id: Option<String>,
    runtime_handle_tx: Option<tokio::sync::oneshot::Sender<jeikcode_coding::CodingRuntimeHandle>>,
) {
    // Shown cards wait without a deadline. Cancellation still unblocks the turn.
    configure_chat_runtime_interactivity(
        &mut runtime_cfg,
        permission_responders.is_some() || user_input_responders.is_some(),
    );

    let runtime_working_dir = runtime_cfg.working_dir.clone();
    let shared_mcp_registry = runtime_cfg.shared_mcp_registry.clone();

    // Split the just-submitted user input from the persisted prefix before runtime
    // startup. The buffer already holds kernel messages (cold summaries inline as
    // synthetic messages), so the prefix IS a `SessionSnapshot` of the remaining
    // messages — no core round-trip. The prefix is imported/initialized under the
    // target session's lease.
    let (prefix, mut input, turn_base) = {
        let c = conv.lock().await;
        let turn_base = c.clone();
        let mut msgs = c.clone();
        let last = msgs.pop();
        let input = chat_turn_input(last.as_ref(), client_input_id.clone());
        (SessionSnapshot::new(msgs), input, turn_base)
    };
    // Stash the ORIGINAL image to the display-only sidecar BEFORE it is stripped from the
    // model conversation below (`user_images = Vec::new()`), so a reloading client refills
    // the thumbnail from the sidecar. The /chat path previously skipped this, so the image
    // was lost after refresh for anyone loading the session fresh from disk. Mirrors /live.
    stash_vl_display_images_async(
        &runtime_cfg.working_dir,
        &session_id,
        &input.text,
        &input.images,
    )
    .await;
    let naming_session_id = session_id.clone();
    let naming_project_bucket =
        jeikcode_capabilities::session::SessionManager::project_hash(&runtime_cfg.working_dir);
    // Views are observers of one unique session runtime. If TUI / another
    // tab already holds the lease, attach and submit instead of spawning a
    // second runtime (which used to fail with SessionInUse and leave WebUI
    // spinning).
    let prepared = match prepare_chat_turn_runtime(&session_id, runtime_cfg, prefix).await {
        Ok(prepared) => prepared,
        Err(error) => {
            send_chat_start_failure(&runtime_event_tx, error);
            return;
        }
    };
    let PreparedChatTurn {
        handle,
        mut events,
        coding_cfg,
        owned_task,
    } = prepared;
    // Every runtime is discoverable by session id: TUI / other views attach as
    // observers instead of colliding on the exclusive storage lease.
    crate::native_live::register_runtime_handle(&session_id, &runtime_working_dir, handle.clone());
    if owned_task.is_some() {
        cache_owned_runtime_provider_fingerprint(
            &session_id,
            &runtime_working_dir,
            &coding_cfg.provider_name,
        );
    }
    if let Some(tx) = runtime_handle_tx {
        let _ = tx.send(handle.clone());
    }
    // `/chat` (and the three compat endpoints sharing this path) keeps the
    // first-owner session runtime alive across turns; subsequent turns attach as
    // observers via `existing_runner_handle`. Do not block send on MCP: a stalled
    // catalog used to drop the user message. Soft-wait a warm cache, then
    // submit; late tools publish onto the next user turn.
    match handle
        .wait_mcp_ready_status(jeikcode_capabilities::mcp::FIRST_TURN_SOFT_WAIT)
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            tracing::debug!(
                "MCP catalog not ready within first-turn soft wait; sending without MCP tools"
            );
        }
        Err(error) => {
            tracing::warn!(?error, "MCP readiness wait failed; sending without waiting");
        }
    }
    // VL 预处理后的文本已包含图片描述，原图不再发给 kernel
    // （非视觉模型的 provider adapter 会因原图而报 400 错误）
    let input_echo = input.clone();
    if text_carries_vl_caption(&input.text) {
        input.images.clear();
    }
    if let Err(error) = handle.set_mode(native_runtime_mode(approval_mode)).await {
        send_chat_start_failure(&runtime_event_tx, format!("切换模式失败：{error}"));
        if let Some(task) = owned_task {
            let _ = handle.shutdown().await;
            let _ = task.await;
        }
        return;
    }
    let expected_turn_id = match submit_as_new_turn(&handle, &mut events, input, &cancel).await {
        Ok(turn_id) => turn_id,
        Err(error) => {
            send_chat_start_failure(&runtime_event_tx, error);
            if let Some(task) = owned_task {
                let _ = handle.shutdown().await;
                let _ = task.await;
            }
            return;
        }
    };
    // Mirror the admitted user prompt to every shared view (TUI driver /
    // observer, other WebUI tabs) after the runtime accepted the turn.
    crate::native_live::publish_view_event_for_session(
        &session_id,
        &runtime_working_dir,
        jeikcode_coding::session_runtime_registry::SessionViewEvent::InputAccepted {
            input: input_echo,
            client_input_id: client_input_id.clone(),
        },
    );

    // A /chat-owned runtime must publish its raw CodingRuntimeEvents into the
    // shared registry so TUI / other views observing the same session receive
    // complete live output (tools, todos, process strips, terminal), not just
    // the text deltas that the ChatEvent mirror used to forward.
    let owns_runtime = owned_task.is_some();
    let (runtime_event_tx, registry_mirror) = if owns_runtime {
        let (forward_tx, mut forward_rx) = mpsc::unbounded_channel::<CodingRuntimeEvent>();
        let sink = runtime_event_tx;
        let mirror_session_id = session_id.clone();
        let mirror_handle = handle.clone();
        let mirror_instance_id = mirror_handle.instance_id().to_string();
        let join = tokio::spawn(async move {
            let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
            while let Some(event) = forward_rx.recv().await {
                let _ = reg.push_runtime_event_for_runtime(
                    &mirror_session_id,
                    &mirror_instance_id,
                    mirror_handle.status().generation,
                    event.clone(),
                );
                if sink.send(event).is_err() {
                    break;
                }
            }
        });
        (forward_tx, Some(join))
    } else {
        (runtime_event_tx, None)
    };

    drive_prepared_chat_turn(
        session_id,
        conv,
        turn_base,
        handle,
        events,
        expected_turn_id,
        coding_cfg.working_dir,
        runtime_working_dir,
        shared_mcp_registry,
        runtime_event_tx,
        cancel,
        stop_gate,
        permission_responders,
        user_input_responders,
        approval_mode,
        steer_rx,
        naming_project_bucket,
        naming_session_id,
        owned_task,
    )
    .await;
    if let Some(join) = registry_mirror {
        let _ = join.await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn drive_prepared_chat_turn(
    session_id: String,
    conv: Arc<Mutex<Vec<KernelMessage>>>,
    turn_base: Vec<KernelMessage>,
    handle: jeikcode_coding::CodingRuntimeHandle,
    mut events: ChatTurnEventSource,
    mut expected_turn_id: u64,
    coding_working_dir: std::path::PathBuf,
    runtime_working_dir: std::path::PathBuf,
    shared_mcp_registry: Option<Arc<jeikcode_capabilities::mcp::McpRegistry>>,
    runtime_event_tx: mpsc::UnboundedSender<CodingRuntimeEvent>,
    cancel: CancellationToken,
    stop_gate: Arc<tokio::sync::Mutex<bool>>,
    permission_responders: Option<crate::permission_bridge::PermissionResponders>,
    user_input_responders: Option<crate::permission_bridge::UserInputResponders>,
    approval_mode: ApprovalMode,
    mut steer_rx: mpsc::UnboundedReceiver<ChatSteerSignal>,
    naming_project_bucket: String,
    naming_session_id: String,
    owned_task: Option<tokio::task::JoinHandle<jeikcode_coding::RuntimeExit>>,
) {
    use jeikcode_capabilities::tools::{ApprovalRequest, ApprovalResponse, APPROVAL_KIND};
    use jeikcode_coding::TurnCompletion;

    let mut cancelled = false;
    let mut cancel_deadline: Option<tokio::time::Instant> = None;
    let mut force_cancel_exit = false;
    let mut steer_open = true;
    let mut continuation_expected_for_turn: Option<u64> = None;
    let mut persist_after_start: HashMap<String, String> = HashMap::new();
    let final_messages = loop {
        let ev = if force_cancel_exit {
            if let Some(buffered) = events.try_recv() {
                Some(buffered)
            } else {
                let snapshot = match tokio::time::timeout(
                    std::time::Duration::from_millis(500),
                    handle.snapshot(),
                )
                .await
                {
                    Ok(Ok(snap)) => snap.as_ref().clone(),
                    _ => SessionSnapshot::new(conv.lock().await.clone()),
                };
                let _ = runtime_event_tx.send(CodingRuntimeEvent::TurnFinished(
                    TurnCompletion::Completed {
                        turn_id: expected_turn_id,
                        reason: jeikcode_kernel::event::StopReason::Cancelled,
                        snapshot: Arc::new(snapshot.clone()),
                        stats: jeikcode_coding::RuntimeTurnStats::default(),
                    },
                ));
                break Some(AuthoritativeTerminal { snapshot });
            }
        } else {
            tokio::select! {
                _ = cancel.cancelled(), if !cancelled => {
                    cancelled = true;
                    continuation_expected_for_turn = None;
                    match handle.cancel_expecting_terminal().await {
                        Ok(true) => {
                            cancel_deadline = Some(
                                tokio::time::Instant::now()
                                    + std::time::Duration::from_secs(6),
                            );
                        }
                        Ok(false) | Err(_) => {
                            force_cancel_exit = true;
                        }
                    }
                    continue;
                }
                _ = async {
                    tokio::time::sleep_until(cancel_deadline.unwrap()).await;
                }, if cancelled && cancel_deadline.is_some() => {
                    cancel_deadline = None;
                    force_cancel_exit = true;
                    continue;
                }
                // Fold a follow-up at the next kernel round boundary. Receiving it
                // here does not cancel the stream or the tool batch already running.
                steer = steer_rx.recv(), if steer_open && !cancelled => {
                    match steer {
                        Some(ChatSteerSignal::Submit(req)) => {
                            let handle = handle.clone();
                            tokio::spawn(async move {
                                let outcome = steer_into_running_turn(
                                    &handle,
                                    req.text,
                                    req.images,
                                    req.client_input_id,
                                    req.display_text,
                                    req.urgent,
                                )
                                .await;
                                let _ = req.done.send(outcome);
                            });
                        }
                        Some(ChatSteerSignal::Cancel { text, message_id, done }) => {
                            let handle = handle.clone();
                            tokio::spawn(async move {
                                let outcome = handle
                                    .cancel_steer(text, message_id)
                                    .await
                                    .map_err(|e| e.to_string());
                                let _ = done.send(outcome);
                            });
                        }
                        None => {
                            steer_open = false;
                        }
                    }
                    continue;
                }
                ev = events.recv() => ev,
            }
        };
        let Some(ev) = ev else {
            send_chat_runtime_error(
                &runtime_event_tx,
                "coding runtime event stream closed before turn terminal",
            );
            break None;
        };
        // Keep the shared Session View Authority aligned with this /chat-owned
        // runtime (interactive cards + model/provider switches).
        crate::advance_runtime_interactive_for_event(&session_id, &ev);
        match &ev {
            CodingRuntimeEvent::ProviderChanged { provider, model } => {
                crate::update_session_config_from_runtime(&session_id, provider, Some(model), None);
            }
            CodingRuntimeEvent::ModelSwitched {
                provider,
                model,
                reasoning_effort,
                ..
            } => {
                crate::update_session_config_from_runtime(
                    &session_id,
                    provider,
                    Some(model),
                    reasoning_effort.as_deref(),
                );
            }
            _ => {}
        }
        match ev {
            event @ CodingRuntimeEvent::Agent(_) => {
                if let CodingRuntimeEvent::Agent(
                    jeikcode_kernel::event::AgentEvent::ToolStarted { call },
                ) = &event
                {
                    if let Some(tool_name) = persist_after_start.remove(&call.id) {
                        persist_chat_mcp_approval(
                            &runtime_working_dir,
                            shared_mcp_registry.as_ref(),
                            &tool_name,
                        )
                        .await;
                    }
                }
                let _ = runtime_event_tx.send(event);
            }
            CodingRuntimeEvent::Request(request) if request.kind == APPROVAL_KIND => {
                let Ok(approval) =
                    serde_json::from_value::<ApprovalRequest>(request.payload.clone())
                else {
                    let _ = handle.respond(request.id, serde_json::Value::Null).await;
                    continue;
                };
                if approval.call_id.trim().is_empty() {
                    let _ = handle.respond(request.id, serde_json::Value::Null).await;
                    continue;
                }
                let manager = jeikcode_capabilities::session::SessionManager::for_project(
                    &coding_working_dir,
                );
                let pending = manager
                    .load_pending_permission(&session_id)
                    .ok()
                    .flatten()
                    .filter(|pending| {
                        pending.call_id == approval.call_id && pending.tool_name == approval.tool
                    });
                let Some(pending) = pending else {
                    tracing::warn!(
                        session_id = %session_id,
                        call_id = %approval.call_id,
                        "run_chat_turn_v2: approval checkpoint missing or mismatched; denying"
                    );
                    let _ = handle.respond(request.id, serde_json::Value::Null).await;
                    continue;
                };
                let approval_id =
                    crate::permission_bridge::approval_id_for_pending(&pending);
                tracing::warn!(
                    has_interactive_responder = permission_responders.is_some(),
                    approval_mode = ?approval_mode,
                    payload = %log_truncate_live(&request.payload.to_string(), 300),
                    "run_chat_turn_v2: approval round-trip (responder Some => permission_request emitted & waits for WebUI; None => fallback decision)"
                );
                // Surface the permission modal BEFORE waiting for the decision.
                // The WebUI card is what prompts the human to POST /chat/permission,
                // which resolves `rx` below — emitting it after the await would
                // deadlock every interactive Build turn (busy cursor, no card).
                // Re-read live mode so a mid-turn switch to Auto skips the card
                // and unparks a waiter within the poll interval. Session-scoped:
                // another session's Auto must never bypass THIS session's gate.
                let session_mode = || live_session_approval_mode(Some(&session_id));
                let current_mode = session_mode();
                let mut accepted_envelope = None;
                let mut externally_resolved = false;
                let (decision, persist_requested) = match &permission_responders {
                    None => (fallback_approval_decision(current_mode), false),
                    Some(_) if current_mode == ApprovalMode::Auto => {
                        let _ = handle.set_mode(jeikcode_coding::RuntimeMode::Auto).await;
                        (PermissionDecision::AllowOnce, false)
                    }
                    Some(responders) => {
                        let (tx, rx) = tokio::sync::oneshot::channel();
                        responders.register(
                            session_id.clone(),
                            approval_id.clone(),
                            approval.tool.clone(),
                            tx,
                        );
                        let mut surfaced_request = request.clone();
                        if let Some(payload) = surfaced_request.payload.as_object_mut() {
                            payload.insert(
                                "approval_id".into(),
                                serde_json::Value::String(approval_id.clone()),
                            );
                        }
                        if runtime_event_tx
                            .send(CodingRuntimeEvent::Request(surfaced_request))
                            .is_err()
                        {
                            responders.expire(&session_id, &approval_id);
                            jeikcode_capabilities::session::SessionManager::clear_pending_permission_any_project(
                                &session_id,
                            );
                            (PermissionDecision::Deny, false)
                        } else {
                            let response = await_chat_permission_response(rx, None);
                            tokio::pin!(response);
                            loop {
                                match next_chat_permission_driver_event(
                                    &cancel,
                                    cancelled,
                                    response.as_mut(),
                                )
                                .await
                                {
                                    ChatPermissionDriverEvent::Cancelled => {
                                        cancelled = true;
                                        let _ = handle.cancel().await;
                                        responders.expire(&session_id, &approval_id);
                                        jeikcode_capabilities::session::SessionManager::clear_pending_permission_any_project(
                                            &session_id,
                                        );
                                        break (PermissionDecision::Deny, false);
                                    }
                                    ChatPermissionDriverEvent::Response(outcome) => {
                                        match outcome {
                                            ChatPermissionWaitOutcome::Submission(envelope) => {
                                                // Do not acknowledge HTTP yet. Winning the bridge receive
                                                // branch is not enough: cancellation or the runtime request
                                                // boundary can still reject this decision. Keep the envelope
                                                // alive and ACK only after `handle.respond` succeeds below.
                                                let submission = envelope.submission();
                                                accepted_envelope = Some(envelope);
                                                if session_mode() == ApprovalMode::Auto {
                                                    let _ = handle.set_mode(jeikcode_coding::RuntimeMode::Auto).await;
                                                }
                                                let persist = submission.persist
                                                    && submission.decision == PermissionDecision::AllowAlways;
                                                break (submission.decision, persist);
                                            }
                                            ChatPermissionWaitOutcome::TimedOut => {
                                                responders.expire(&session_id, &approval_id);
                                                jeikcode_capabilities::session::SessionManager::clear_pending_permission_any_project(
                                                    &session_id,
                                                );
                                                break (PermissionDecision::Deny, false);
                                            }
                                            ChatPermissionWaitOutcome::Closed => {
                                                break (PermissionDecision::Deny, false);
                                            }
                                        }
                                    }
                                    ChatPermissionDriverEvent::ModePoll => {
                                        if session_mode() == ApprovalMode::Auto {
                                            let _ = handle.set_mode(jeikcode_coding::RuntimeMode::Auto).await;
                                            responders.unregister(&session_id, &approval_id);
                                            break (PermissionDecision::AllowOnce, false);
                                        }
                                        // Another view already answered this request
                                        // directly on the shared handle.
                                        if handle.status().phase
                                            != jeikcode_coding::RuntimePhase::WaitingApproval
                                        {
                                            responders.unregister(&session_id, &approval_id);
                                            externally_resolved = true;
                                            break (PermissionDecision::Deny, false);
                                        }
                                    }
                                }
                            }
                        }
                    }
                };
                if externally_resolved {
                    accepted_envelope.take();
                    continue;
                }
                if persist_requested {
                    persist_after_start.insert(approval.call_id.clone(), approval.tool.clone());
                }
                let response = match decision {
                    PermissionDecision::AllowOnce => ApprovalResponse::allow(),
                    PermissionDecision::AllowAlways => ApprovalResponse::allow_always(),
                    _ => ApprovalResponse::deny(),
                };
                let value = serde_json::to_value(response).unwrap_or(serde_json::Value::Null);
                let runtime_response = consume_chat_permission_if_running(
                    &stop_gate,
                    &cancel,
                    handle.respond(request.id, value),
                )
                .await;
                match runtime_response {
                    None => {
                        cancelled = true;
                        let _ = handle.cancel().await;
                        if let Some(responders) = permission_responders.as_ref() {
                            responders.expire(&session_id, &approval_id);
                        }
                        jeikcode_capabilities::session::SessionManager::clear_pending_permission_any_project(
                            &session_id,
                        );
                        persist_after_start.remove(&approval.call_id);
                        accepted_envelope.take();
                        continue;
                    }
                    Some(Ok(())) => {
                        if let Some(envelope) = accepted_envelope.take() {
                            envelope.acknowledge();
                        }
                        crate::native_live::publish_view_event_for_session(
                            &session_id,
                            &runtime_working_dir,
                            jeikcode_coding::session_runtime_registry::SessionViewEvent::RequestResolved {
                                request_id: request.id,
                                kind: APPROVAL_KIND.to_string(),
                            },
                        );
                    }
                    Some(Err(_)) => {
                        persist_after_start.remove(&approval.call_id);
                        // The runtime refused the queued decision (its request was
                        // already timed out or the generation was replaced), so the
                        // approval did NOT take effect. Downgrade the applied
                        // tombstone: a retried POST must be told "expired", never
                        // "already applied".
                        if let Some(responders) = permission_responders.as_ref() {
                            responders.expire(&session_id, &approval_id);
                        }
                        // Dropping an unacknowledged envelope closes the HTTP ACK
                        // channel, so `/chat/permission` reports failure instead of
                        // claiming that a rejected/cancelled request was accepted.
                        accepted_envelope.take();
                    }
                }
            }
            CodingRuntimeEvent::Request(request)
                if request.kind
                    == jeikcode_capabilities::tools::request_user_input::REQUEST_USER_INPUT_KIND =>
            {
                // No interactive responder (API / YOLO / headless): never stall on a
                // modal. Residual tool calls (tool unmounted under YOLO, or still
                // mounted for non-WebUI) are declined immediately, but the question
                // is first emitted as the **final answer** (A/B/C/D) so the client
                // can reply in the next user message.
                if user_input_responders.is_none() {
                    let final_answer = format_user_input_as_final_answer(&request.payload);
                    let _ = runtime_event_tx.send(CodingRuntimeEvent::Agent(
                        jeikcode_kernel::event::AgentEvent::TextDelta(final_answer),
                    ));
                    // `declined: true` + handoff text: format_result surfaces the text
                    // so the model waits instead of "proceed with best judgment".
                    let handoff = "The question was returned to the user as the final answer. \
                        Do not continue or guess — end this turn and wait for their next \
                        message (they will reply with A/B/C/D or free text).";
                    let value = residual_user_input_decline(&request.payload, handoff);
                    let _ = handle.respond(request.id, value).await;
                    continue;
                }
                let responders = user_input_responders
                    .as_ref()
                    .expect("checked is_some above");
                let (tx, rx) = tokio::sync::oneshot::channel();
                responders.register(session_id.clone(), request.id, tx);
                // Register before publishing the SSE event so a very fast browser answer
                // cannot race the response route and be rejected as stale.
                let _ = runtime_event_tx.send(CodingRuntimeEvent::Request(request.clone()));
                let answer = await_chat_user_input_response(rx, None);
                tokio::pin!(answer);
                let mut externally_resolved = false;
                let value = tokio::select! {
                    _ = cancel.cancelled(), if !cancelled => {
                        cancelled = true;
                        let _ = handle.cancel().await;
                        serde_json::Value::Null
                    }
                    answer = &mut answer => answer,
                    _ = wait_for_external_request_resolution(&handle) => {
                        externally_resolved = true;
                        serde_json::Value::Null
                    }
                };
                responders.unregister(&session_id, request.id);
                if externally_resolved {
                    continue;
                }
                let _ = handle.respond(request.id, value).await;
                crate::native_live::publish_view_event_for_session(
                    &session_id,
                    &runtime_working_dir,
                    jeikcode_coding::session_runtime_registry::SessionViewEvent::RequestResolved {
                        request_id: request.id,
                        kind: jeikcode_capabilities::tools::request_user_input::REQUEST_USER_INPUT_KIND
                            .to_string(),
                    },
                );
            }
            CodingRuntimeEvent::Request(request) => {
                let _ = runtime_event_tx.send(CodingRuntimeEvent::Request(request.clone()));
                let _ = handle.respond(request.id, serde_json::Value::Null).await;
            }
            CodingRuntimeEvent::TurnContinuationPending { turn_id } => {
                if turn_id == expected_turn_id && !cancelled {
                    continuation_expected_for_turn = Some(turn_id);
                }
            }
            CodingRuntimeEvent::TurnFinished(completion @ TurnCompletion::Completed { .. }) => {
                if turn_completion_id(&completion) != expected_turn_id {
                    continue;
                }
                let reason = match &completion {
                    TurnCompletion::Completed { reason, .. } => *reason,
                    TurnCompletion::SnapshotUnavailable { .. } => unreachable!(),
                };
                if !cancelled
                    && reason == jeikcode_kernel::event::StopReason::Stopped
                    && continuation_expected_for_turn.take() == Some(expected_turn_id)
                {
                    // 内核已明确公告 `drain_pending` 将立即开启一段新回合：继续等待下一段终态。
                    expected_turn_id = expected_turn_id.wrapping_add(1);
                    continue;
                }
                let snapshot = match &completion {
                    TurnCompletion::Completed { snapshot, .. } => snapshot.clone(),
                    TurnCompletion::SnapshotUnavailable { .. } => unreachable!(),
                };
                let _ = runtime_event_tx.send(CodingRuntimeEvent::TurnFinished(completion));
                break Some(AuthoritativeTerminal {
                    snapshot: snapshot.as_ref().clone(),
                });
            }
            event @ CodingRuntimeEvent::TurnFinished(TurnCompletion::SnapshotUnavailable {
                turn_id,
                ..
            }) => {
                if turn_id != expected_turn_id {
                    continue;
                }
                let _ = runtime_event_tx.send(event);
                break None;
            }
            event @ CodingRuntimeEvent::CompactionStarted { .. }
            | event @ CodingRuntimeEvent::CompactionFinished { .. } => {
                let compact_snapshot = match committed_compaction_snapshot(&event) {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        send_chat_runtime_error(&runtime_event_tx, error);
                        continue;
                    }
                };
                if let Some(snapshot) = compact_snapshot {
                    // Cold summaries live inline as synthetic messages in the kernel
                    // snapshot, so replacing the buffer wholesale carries them.
                    let mut buffer = conv.lock().await;
                    *buffer = snapshot.messages;
                }
                let _ = runtime_event_tx.send(event);
            }
            CodingRuntimeEvent::SessionNameSuggested { name } => {
                let applied = match crate::legacy_convert::apply_ai_catalog_name_in_project(
                    &naming_project_bucket,
                    &naming_session_id,
                    &name,
                ) {
                    Ok(applied) => applied,
                    Err(error) => {
                        let _ = runtime_event_tx.send(CodingRuntimeEvent::ControllerWarning(format!(
                            "session naming failed: {error}"
                        )));
                        false
                    }
                };
                if applied {
                    crate::publish_session_upsert_in_bucket(
                        &naming_project_bucket,
                        &naming_session_id,
                    );
                    let _ = runtime_event_tx.send(CodingRuntimeEvent::SessionNameSuggested { name });
                }
            }
            CodingRuntimeEvent::SessionTitleSeeded { name } => {
                // Disk title was already seeded at publish; forward so live views see the provisional title.
                let _ = runtime_event_tx.send(CodingRuntimeEvent::SessionTitleSeeded { name });
            }
            event @ CodingRuntimeEvent::ModelSwitched { .. } => {
                let _ = runtime_event_tx.send(event);
            }
            CodingRuntimeEvent::RuntimeStopped(_) => {
                send_chat_runtime_error(
                    &runtime_event_tx,
                    "coding runtime stopped before turn terminal",
                );
                break None;
            }
            event => {
                let _ = runtime_event_tx.send(event);
            }
        }
    };
    if let Some(terminal) = final_messages {
        let mut c = conv.lock().await;
        install_authoritative_terminal_snapshot(&mut c, terminal.snapshot, &turn_base);
    }
    // 会话级 runtime 跨回合常驻：owned `/chat` runtime 在回合结束后不再 shutdown，
    // 而是把原始事件 receiver 交给常驻 registry pump，供 TUI / WebUI 后续回合
    // attach 为观察者（下一回合走 `existing_runner_handle` → Observed 分支）。
    // 预压缩、TaskCoordinator、pump scheduler 及共享观察者因此不再被回合结束杀死；
    // 真正的释放只发生在 idle mutation / session delete / purge / daemon exit。
    if let Some(task) = owned_task {
        match events {
            ChatTurnEventSource::Owned(mut rx) => {
                let pump_session_id = session_id.clone();
                let pump_instance_id = handle.instance_id().to_string();
                tracing::info!(
                    session_id = %session_id,
                    runtime_instance_id = %pump_instance_id,
                    working_dir = %runtime_working_dir.display(),
                    "chat runtime kept alive across turns; registry pump started"
                );
                tokio::spawn(async move {
                    use jeikcode_coding::RuntimePhase;
                    const IDLE_TTL: std::time::Duration = std::time::Duration::from_secs(15 * 60);
                    let reg =
                        jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
                    let mut idle_deadline = tokio::time::Instant::now() + IDLE_TTL;
                    loop {
                        tokio::select! {
                            maybe = rx.recv() => match maybe {
                                Some(envelope) => {
                                    idle_deadline = tokio::time::Instant::now() + IDLE_TTL;
                                    let _ = reg.push_runtime_event_for_runtime(
                                        &pump_session_id,
                                        &pump_instance_id,
                                        envelope.generation,
                                        envelope.event,
                                    );
                                }
                                None => break,
                            },
                            _ = tokio::time::sleep_until(idle_deadline) => {
                                let phase = handle.status().phase;
                                let busy = reg
                                    .activity(&pump_session_id)
                                    .is_some_and(|activity| activity.is_busy());
                                let has_background_task = !jeikcode_capabilities::tools::bash_runtime::active_background_tasks_for_session(&pump_session_id).is_empty();
                                let held_sleeping = handle.is_held_turn_sleeping();
                                if !busy
                                    && !held_sleeping
                                    && !has_background_task
                                    && matches!(phase, RuntimePhase::Ready)
                                {
                                    tracing::info!(
                                        session_id = %pump_session_id,
                                        runtime_instance_id = %pump_instance_id,
                                        idle_ttl_secs = IDLE_TTL.as_secs(),
                                        "chat runtime idle TTL elapsed; releasing session runtime"
                                    );
                                    let _ = handle.shutdown().await;
                                    let _ = reg.detach_if_runtime_instance(
                                        &pump_session_id,
                                        &pump_instance_id,
                                    );
                                    break;
                                }
                                idle_deadline = tokio::time::Instant::now() + IDLE_TTL;
                            }
                        }
                    }
                    let _ = reg.detach_if_runtime_instance(&pump_session_id, &pump_instance_id);
                    let _ = task.await;
                });
            }
            ChatTurnEventSource::Observed { .. } => {
                // defensive: observed runtime has no owned task/lifecycle to keep.
                let _ = task.await;
            }
        }
    }
    // Dropping runtime_event_tx here closes the consumer loop, which then shapes
    // the final HTTP events and sends Done.
}

use crate::AppState;
use axum::{
    extract::{Extension, State},
    http::StatusCode,
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Json,
    },
};
use futures::stream::StreamExt;
use serde::Serialize;

// ============================================================================
// Wire DTO: LiveWireEvent + to_wire
// ============================================================================

/// `/live` snapshots carry only a bounded presentation window. Older history is
/// fetched from the gzip/brotli-compressed session-detail endpoint.
const LIVE_SNAPSHOT_TAIL: usize = 48;

fn snapshot_tail(
    messages: &[jeikcode_kernel::message::Message],
) -> (usize, &[jeikcode_kernel::message::Message]) {
    let start = messages.len().saturating_sub(LIVE_SNAPSHOT_TAIL);
    (start, &messages[start..])
}

const LIVE_SNAPSHOT_WARN_BYTES: usize = 1 * 1024 * 1024;

/// Metrics only: never buffers or alters the SSE frame.
fn log_live_frame_size(wire: &LiveWireEvent, bytes: usize) {
    if let LiveWireEvent::Snapshot {
        message_count,
        offset,
        ..
    } = wire
    {
        tracing::debug!(
            target: "jeikcode::http",
            route = "live_snapshot",
            bytes,
            message_count,
            offset,
            "response_size"
        );
        if bytes > LIVE_SNAPSHOT_WARN_BYTES {
            tracing::warn!(
                target: "jeikcode::http",
                route = "live_snapshot",
                bytes,
                message_count,
                offset,
                "large_response_body"
            );
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "type")]
pub(crate) enum LiveWireEvent {
    #[serde(rename = "snapshot")]
    Snapshot {
        messages: Vec<crate::MessageInfo>,
        /// Total messages in the full session snapshot.
        #[serde(default)]
        message_count: usize,
        /// Absolute index of `messages[0]` in the full snapshot.
        #[serde(default)]
        offset: usize,
        session_id: String,
        /// 会话名（Session.name）。让 App 端首次扫码连接就能在顶部显示
        /// 已有会话名,不必等 SessionRenamed 事件(切项目场景才有 loadSession 拉名)。
        /// 加载失败或空会话时为空字符串,App 端回退到项目名。
        session_name: String,
        project_hash: String,
        provider: String,
        /// 当前审批模式（build / accept_edits / bypass / plan），
        /// 让新连上的 tab 立刻显示正确的模式 pill。
        mode: String,
        /// 当前工作目录，让 App 端能展示项目名。
        #[serde(rename = "working_dir")]
        working_dir: String,
    },
    #[serde(rename = "provider")]
    Provider { provider: String },
    /// 审批模式切换（build / accept_edits / bypass / plan）——
    /// webui 各 tab 的「模式」pill 据此同步。
    #[serde(rename = "mode")]
    Mode { mode: String },
    /// 斜杠命令的文本输出（如 /status 报告）。`text` 首行即 `/cmd` 标头，
    /// 前端整体显示为一条系统消息即可。
    #[serde(rename = "command_output")]
    CommandOutput { text: String },
    #[serde(rename = "user")]
    UserMessage {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_text: Option<String>,
        images: Vec<crate::ImageData>,
        /// 客户端关联键 = 落盘消息 id（新契约下两者同值）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        client_input_id: Option<String>,
    },
    #[serde(rename = "text")]
    TextDelta {
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part_seq: Option<u32>,
    },
    #[serde(rename = "reasoning")]
    ReasoningDelta {
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part_seq: Option<u32>,
    },
    #[serde(rename = "tool_start")]
    ToolStart {
        id: String,
        name: String,
        arguments: String,
        /// Assistant message (round) that issued this call — same identity the
        /// `text` / `reasoning` deltas of that round carry. A mid-turn steer
        /// bubble can be appended after a still-running round, so the WebUI
        /// must attach late tool rows by this id, not "whatever is last".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
    },
    /// Append-only live stdout/stderr (or other committed tool bytes). Distinct
    /// from `tool_progress`, which is latest-wins ephemeral activity.
    #[serde(rename = "tool_output")]
    ToolOutput { id: String, chunk: String },
    #[serde(rename = "tool_progress")]
    ToolProgress { id: String, progress: String },
    #[serde(rename = "tool_result")]
    ToolResult {
        id: String,
        name: String,
        output: String,
        success: bool,
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        background_kind: Option<jeikcode_kernel::tool::TaskKind>,
    },
    #[serde(rename = "tokens")]
    Tokens {
        prompt: usize,
        completion: usize,
        total: usize,
        #[serde(default)]
        cached: usize,
        #[serde(default)]
        turn_id: u64,
    },
    /// Per-bucket split of the accumulated prompt input for the just-finished
    /// model request (estimates aligned to `prompt`).
    #[serde(rename = "context_breakdown")]
    ContextBreakdown {
        prompt: usize,
        system_prompt: usize,
        user_prompt: usize,
        tool_defs: usize,
        user_request: usize,
        model_output: usize,
        tool_result: usize,
        cold_summary: usize,
        other: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<u64>,
    },
    #[serde(rename = "state")]
    State {
        running: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        stop_reason: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    #[serde(rename = "error")]
    Error { message: String },
    /// Non-fatal advisory (e.g. "conversation compacted"). A distinct severity from
    /// `Error` so a client can render it as a muted notice instead of a red error.
    #[serde(rename = "warning")]
    Warning {
        message: String,
        /// Committed compaction: post-compaction context tokens. Clients update the
        /// live context meter immediately (no usage frame follows a compaction).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tokens_after: Option<u32>,
        /// 提示所属的 assistant / user 消息 id（管线身份），与 `/chat` 的
        /// `ChatEvent::Warning` 同口径。缺省时客户端只能挂到“最后一条”，
        /// 于是通知会跟着时间线尾巴逐轮漂移；带上锚点才能冻结在所属回合。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
    },
    /// Auxiliary session persistence failed. Kept distinct from conversational
    /// warnings so browser clients render it outside the message timeline.
    #[serde(rename = "persistence_warning")]
    PersistenceWarning { message: String },
    #[serde(rename = "permission_request")]
    PermissionRequest {
        runtime_instance_id: String,
        generation: u64,
        request_id: u64,
        tool_name: String,
        reason: String,
        call_id: String,
        arguments: String,
    },
    #[serde(rename = "user_input_request")]
    UserInputRequest {
        request_id: u64,
        header: String,
        question: String,
        mode: String,
        options: Vec<serde_json::Value>,
        /// Present for a multi-question batch (each item is a `{header,question,mode,options}`
        /// object). Omitted for a single question — the webui then uses the flat fields above.
        #[serde(skip_serializing_if = "Option::is_none")]
        questions: Option<Vec<serde_json::Value>>,
        /// Whether to offer the "type your own answer" row (single question). Default true.
        custom: bool,
    },
    #[serde(rename = "user_input_resolved")]
    UserInputResolved { request_id: u64 },
    /// The STORED identity of the real user prompt this turn runs on (kernel
    /// `UserMessage` boundary). The visible bubble is already painted by the
    /// `user` echo — this only binds it to the transcript message id.
    #[serde(rename = "user_identified")]
    UserIdentified {
        message_id: String,
        turn_ordinal: u32,
    },
    /// 已落盘的显示通知（重试进度等）：同 `id` 原地更新，`display_seq` 是账本坐标。
    #[serde(rename = "display_notice")]
    DisplayNotice {
        session_id: String,
        id: String,
        display_seq: u64,
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        created_at: Option<u64>,
    },
    /// 后台调度产生的可见系统事件卡，与落盘 `Message.id` 同源。
    #[serde(rename = "visible_system_event")]
    VisibleSystemEvent {
        message_id: String,
        text: String,
        system_event: jeikcode_kernel::task_coordinator::SystemEventMeta,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_root_message_id: Option<String>,
        #[serde(default)]
        created_at_ms: u64,
    },
    /// 统一结构化系统通知：同 `event_id` 按 `revision` 原地刷新，按 `anchor_message_id` 因果落位。
    #[serde(rename = "system_notice")]
    SystemNotice {
        session_id: String,
        event_id: String,
        part_id: String,
        kind: jeikcode_kernel::event::NoticeKind,
        severity: jeikcode_kernel::event::NoticeSeverity,
        status: jeikcode_kernel::event::NoticeStatus,
        revision: u32,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor_message_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor_part_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at: Option<u64>,
    },
    /// One or more live inputs were folded into the active turn. The exact
    /// payload lets browser clients acknowledge their FIFO pending-steer UI
    /// without guessing from text deltas or turn terminals.
    #[serde(rename = "steered")]
    Steered {
        count: usize,
        inputs: Vec<jeikcode_kernel::event::SteeredInput>,
        client_input_ids: Vec<Option<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor_message_id: Option<String>,
    },
    #[serde(rename = "session_switched")]
    SessionSwitched { session_id: String },
    /// AI auto-renamed a session (daemon AI namer). Carries `session_id` so a
    /// tab only updates its title when IT is viewing that session — the live
    /// broadcast reaches every subscribed tab, so an unscoped update would flip
    /// the title of tabs viewing other sessions.
    #[serde(rename = "session_renamed")]
    SessionRenamed { session_id: String, name: String },
    /// Session execution status change (idle, running, compacting, aborted).
    #[serde(rename = "session_status")]
    SessionStatus { session_id: String, status: String },
    /// Working directory switched (any view's `/cd`). Every webui tab updates its
    /// path display + session-list filter to follow. Carries the absolute path.
    #[serde(rename = "working_dir")]
    WorkingDir { working_dir: String },
    /// 压缩后通知前端立即刷新上下文计数。
    #[serde(rename = "context_compacted")]
    ContextCompacted { session_id: String, tokens: u32 },
    /// Rate-limit hit: provider has throttled requests. Carries display-ready reset
    /// time and label so the webui can render a countdown notice instead of a generic error.
    #[serde(rename = "rate_limited")]
    RateLimited {
        reset_at_display: String,
        reset_label: String,
        secs_until_reset: Option<u64>,
        /// `true` = WaitAndRetry (kernel will sleep then retry automatically);
        /// `false` = Pause (kernel stopped the turn, user must act).
        #[serde(default)]
        auto_resuming: bool,
        /// Provider's own 429 message (no `HTTP …:` prefix), for the generic pause.
        #[serde(default)]
        server_message: Option<String>,
        /// 与 `Warning` 相同的回合锚点：限流提示属于发生限流的那一轮。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        event_id: Option<String>,
    },
}

#[derive(Default)]
struct NativeLiveWireProjector {
    tools: HashMap<String, (String, std::time::Instant)>,
    session_id: String,
    /// Streaming assistant-message identity + part counter (from
    /// `AgentEvent::AssistantMessage`), mirroring the `/chat` projector.
    current_message_id: Option<String>,
    part_seq: u32,
    last_part_kind: Option<String>,
    /// 本轮已通过 `SystemNotice` 收口终态错误的精确 `event_id`，用于按身份抑制伴随错误事件重复成卡。
    last_settled_error_notice_id: Option<String>,
    pending_rate_limit_notice: Option<(String, Option<String>)>,
}

impl NativeLiveWireProjector {
    /// Allocate the id set for the current streaming part `kind` (bumping
    /// `part_seq` on a kind change). `None` when no boundary has been seen.
    fn next_part_stamp(&mut self, kind: &str) -> (Option<String>, Option<String>, Option<u32>) {
        let message_id = self.current_message_id.clone();
        if self.last_part_kind.as_deref() != Some(kind) {
            self.part_seq += 1;
            self.last_part_kind = Some(kind.to_string());
        }
        let has_id = message_id.is_some();
        let part_id = message_id
            .as_ref()
            .map(|m| format!("{m}:{}:{kind}", self.part_seq));
        (message_id, part_id, has_id.then_some(self.part_seq))
    }

    /// Close the current streaming part so the next delta opens a fresh one.
    /// Called on tool boundaries: the run after a tool must carry its own
    /// `part_id` or a replay cannot converge the two runs separately.
    fn end_streaming_part(&mut self) {
        self.last_part_kind = None;
    }

    /// Anchor for a non-fatal notice (`warning` / `rate_limited`), mirroring the
    /// `/chat` projector: the streaming assistant round if one exists, otherwise
    /// the most recent assistant boundary. An idle manual compaction therefore
    /// anchors to the turn it drained instead of the timeline tail.
    fn notice_anchor(&self) -> Option<String> {
        self.current_message_id.clone()
    }

    #[cfg(test)]
    fn project(&mut self, event: crate::live_hub::LiveViewEvent) -> Option<LiveWireEvent> {
        self.project_at_generation(None, 0, event)
    }

    fn project_at_generation(
        &mut self,
        runtime_instance_id: Option<&str>,
        generation: u64,
        event: crate::live_hub::LiveViewEvent,
    ) -> Option<LiveWireEvent> {
        use jeikcode_capabilities::tools::{
            request_user_input::REQUEST_USER_INPUT_KIND, ApprovalRequest, APPROVAL_KIND,
        };
        use jeikcode_coding::CodingRuntimeEvent as Runtime;
        use jeikcode_kernel::event::AgentEvent as Kernel;

        // Boundary: remember the streaming assistant-message identity (boundary
        // marker carries no wire event of its own — return None).
        if let crate::live_hub::LiveViewEvent::Runtime(Runtime::Agent(Kernel::AssistantMessage {
            message_id,
        })) = &event
        {
            self.current_message_id = Some(message_id.clone());
            self.part_seq = 0;
            self.last_part_kind = None;
            self.last_settled_error_notice_id = None;
            return None;
        }
        // Identity-only boundary for the STORED user prompt: the `user` echo
        // already painted the bubble; this binds it to the transcript identity.
        if let crate::live_hub::LiveViewEvent::Runtime(Runtime::Agent(Kernel::UserMessage {
            message_id,
            turn_ordinal,
            ..
        })) = &event
        {
            self.last_settled_error_notice_id = None;
            return Some(LiveWireEvent::UserIdentified {
                message_id: message_id.clone(),
                turn_ordinal: *turn_ordinal,
            });
        }

        Some(match event {
            crate::live_hub::LiveViewEvent::CommandOutput(text) => {
                LiveWireEvent::CommandOutput { text }
            }
            crate::live_hub::LiveViewEvent::InputAccepted {
                input,
                client_input_id,
            } => LiveWireEvent::UserMessage {
                display_text: Some(input.display_text.unwrap_or_else(|| input.text.clone())),
                text: input.text,
                images: input
                    .images
                    .into_iter()
                    .map(|image| crate::ImageData {
                        media_type: image.media_type,
                        data: image.data,
                        missing: false,
                    })
                    .collect(),
                message_id: client_input_id.clone(),
                client_input_id,
            },
            crate::live_hub::LiveViewEvent::Steered {
                count,
                inputs,
                client_input_ids,
                anchor_message_id,
            } => LiveWireEvent::Steered {
                count,
                inputs,
                client_input_ids,
                anchor_message_id,
            },
            crate::live_hub::LiveViewEvent::RequestResolved { request_id, kind } => {
                if kind == jeikcode_capabilities::tools::request_user_input::REQUEST_USER_INPUT_KIND
                {
                    LiveWireEvent::UserInputResolved { request_id }
                } else {
                    return None;
                }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::Agent(event)) => match event {
                Kernel::TurnStarted => LiveWireEvent::State {
                    running: true,
                    stop_reason: None,
                    message: None,
                },
                Kernel::TextDelta(content) => {
                    let (message_id, part_id, part_seq) = self.next_part_stamp("text");
                    LiveWireEvent::TextDelta {
                        content,
                        message_id,
                        part_id,
                        part_seq,
                    }
                }
                Kernel::Reasoning(content) => {
                    let (message_id, part_id, part_seq) = self.next_part_stamp("reasoning");
                    LiveWireEvent::ReasoningDelta {
                        content,
                        message_id,
                        part_id,
                        part_seq,
                    }
                }
                Kernel::ToolStarted { call } => {
                    // Tool boundary: the post-tool prose is a new streaming part.
                    self.end_streaming_part();
                    self.tools.insert(
                        call.id.clone(),
                        (call.name.clone(), std::time::Instant::now()),
                    );
                    LiveWireEvent::ToolStart {
                        id: call.id,
                        name: call.name,
                        arguments: call.arguments,
                        message_id: self.current_message_id.clone(),
                    }
                }
                Kernel::ToolProgress { call_id, message } => {
                    // Match `/chat` ChatEvent projection: U+001E marks ephemeral
                    // latest-wins activity (subagent spinner); everything else is
                    // committed output the UI should append like a terminal.
                    if let Some(progress) = message.strip_prefix('\u{1e}') {
                        LiveWireEvent::ToolProgress {
                            id: call_id,
                            progress: progress.to_string(),
                        }
                    } else {
                        LiveWireEvent::ToolOutput {
                            id: call_id,
                            chunk: message,
                        }
                    }
                }
                Kernel::ToolResult { result } => {
                    let (name, started) = self
                        .tools
                        .remove(&result.call_id)
                        .unwrap_or_else(|| ("tool".into(), std::time::Instant::now()));
                    let (task_id, background_kind) = match result.background_meta {
                        Some(meta) => {
                            crate::publish_tasks_changed(&self.session_id);
                            (Some(meta.task_id), Some(meta.kind))
                        }
                        None => (None, None),
                    };
                    LiveWireEvent::ToolResult {
                        id: result.call_id,
                        name,
                        output: result.content,
                        success: !result.is_error,
                        duration_ms: started.elapsed().as_millis() as u64,
                        task_id,
                        background_kind,
                    }
                }
                Kernel::VisibleSystemEvent {
                    message_id,
                    text,
                    system_event,
                    turn_root_message_id,
                    created_at_ms,
                } => LiveWireEvent::VisibleSystemEvent {
                    message_id,
                    text,
                    system_event,
                    turn_root_message_id,
                    created_at_ms,
                },
                Kernel::Usage(meta) => LiveWireEvent::Tokens {
                    prompt: meta.tokens.prompt as usize,
                    completion: meta.tokens.completion as usize,
                    total: (meta.tokens.prompt + meta.tokens.completion) as usize,
                    cached: meta.tokens.cached as usize,
                    turn_id: meta.turn_id,
                },
                Kernel::Compacted {
                    bytes_before,
                    bytes_after,
                    committed: true,
                    ..
                } => {
                    crate::finish_compaction_phase(
                        &self.session_id,
                        crate::COMPACTION_OWNER_LIVE,
                        true,
                    );
                    let after_tokens = (bytes_after as f32 / 3.5).ceil() as usize;
                    let _ = bytes_before;
                    // /live 投影器只转发上下文计数刷新，不再双写 display 账本；
                    // 压缩边界通知卡片由 kernel紧随发出的 AgentEvent::SystemNotice 承担。
                    LiveWireEvent::ContextCompacted {
                        session_id: self.session_id.clone(),
                        tokens: after_tokens as u32,
                    }
                }
                Kernel::CompactionFailed { error, .. } => {
                    crate::finish_compaction_phase(
                        &self.session_id,
                        crate::COMPACTION_OWNER_LIVE,
                        true,
                    );
                    LiveWireEvent::Warning {
                        message: format!("Compaction failed: {error}"),
                        tokens_after: None,
                        message_id: self.notice_anchor(),
                    }
                }
                Kernel::CompactionStarted { .. } => {
                    crate::note_compaction_started(&self.session_id, crate::COMPACTION_OWNER_LIVE);
                    LiveWireEvent::SessionStatus {
                        session_id: self.session_id.clone(),
                        status: "compacting".to_string(),
                    }
                }
                Kernel::Compacted { .. } => {
                    // 空操作压缩同样发出过 CompactionStarted：必须结束阶段，
                    // 否则 `Compacting…` 会一直挂到回合/运行时结束。
                    crate::finish_compaction_phase(
                        &self.session_id,
                        crate::COMPACTION_OWNER_LIVE,
                        true,
                    );
                    return None;
                }
                Kernel::SystemNotice(notice) => {
                    if notice.kind == jeikcode_kernel::event::NoticeKind::RateLimit {
                        // 限流由紧随其后的 Kernel::RateLimited 结合浏览器多语言格式统一渲染；
                        // 在此暂存 event_id 与因果锚点，避免出现两张卡片。
                        self.pending_rate_limit_notice =
                            Some((notice.event_id, notice.anchor_message_id));
                        return None;
                    }
                    if notice.status == jeikcode_kernel::event::NoticeStatus::Settled
                        && notice.severity == jeikcode_kernel::event::NoticeSeverity::Error
                    {
                        self.last_settled_error_notice_id = Some(notice.event_id.clone());
                    }
                    LiveWireEvent::SystemNotice {
                        session_id: self.session_id.clone(),
                        event_id: notice.event_id,
                        part_id: notice.part_id,
                        kind: notice.kind,
                        severity: notice.severity,
                        status: notice.status,
                        revision: notice.revision,
                        text: notice.text,
                        anchor_message_id: notice
                            .anchor_message_id
                            .or_else(|| self.notice_anchor()),
                        anchor_part_id: notice.anchor_part_id,
                        created_at: None,
                    }
                }
                Kernel::Error { message, .. } => {
                    if self.last_settled_error_notice_id.is_some() {
                        return None;
                    }
                    LiveWireEvent::Error { message }
                }
                Kernel::Warning(message) => LiveWireEvent::Warning {
                    message: crate::localize_agent_warning(&message),
                    tokens_after: None,
                    message_id: self.notice_anchor(),
                },
                Kernel::RetryNotice {
                    notice_id,
                    part_id,
                    message,
                    attempt,
                    ..
                } => LiveWireEvent::SystemNotice {
                    session_id: self.session_id.clone(),
                    event_id: notice_id,
                    part_id,
                    kind: jeikcode_kernel::event::NoticeKind::Retry,
                    severity: jeikcode_kernel::event::NoticeSeverity::Warning,
                    status: jeikcode_kernel::event::NoticeStatus::Active,
                    revision: attempt.max(1),
                    text: message,
                    anchor_message_id: self.notice_anchor(),
                    anchor_part_id: None,
                    created_at: None,
                },
                Kernel::RateLimited {
                    reset_at_display,
                    reset_label,
                    secs_until_reset,
                    auto_resuming,
                    server_message,
                } => {
                    let (event_id, anchor) = self
                        .pending_rate_limit_notice
                        .take()
                        .map(|(id, a)| (Some(id), a))
                        .unwrap_or((None, None));
                    LiveWireEvent::RateLimited {
                        reset_at_display,
                        reset_label,
                        secs_until_reset,
                        auto_resuming,
                        server_message,
                        message_id: anchor.or_else(|| self.notice_anchor()),
                        event_id,
                    }
                }
                Kernel::ToolCallStreaming { .. }
                | Kernel::ToolBatchStarted { .. }
                | Kernel::ToolBatchCompleted { .. }
                | Kernel::Request { .. }
                | Kernel::Snapshot { .. }
                | Kernel::TurnComplete { .. }
                | Kernel::Cancelled => return None,
                // LiveHub emits a separate enriched `LiveViewEvent::Steered`
                // immediately after this runtime event. Projecting both creates
                // an unanchored duplicate first, which can strand the card at tail.
                Kernel::Steered { .. } => return None,
                _ => return None,
            },
            crate::live_hub::LiveViewEvent::Runtime(Runtime::Request(request)) => {
                if request.kind == APPROVAL_KIND {
                    let approval: ApprovalRequest = serde_json::from_value(request.payload).ok()?;
                    LiveWireEvent::PermissionRequest {
                        runtime_instance_id: runtime_instance_id?.to_string(),
                        generation,
                        request_id: request.id,
                        tool_name: approval.tool,
                        reason: "Requires approval".into(),
                        call_id: approval.call_id,
                        arguments: approval.args,
                    }
                } else if request.kind == REQUEST_USER_INPUT_KIND {
                    LiveWireEvent::UserInputRequest {
                        request_id: request.id,
                        header: request
                            .payload
                            .get("header")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        question: request
                            .payload
                            .get("question")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        mode: request
                            .payload
                            .get("mode")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("single")
                            .to_string(),
                        options: request
                            .payload
                            .get("options")
                            .and_then(serde_json::Value::as_array)
                            .cloned()
                            .unwrap_or_default(),
                        questions: request
                            .payload
                            .get("questions")
                            .and_then(serde_json::Value::as_array)
                            .cloned(),
                        custom: request
                            .payload
                            .get("custom")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(true),
                    }
                } else {
                    return None;
                }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::TurnFinished(completion)) => {
                let _ = crate::note_sleep_finished(&self.session_id);
                self.tools.clear();
                match completion {
                    jeikcode_coding::TurnCompletion::Completed { reason, .. } => {
                        LiveWireEvent::State {
                            running: false,
                            stop_reason: Some(crate::stop_reason_wire(reason).to_string()),
                            message: None,
                        }
                    }
                    jeikcode_coding::TurnCompletion::SnapshotUnavailable { error, .. } => {
                        LiveWireEvent::State {
                            running: false,
                            stop_reason: Some("snapshot_unavailable".into()),
                            message: Some(error.message),
                        }
                    }
                }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::ModeChanged { mode }) => {
                LiveWireEvent::Mode {
                    mode: mode.wire().into(),
                }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::ProviderChanged {
                provider, ..
            }) => LiveWireEvent::Provider { provider },
            crate::live_hub::LiveViewEvent::Runtime(Runtime::SessionNameSuggested { name }) => {
                LiveWireEvent::SessionRenamed {
                    session_id: self.session_id.clone(),
                    name,
                }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::SessionTitleSeeded { name }) => {
                LiveWireEvent::SessionRenamed {
                    session_id: self.session_id.clone(),
                    name,
                }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::SessionChanged(changed)) => {
                let session_id = changed.session_id?;
                self.session_id = session_id.clone();
                LiveWireEvent::SessionSwitched { session_id }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::WorkingDirectoryChanged(
                working_dir,
            )) => LiveWireEvent::WorkingDir {
                working_dir: jeikcode_capabilities::pathnorm::strip_verbatim_path(&working_dir)
                    .to_string_lossy()
                    .to_string(),
            },
            crate::live_hub::LiveViewEvent::Runtime(Runtime::ControllerWarning(message)) => {
                LiveWireEvent::Warning {
                    message: crate::localize_agent_warning(&message),
                    tokens_after: None,
                    message_id: self.notice_anchor(),
                }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::PersistenceWarning(message)) => {
                LiveWireEvent::PersistenceWarning { message }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::RuntimeStopped(exit)) => {
                crate::finish_compaction_phase(
                    &self.session_id,
                    crate::COMPACTION_OWNER_LIVE,
                    false,
                );
                crate::finish_sleep_phase(&self.session_id, false);
                self.tools.clear();
                LiveWireEvent::State {
                    running: false,
                    stop_reason: Some("runtime_stopped".into()),
                    message: Some(format!(
                        "coding runtime stopped: {:?}{}",
                        exit.reason,
                        if exit.forced { " (forced)" } else { "" }
                    )),
                }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::CompactionStarted { .. }) => {
                // 内核事件已在 runtime 层换成 CodingRuntimeEvent::CompactionStarted。
                crate::note_compaction_started(&self.session_id, crate::COMPACTION_OWNER_LIVE);
                LiveWireEvent::SessionStatus {
                    session_id: self.session_id.clone(),
                    status: "compacting".to_string(),
                }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::TurnSleepChanged { sleeping }) => {
                if sleeping {
                    crate::note_sleep_started(&self.session_id);
                } else {
                    crate::finish_sleep_phase(&self.session_id, true);
                }
                LiveWireEvent::SessionStatus {
                    session_id: self.session_id.clone(),
                    status: crate::running_status_for_session(&self.session_id).to_string(),
                }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::CompactionFinished {
                completion: CompactionCompletion::Completed(outcome),
            }) if outcome.committed => {
                crate::finish_compaction_phase(
                    &self.session_id,
                    crate::COMPACTION_OWNER_LIVE,
                    true,
                );
                // 压缩边界通知由 kernel 的 AgentEvent::SystemNotice 统一推送，
                // 不在此二次写盘或发送第二张提示卡片；只同步最新 context tokens。
                LiveWireEvent::ContextCompacted {
                    session_id: self.session_id.clone(),
                    tokens: outcome.estimated_tokens_after as u32,
                }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::CompactionFinished {
                completion: CompactionCompletion::Failed { error, .. },
            }) => {
                crate::finish_compaction_phase(
                    &self.session_id,
                    crate::COMPACTION_OWNER_LIVE,
                    true,
                );
                LiveWireEvent::Error {
                    message: format!("compact failed: {error}"),
                }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::CompactionFinished { .. }) => {
                // 自动压缩的空操作 / 中断：清阶段但不额外刷屏。
                crate::finish_compaction_phase(
                    &self.session_id,
                    crate::COMPACTION_OWNER_LIVE,
                    true,
                );
                return None;
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::ProviderUnavailable {
                reason,
                ..
            }) => LiveWireEvent::Error {
                message: reason.to_string(),
            },
            crate::live_hub::LiveViewEvent::Runtime(Runtime::ProviderReloadFinished(Err(
                error,
            ))) => LiveWireEvent::Error {
                message: format!("provider reload failed: {error}"),
            },
            crate::live_hub::LiveViewEvent::Runtime(Runtime::ProviderDeactivationFinished(
                Err(error),
            )) => LiveWireEvent::Error {
                message: format!("provider deactivation failed: {error}"),
            },
            crate::live_hub::LiveViewEvent::Runtime(Runtime::SnapshotRestoreFinished {
                result: Err(error),
                ..
            }) => LiveWireEvent::Error {
                message: format!("snapshot restore failed: {error}"),
            },
            crate::live_hub::LiveViewEvent::Runtime(Runtime::UndoFinished(Err(error))) => {
                LiveWireEvent::Error {
                    message: format!("undo failed: {error}"),
                }
            }
            crate::live_hub::LiveViewEvent::Runtime(Runtime::ContextBreakdown {
                request_id,
                breakdown,
            }) => LiveWireEvent::ContextBreakdown {
                prompt: breakdown.prompt,
                system_prompt: breakdown.system_prompt,
                user_prompt: breakdown.user_prompt,
                tool_defs: breakdown.tool_defs,
                user_request: breakdown.user_request,
                model_output: breakdown.model_output,
                tool_result: breakdown.tool_result,
                cold_summary: breakdown.cold_summary,
                other: breakdown.other,
                request_id: Some(request_id),
            },
            crate::live_hub::LiveViewEvent::SteerPending { .. }
            | crate::live_hub::LiveViewEvent::SteerCancelled { .. } => return None,
            crate::live_hub::LiveViewEvent::Runtime(_) => return None,
        })
    }
}

// ============================================================================
// Handlers: GET /live (SSE) + POST /live/message
// ============================================================================

/// 规范化前端传来的 session id（None/空字符串 → None）。
/// 仅做解析、不读盘；严格的历史加载由 native runtime 绑定流程负责。
fn parse_session_id(session_id_str: Option<String>) -> Option<String> {
    session_id_str.and_then(|id| {
        let id = id.trim();
        (!id.is_empty()).then(|| id.to_string())
    })
}

fn session_is_established(working_dir: &Path, session_id: &str) -> bool {
    jeikcode_capabilities::session::SessionManager::for_project(working_dir)
        .read_meta(session_id)
        .ok()
        .is_some_and(|meta| meta.message_count > 0 || meta.turn_count > 0)
}

pub(crate) fn persist_session_preferred_model(
    working_dir: &Path,
    session_id: &str,
    provider: &str,
) {
    let _ = jeikcode_capabilities::session::SessionManager::for_project(working_dir).update_meta(
        session_id,
        |meta| {
            meta.preferred_model = Some(provider.to_string());
        },
    );
}

fn provider_reload_required(
    active: &str,
    active_fingerprint: &str,
    requested: &str,
    requested_fingerprint: &str,
) -> bool {
    active != requested || active_fingerprint != requested_fingerprint
}

/// GET /live 查询参数。`session_id` 可选：提供时绑定到该 native session。
#[derive(serde::Deserialize, Default)]
pub(crate) struct LiveStreamQuery {
    #[serde(default)]
    pub session_id: Option<String>,
}

pub(crate) async fn live_stream(
    State(state): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<LiveStreamQuery>,
) -> impl IntoResponse {
    let working_dir = { state.project.read().await.working_dir.clone() };
    let wd = live_current_working_dir(&working_dir);
    let sid = parse_session_id(q.session_id);

    if let Some(session_id) = sid.clone() {
        if crate::native_live::should_use_registry_for_session(&session_id) {
            return live_stream_from_registry(wd, session_id)
                .await
                .into_response();
        }
    }

    let mode = live_session_approval_mode_async(sid.as_deref()).await;
    let join = match crate::native_live::ensure_headless_runtime(
        wd.clone(),
        live_current_provider(),
        native_runtime_mode(mode),
        sid,
    )
    .await
    {
        Ok(join) => join,
        Err(error) => {
            // Embedded TUI bound to another session — fall back to registry view.
            if let Some(session_id) = parse_session_id_from_embedded_mismatch(&error) {
                return live_stream_from_registry(wd, session_id)
                    .await
                    .into_response();
            }
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": error })),
            )
                .into_response();
        }
    };
    live_stream_from_hub_join(join).await.into_response()
}

fn parse_session_id_from_embedded_mismatch(error: &str) -> Option<String> {
    // "embedded runtime is bound to session \"A\", requested \"B\""
    let marker = "requested \"";
    let start = error.find(marker)? + marker.len();
    let rest = &error[start..];
    let end = rest.find('"')?;
    let id = &rest[..end];
    if id.is_empty() {
        None
    } else {
        Some(id.to_string())
    }
}

fn project_registry_event(
    projector: &mut NativeLiveWireProjector,
    sequenced: jeikcode_coding::session_runtime_registry::SequencedSessionEvent,
) -> Option<LiveWireEvent> {
    use jeikcode_coding::session_runtime_registry::SessionViewEvent;
    let runtime_instance_id = sequenced.runtime_instance_id.clone();
    let generation = sequenced.generation;
    if let Some(view) = sequenced.view {
        let live = match view {
            SessionViewEvent::InputAccepted {
                input,
                client_input_id,
            } => crate::live_hub::LiveViewEvent::InputAccepted {
                input,
                client_input_id,
            },
            SessionViewEvent::Steered {
                count,
                inputs,
                client_input_ids,
                anchor_message_id,
                ..
            } => crate::live_hub::LiveViewEvent::Steered {
                count,
                inputs,
                client_input_ids,
                anchor_message_id,
            },
            SessionViewEvent::SteerPending {
                text,
                display_text,
                images,
                client_input_id,
            } => crate::live_hub::LiveViewEvent::SteerPending {
                text,
                display_text,
                images,
                client_input_id,
            },
            SessionViewEvent::SteerCancelled {
                text,
                display_text,
                client_input_id,
            } => crate::live_hub::LiveViewEvent::SteerCancelled {
                text,
                display_text,
                client_input_id,
            },
            SessionViewEvent::CommandOutput(text) => {
                crate::live_hub::LiveViewEvent::CommandOutput(text)
            }
            SessionViewEvent::RequestResolved { request_id, kind } => {
                crate::live_hub::LiveViewEvent::RequestResolved { request_id, kind }
            }
        };
        return projector.project_at_generation(runtime_instance_id.as_deref(), generation, live);
    }
    sequenced.runtime.and_then(|runtime| {
        projector.project_at_generation(
            runtime_instance_id.as_deref(),
            generation,
            crate::live_hub::LiveViewEvent::Runtime(runtime),
        )
    })
}

async fn live_stream_from_registry(
    working_dir: std::path::PathBuf,
    session_id: String,
) -> axum::response::Response {
    let sid_clone = session_id.clone();
    let wd_clone = working_dir.clone();
    let prep = crate::spawn_blocking_isolated(move || {
        let mut snapshot =
            match crate::native_live::registry_session_snapshot(&wd_clone, &sid_clone) {
                Ok(snapshot) => snapshot,
                Err(error) => return Err((StatusCode::NOT_FOUND, error)),
            };
        // `/live` is another resume entrypoint: a `/chat` crash checkpoint must be
        // overlaid here too, before the snapshot becomes the runtime prefix.
        if let Some(partial) = jeikcode_capabilities::session::partial::load_global(&sid_clone) {
            let _ = crate::overlay_partial_stream(&mut snapshot.messages, &partial);
        }
        let bucket = jeikcode_capabilities::session::SessionManager::project_hash(&wd_clone);
        let session_name = match crate::legacy_convert::load_catalog_session_view_in_project(
            &bucket, &sid_clone,
        ) {
            Ok(Some(session)) => session.meta.name,
            Ok(None) => String::new(),
            Err(error) => return Err((StatusCode::NOT_FOUND, error.to_string())),
        };
        let snapshot_count = snapshot.messages.len();
        let (snapshot_offset, snapshot_tail) = snapshot_tail(&snapshot.messages);
        let mut snapshot_messages: Vec<crate::MessageInfo> = snapshot_tail
            .iter()
            .map(crate::MessageInfo::from_kernel)
            .collect();
        crate::stamp_turn_elapsed_on_last_assistants(&mut snapshot_messages, &[]);
        crate::attach_display_images(&mut snapshot_messages, &wd_clone, &sid_clone);
        Ok((
            snapshot_messages,
            snapshot_count,
            snapshot_offset,
            session_name,
        ))
    })
    .await;

    let (snapshot_messages, snapshot_count, snapshot_offset, session_name) = match prep {
        Ok(Ok(data)) => data,
        Ok(Err((status, error))) => {
            return (status, Json(serde_json::json!({ "error": error }))).into_response();
        }
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": format!("snapshot task panicked: {error}") })),
            )
                .into_response();
        }
    };

    let project_hash = crate::hash_path(&working_dir);
    let provider = live_current_provider();
    let (tx, out_rx) = mpsc::channel::<LiveWireEvent>(1024);
    // Snapshot + replay head is emitted ahead of the live bus and tagged
    // `replay: true`; only those frames may be de-duplicated client-side.
    let mut head: Vec<LiveWireEvent> = Vec::new();
    head.push(LiveWireEvent::Snapshot {
        messages: snapshot_messages,
        message_count: snapshot_count,
        offset: snapshot_offset,
        session_id: session_id.clone(),
        session_name,
        project_hash,
        provider,
        mode: live_current_mode_wire(),
        working_dir: jeikcode_capabilities::pathnorm::strip_verbatim_path(&working_dir)
            .to_string_lossy()
            .to_string(),
    });

    let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let (replay, mut rx) = match reg.subscribe_or_empty(&session_id, working_dir.clone(), None) {
        Ok(pair) => pair,
        Err(error) => {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": error.to_string() })),
            )
                .into_response();
        }
    };

    let mut projector = NativeLiveWireProjector {
        session_id: session_id.clone(),
        ..Default::default()
    };
    for sequenced in replay {
        if let Some(w) = project_registry_event(&mut projector, sequenced) {
            head.push(w);
        }
    }

    let sid_log = session_id.clone();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(sequenced) => {
                    if let Some(w) = project_registry_event(&mut projector, sequenced) {
                        match tx.try_send(w) {
                            Ok(()) => {}
                            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                                tracing::warn!(
                                    session_id = %sid_log,
                                    "closing lagging registry /live stream subscriber"
                                );
                                break;
                            }
                            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => break,
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    let _ = tx.try_send(LiveWireEvent::Error {
                        message: format!(
                            "registry live stream lagged by {skipped} events; reconnect"
                        ),
                    });
                    break;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let head_stream = futures::stream::iter(head).map(|wire| {
        let frame = live_wire_frame_json(&wire, true);
        log_live_frame_size(&wire, frame.len());
        Ok::<_, std::convert::Infallible>(Event::default().data(frame))
    });
    let live_stream = tokio_stream::wrappers::ReceiverStream::new(out_rx).map(|wire| {
        Ok::<_, std::convert::Infallible>(Event::default().data(live_wire_frame_json(&wire, false)))
    });
    let stream = head_stream.chain(live_stream);
    let mut resp = Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(std::time::Duration::from_secs(15))
                .text("ping"),
        )
        .into_response();
    resp.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-cache, no-transform"),
    );
    resp.headers_mut().insert(
        axum::http::HeaderName::from_static("x-accel-buffering"),
        axum::http::HeaderValue::from_static("no"),
    );
    resp
}

async fn live_stream_from_hub_join(join: crate::live_hub::LiveJoin) -> axum::response::Response {
    let snapshot_wd = join.binding.working_dir.clone();
    let sid_clone = join.binding.session_id.clone();
    let wd_clone = snapshot_wd.clone();
    let snapshot_arc = std::sync::Arc::clone(&join.snapshot);
    let prep = crate::spawn_blocking_isolated(move || {
        let mut snapshot = (*snapshot_arc).clone();
        // `/live` is another resume entrypoint: overlay any per-token checkpoint from
        // a crashed `/chat` turn before handing the snapshot to the runtime.
        if let Some(partial) = jeikcode_capabilities::session::partial::load_global(&sid_clone) {
            let _ = crate::overlay_partial_stream(&mut snapshot.messages, &partial);
        }
        let bucket = jeikcode_capabilities::session::SessionManager::project_hash(&wd_clone);
        let session_name = match crate::legacy_convert::load_catalog_session_view_in_project(
            &bucket, &sid_clone,
        ) {
            Ok(Some(session)) => session.meta.name,
            Ok(None) => String::new(),
            Err(error) => return Err((StatusCode::NOT_FOUND, error.to_string())),
        };
        let snapshot_count = snapshot.messages.len();
        let (snapshot_offset, snapshot_tail) = snapshot_tail(&snapshot.messages);
        let mut snapshot_messages: Vec<crate::MessageInfo> = snapshot_tail
            .iter()
            .map(crate::MessageInfo::from_kernel)
            .collect();
        crate::stamp_turn_elapsed_on_last_assistants(&mut snapshot_messages, &[]);
        // Re-attach display-only images (VL-preprocessed originals) so a refresh — which
        // rebuilds from the kernel snapshot (image stripped) — shows the thumbnail, not the
        // "missing image" placeholder. Same sidecar the HTTP session-load path reads.
        crate::attach_display_images(&mut snapshot_messages, &wd_clone, &sid_clone);
        Ok((
            snapshot_messages,
            snapshot_count,
            snapshot_offset,
            session_name,
        ))
    })
    .await;

    let (snapshot_messages, snapshot_count, snapshot_offset, session_name) = match prep {
        Ok(Ok(data)) => data,
        Ok(Err((status, error))) => {
            return (status, Json(serde_json::json!({ "error": error }))).into_response();
        }
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": format!("snapshot task panicked: {error}") })),
            )
                .into_response();
        }
    };

    let project_hash = crate::hash_path(&snapshot_wd);
    let (tx, out_rx) = mpsc::channel::<LiveWireEvent>(1024);
    // Snapshot + replay head is emitted ahead of the live bus and tagged
    // `replay: true`; only those frames may be de-duplicated client-side.
    let mut head: Vec<LiveWireEvent> = Vec::new();
    head.push(LiveWireEvent::Snapshot {
        messages: snapshot_messages,
        message_count: snapshot_count,
        offset: snapshot_offset,
        session_id: join.binding.session_id.clone(),
        session_name,
        project_hash,
        provider: join.binding.provider.clone(),
        mode: live_current_mode_wire(),
        working_dir: jeikcode_capabilities::pathnorm::strip_verbatim_path(&snapshot_wd)
            .to_string_lossy()
            .to_string(),
    });
    // 连上来的第一帧携带权威运行状态：客户端不靠 replay 是否恰好包含终态，
    // 也不靠轮询。重试中/已结束都能在重连时立即收敛。
    head.push(LiveWireEvent::State {
        running: join.turn_active,
        stop_reason: None,
        message: None,
    });
    let mut projector = NativeLiveWireProjector {
        session_id: join.binding.session_id.clone(),
        ..Default::default()
    };
    let runtime_instance_id = join.binding.runtime_instance_id.clone();
    for observation in join.replay {
        if let Some(w) = projector.project_at_generation(
            Some(&runtime_instance_id),
            observation.generation,
            observation.event,
        ) {
            head.push(w);
        }
    }
    let binding_id = join.binding.id;
    let sid_log = join.binding.session_id.clone();
    let mut rx = join.receiver;
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(observation) if observation.binding_id == binding_id => {
                    if let Some(w) = projector.project_at_generation(
                        Some(&runtime_instance_id),
                        observation.generation,
                        observation.event,
                    ) {
                        match tx.try_send(w) {
                            Ok(()) => {}
                            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                                tracing::warn!(
                                    session_id = %sid_log,
                                    "closing lagging hub /live stream subscriber"
                                );
                                break;
                            }
                            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => break,
                        }
                    }
                }
                Ok(_) => break,
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    let _ = tx.try_send(LiveWireEvent::Error {
                        message: format!("live stream lagged by {skipped} events; reconnect"),
                    });
                    break;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let head_stream = futures::stream::iter(head).map(|wire| {
        let frame = live_wire_frame_json(&wire, true);
        log_live_frame_size(&wire, frame.len());
        Ok::<_, std::convert::Infallible>(Event::default().data(frame))
    });
    let live_stream = tokio_stream::wrappers::ReceiverStream::new(out_rx).map(|wire| {
        Ok::<_, std::convert::Infallible>(Event::default().data(live_wire_frame_json(&wire, false)))
    });
    let stream = head_stream.chain(live_stream);
    let mut resp = Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(std::time::Duration::from_secs(15))
                .text("ping"),
        )
        .into_response();
    resp.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-cache, no-transform"),
    );
    resp.headers_mut().insert(
        axum::http::HeaderName::from_static("x-accel-buffering"),
        axum::http::HeaderValue::from_static("no"),
    );
    resp
}

#[derive(serde::Deserialize)]
pub(crate) struct LiveMessageReq {
    pub message: String,
    /// Opaque browser-generated correlation id. It is projected back on input
    /// echo and steer acknowledgement, but never enters model context.
    #[serde(default)]
    pub client_input_id: Option<String>,
    #[serde(default)]
    pub images: Vec<crate::ImageInput>,
    /// webui 选中的模型（provider 名）。Some 时切换当前绑定 runtime。
    #[serde(default)]
    pub provider: Option<String>,
    /// 调用方的当前 session_id。
    #[serde(default)]
    pub session_id: Option<String>,
}

/// Apply the shared daemon image-preprocessing policy to one user caption.
///
/// The caller keeps the original images in its persisted/display conversation. A changed
/// return value means the runtime input must clear those images because the returned text
/// already contains either the VL description or an explicit failure marker.
pub(crate) async fn preprocess_image_caption(
    config: &Config,
    active_model: &str,
    working_dir: &std::path::Path,
    session_id: Option<&str>,
    message: &str,
    images: &[ImageContent],
) -> String {
    use jeikcode_coding::vision::{
        run_vl_caption, should_skip, vl_model_display, PreprocessOutcome,
    };
    // Short-circuit: no images, or the main model already accepts images.
    // Prefer the resolved selection's config/protocol flag over model-name guessing.
    let supports_vision = config
        .resolve_model(None)
        .ok()
        .filter(|r| r.model == active_model || r.selection_id == active_model)
        .map(|r| r.accepts_images())
        .or_else(|| {
            config.logical_models().into_iter().find_map(|(id, m)| {
                (m.model == active_model || id == active_model)
                    .then(|| {
                        config
                            .resolve_model(Some(&id))
                            .ok()
                            .map(|r| r.accepts_images())
                    })
                    .flatten()
            })
        })
        .unwrap_or_else(|| {
            // Last resort: protocol default (openai/anthropic opt-in false) if we know the type.
            config
                .provider_config_for_selection(active_model)
                .map(|p| p.accepts_images())
                .unwrap_or(false)
        });
    if should_skip(supports_vision, !images.is_empty()) {
        return message.to_string();
    }
    // Nothing configured (None or empty) ⇒ pass through unchanged (Skipped).
    let Some(vl_name) = config
        .vision_preprocessor_provider
        .clone()
        .filter(|s| !s.is_empty())
    else {
        return message.to_string();
    };
    // Configured but absent from `config.providers` ⇒ Failed (mirror the retired
    // core `maybe_preprocess`): fold the failure marker so the caller strips the
    // images — otherwise raw image bytes reach a text-only model (HTTP 400).
    let Some(vl_pc) = config.provider_config_for_selection(&vl_name) else {
        return fold_vl_failure(message);
    };
    let vl_model = vl_model_display(&vl_pc.model).to_string();
    // Build the one-off VL provider via the daemon's native chain (the SAME
    // chain `/chat` and `/compact` use), yielding a kernel-native provider —
    // no core provider. `build` may block on auth I/O (gateway token) → run it
    // off the async runtime. `session_id` is bound at build so the VL call
    // rides the same upstream account/replica as the main turn.
    let coding_cfg = crate::kernel_runtime::coding_config_from_runtime(&chat_runtime_config(
        config,
        &vl_name,
        working_dir,
    ));
    let factory = crate::runtime_host::coding_provider_factory();
    let sid = session_id.filter(|s| !s.is_empty()).map(|s| s.to_string());
    let provider =
        match tokio::task::spawn_blocking(move || factory.build(&coding_cfg, sid.as_deref())).await
        {
            Ok(Ok(p)) => p,
            _ => return fold_vl_failure(message),
        };
    match run_vl_caption(provider, vl_model, message, images).await {
        PreprocessOutcome::Skipped => message.to_string(),
        PreprocessOutcome::Replaced { text, vl_model } => {
            if message.trim().is_empty() {
                format!("[图片内容（由 {vl_model} 识别）]\n{text}")
            } else {
                format!("{message}\n\n[图片内容（由 {vl_model} 识别）]\n{text}")
            }
        }
        PreprocessOutcome::Failed { .. } => fold_vl_failure(message),
    }
}

/// Fold the `[图片识别失败]` marker into a caption (VL build/stream failure). The
/// marker string is byte-identical to the CLI `apply_outcome` failure path so
/// `text_carries_vl_caption` + tuix `split_live_inputs` pair images correctly.
fn fold_vl_failure(message: &str) -> String {
    if message.trim().is_empty() {
        "[图片识别失败]".to_string()
    } else {
        format!("{message}\n\n[图片识别失败]")
    }
}

/// Whether `text` is a VL-preprocessed caption produced by [`preprocess_image_caption`]
/// (image described, or recognition failed) rather than the user's own words. The two
/// markers are the canonical signal the daemon uses to decide the raw image must NOT
/// reach a text-only model. Centralized so the runtime-strip and the webui-echo split
/// agree on one definition instead of open-coding the marker strings at each site.
fn text_carries_vl_caption(text: &str) -> bool {
    text.contains("[图片内容（由") || text.contains("[图片识别失败]")
}

/// Stash a VL-preprocessed submission's ORIGINAL images into the session's display-only
/// sidecar so another client (or a page refresh) re-attaches the thumbnail. No-op unless
/// the runtime text carries a VL caption — i.e. the image was stripped from the model
/// conversation, leaving the persisted snapshot image-less — AND at least one image exists.
/// Both the `/live` and `/chat` VL-strip paths call this; the `/chat` path previously
/// skipped it, so reloading clients (other users) saw only the "missing image" placeholder.
#[cfg(test)]
fn stash_vl_display_images(
    working_dir: &std::path::Path,
    session_id: &str,
    runtime_text: &str,
    original_images: &[ImageContent],
) {
    if !text_carries_vl_caption(runtime_text) || original_images.is_empty() {
        return;
    }
    // Ensure the project sessions dir exists: `append_display_images` is best-effort and
    // never creates it, and on `/chat` a brand-new session's first turn can reach here
    // before any snapshot save has created the dir — without this the sidecar write would
    // silently fail and the image would still be lost after refresh.
    let _ = std::fs::create_dir_all(
        jeikcode_capabilities::session::SessionManager::for_project(working_dir).root(),
    );
    let display: Vec<crate::ImageData> = original_images
        .iter()
        .map(|image| crate::ImageData {
            media_type: image.media_type.clone(),
            data: image.data.clone(),
            missing: false,
        })
        .collect();
    crate::append_display_images(working_dir, session_id, display);
}

/// Async wrapper around [`stash_vl_display_images`] that offloads sidecar directory
/// creation and JSONL writes to `tokio::task::spawn_blocking`.
async fn stash_vl_display_images_async(
    working_dir: &std::path::Path,
    session_id: &str,
    runtime_text: &str,
    original_images: &[ImageContent],
) {
    if !text_carries_vl_caption(runtime_text) || original_images.is_empty() {
        return;
    }
    let wd = working_dir.to_path_buf();
    let sid = session_id.to_string();
    let display: Vec<crate::ImageData> = original_images
        .iter()
        .map(|image| crate::ImageData {
            media_type: image.media_type.clone(),
            data: image.data.clone(),
            missing: false,
        })
        .collect();
    let _ = crate::spawn_blocking_isolated(move || {
        let _ = std::fs::create_dir_all(
            jeikcode_capabilities::session::SessionManager::for_project(&wd).root(),
        );
        crate::append_display_images(&wd, &sid, display);
    })
    .await;
}

/// 对 live 输入做视觉预处理：主模型不支持视觉时，用 VL 模型把图片转文字拼进 caption
/// （原图始终保留在 MultiPart 里用于缩略图渲染）。与 `/chat` 路径共享
/// [`preprocess_image_caption`]；任何 config/provider 加载失败都降级为原文，不阻断发送。
/// `provider_name` 为本轮已解析的主 provider，
/// 仅用其模型名判定是否原生支持视觉。
async fn preprocess_live_caption(
    message: &str,
    images: &[ImageContent],
    provider_name: Option<&str>,
    session_id: Option<&str>,
    working_dir: &std::path::Path,
) -> String {
    if images.is_empty() {
        return message.to_string();
    }
    let config = match Config::load(&Config::default_path()) {
        Ok(c) => c,
        Err(_) => return message.to_string(),
    };
    // The main model name is what decides vision-capability (`should_skip`); the
    // one-off VL request rides `session_id` onto the same upstream account.
    let name = resolve_provider_name(&config, provider_name);
    let active_model = match config.provider_config_for_selection(&name) {
        Some(pc) => pc.model.clone(),
        None => return message.to_string(),
    };
    preprocess_image_caption(
        &config,
        &active_model,
        working_dir,
        session_id,
        message,
        images,
    )
    .await
}

pub(crate) async fn live_message(
    State(state): State<AppState>,
    Extension(_client_mode): Extension<crate::SessionMode>,
    Json(req): Json<LiveMessageReq>,
) -> impl IntoResponse {
    let working_dir = { state.project.read().await.working_dir.clone() };
    let sid = parse_session_id(req.session_id);
    let requested_provider = req.provider.clone();
    let bootstrap_provider = requested_provider
        .clone()
        .unwrap_or_else(live_current_provider);
    if !bootstrap_provider.trim().is_empty() {
        let acc = jeikcode_config::ConfigStore::default_store()
            .read()
            .ok()
            .and_then(|snap| {
                snap.config
                    .logical_models()
                    .get(&bootstrap_provider)
                    .map(|m| m.account.clone())
            });
        crate::provider_activity::record_model_used(acc.as_deref(), &bootstrap_provider);
    }

    // Multi-view: if this session is live in the registry but not the hub
    // binding, submit through the registry handle so TUI-owned sessions stay
    // reachable from WebUI/--host without rebinding the hub.
    if let Some(session_id) = sid.clone() {
        if crate::native_live::should_use_registry_for_session(&session_id) {
            let wd = if let Some(draft_dir) =
                crate::native_live::session_draft_working_dir(&session_id)
            {
                draft_dir
            } else {
                let sid_lookup = session_id.clone();
                if let Ok(Ok(Some(resolved))) = crate::spawn_blocking_isolated(move || {
                    crate::resolve_session_by_id(&sid_lookup)
                })
                .await
                {
                    PathBuf::from(resolved.meta.working_dir)
                } else {
                    live_current_working_dir(&working_dir)
                }
            };
            let registry =
                jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
            if registry.handle(&session_id).is_none() {
                let mode = live_session_approval_mode_async(Some(&session_id)).await;
                if let Err(error) = crate::native_live::ensure_registry_runner(
                    wd.clone(),
                    bootstrap_provider.clone(),
                    native_runtime_mode(mode),
                    session_id.clone(),
                )
                .await
                {
                    return Json(serde_json::json!({ "accepted": false, "error": error }));
                }
            }
            // Mirror the hub-execution path: when the request carries an explicit
            // `provider` that differs from the registry-bound one, reassemble the
            // handle's provider before submitting. Without this, a session whose
            // runner was spawned on an earlier model keeps using that model
            // even after `postLiveProvider` persisted `preferred_model` to the
            // session metadata. Mirroring `live_provider`'s rejection semantics,
            // an active turn short-circuits with `active_turn: true` so the
            // client can revert its optimistic selection and prompt the user to
            // stop the turn first.
            if let Some(requested) = requested_provider.as_deref() {
                if let Some(handle) = registry.handle(&session_id) {
                    let reload_config = jeikcode_config::ConfigStore::default_store()
                        .read()
                        .map(|s| s.config)
                        .unwrap_or_else(|_| {
                            Config::load(&Config::default_path()).unwrap_or_default()
                        });
                    if !reload_config.selection_exists(requested) {
                        return Json(serde_json::json!({
                            "accepted": false,
                            "error": format!("provider {requested:?} not found"),
                        }));
                    }
                    let requested_fingerprint =
                        match crate::native_live::session_provider_fingerprint(
                            &reload_config,
                            requested,
                            &wd,
                            Some(&session_id),
                        ) {
                            Ok(fp) => fp,
                            Err(error) => {
                                return Json(serde_json::json!({
                                    "accepted": false,
                                    "error": error,
                                }));
                            }
                        };
                    let needs_reload = registry
                        .provider_fingerprint(&session_id)
                        .as_deref()
                        .map(|bound| bound != requested_fingerprint.as_str())
                        .unwrap_or(true);
                    if needs_reload {
                        use jeikcode_coding::runtime::RuntimePhase;
                        match handle.status().phase {
                            RuntimePhase::InTurn | RuntimePhase::WaitingApproval => {
                                return Json(serde_json::json!({
                                    "accepted": false,
                                    "active_turn": true,
                                    "error": "a turn is running; stop it before switching the model",
                                }));
                            }
                            _ => {}
                        }
                        let runtime_config = session_live_runtime_config(
                            &reload_config,
                            requested,
                            &wd,
                            Some(&session_id),
                        );
                        let next =
                            crate::kernel_runtime::coding_config_from_runtime(&runtime_config);
                        if let Err(error) = handle.reassemble_provider(next).await {
                            let active_turn = matches!(
                                error,
                                jeikcode_coding::runtime::RuntimeError::Busy
                                    | jeikcode_coding::runtime::RuntimeError::Unavailable
                            );
                            return Json(serde_json::json!({
                                "accepted": false,
                                "active_turn": active_turn,
                                "error": format!("registry provider reload rejected: {error:?}"),
                            }));
                        }
                        registry.set_provider_fingerprint(
                            &session_id,
                            Some(requested_fingerprint.clone()),
                        );
                    }
                }
            }
            if registry.handle(&session_id).is_some() {
                let original_images: Vec<ImageContent> = req
                    .images
                    .into_iter()
                    .map(|image| ImageContent {
                        media_type: image.media_type,
                        data: image.data,
                        origin: Some(jeikcode_kernel::message::ImageOriginMeta::user_input()),
                    })
                    .collect();
                let provider_name = requested_provider.unwrap_or_else(live_current_provider);
                let runtime_text = preprocess_live_caption(
                    &req.message,
                    &original_images,
                    Some(&provider_name),
                    Some(&session_id),
                    &wd,
                )
                .await;
                stash_vl_display_images_async(&wd, &session_id, &runtime_text, &original_images)
                    .await;
                let (runtime_input, echo_input) =
                    split_live_inputs(req.message, original_images, runtime_text);
                return match crate::native_live::submit_via_registry(
                    &session_id,
                    runtime_input,
                    echo_input,
                    req.client_input_id,
                )
                .await
                {
                    Ok(jeikcode_coding::SubmitReceipt::Started {
                        generation,
                        turn_id,
                    }) => Json(serde_json::json!({
                        "accepted": true,
                        "disposition": "started",
                        "generation": generation,
                        "turn_id": turn_id,
                    })),
                    Ok(jeikcode_coding::SubmitReceipt::Steered {
                        generation,
                        turn_id,
                    }) => Json(serde_json::json!({
                        "accepted": true,
                        "disposition": "steered",
                        "generation": generation,
                        "turn_id": turn_id,
                    })),
                    Err(error) => Json(serde_json::json!({
                        "accepted": false,
                        "error": error,
                    })),
                };
            }
        }
    }

    let mode = live_session_approval_mode_async(sid.as_deref()).await;
    let join = match crate::native_live::ensure_headless_runtime(
        live_current_working_dir(&working_dir),
        bootstrap_provider,
        native_runtime_mode(mode),
        sid,
    )
    .await
    {
        Ok(join) => join,
        Err(error) => {
            return Json(serde_json::json!({ "accepted": false, "error": error }));
        }
    };
    let active_provider = join.binding.provider.clone();
    let mut provider_name = active_provider.clone();
    if let Some(requested_provider) = requested_provider {
        let config = match Config::load(&Config::default_path()) {
            Ok(config) => config,
            Err(error) => {
                return Json(serde_json::json!({
                    "accepted": false,
                    "error": format!("load provider config failed: {error}"),
                }));
            }
        };
        if !config.selection_exists(&requested_provider) {
            return Json(serde_json::json!({
                "accepted": false,
                "error": format!("provider {requested_provider:?} not found"),
            }));
        }
        let requested_fingerprint = match crate::native_live::session_provider_fingerprint(
            &config,
            &requested_provider,
            &join.binding.working_dir,
            Some(&join.binding.session_id),
        ) {
            Ok(fingerprint) => fingerprint,
            Err(error) => {
                return Json(serde_json::json!({ "accepted": false, "error": error }));
            }
        };
        if provider_reload_required(
            &active_provider,
            &join.binding.provider_fingerprint,
            &requested_provider,
            &requested_fingerprint,
        ) {
            let runtime_config = session_chat_runtime_config(
                &config,
                &requested_provider,
                &join.binding.working_dir,
                Some(&join.binding.session_id),
            );
            let next = crate::kernel_runtime::coding_config_from_runtime(&runtime_config);
            if let Err(error) =
                crate::native_live::reload_provider(&join.binding, next, requested_fingerprint)
                    .await
            {
                // Same active-turn flag as /live/provider so the client can tell the
                // user to stop the turn rather than showing a raw error.
                let active_turn = matches!(error, crate::live_hub::HubError::ActiveTurn);
                return Json(serde_json::json!({
                    "accepted": false,
                    "active_turn": active_turn,
                    "error": format!("provider reload rejected: {error:?}"),
                }));
            }
        }
        provider_name = requested_provider;
    }
    let original_images: Vec<ImageContent> = req
        .images
        .into_iter()
        .map(|image| ImageContent {
            media_type: image.media_type,
            data: image.data,
            origin: Some(jeikcode_kernel::message::ImageOriginMeta::user_input()),
        })
        .collect();
    let runtime_text = preprocess_live_caption(
        &req.message,
        &original_images,
        Some(&provider_name),
        Some(&join.binding.session_id),
        &join.binding.working_dir,
    )
    .await;
    // VL preprocessing produced a caption ⇒ the runtime strips the image from the
    // conversation (it must never re-enter model context — see estimate_tokens). Stash the
    // originals in the display-only sidecar so a page refresh re-attaches the thumbnail.
    stash_vl_display_images_async(
        &join.binding.working_dir,
        &join.binding.session_id,
        &runtime_text,
        &original_images,
    )
    .await;
    let (runtime_input, echo_input) = split_live_inputs(req.message, original_images, runtime_text);
    match crate::native_live::submit_confirmed_with_echo(
        runtime_input,
        echo_input,
        req.client_input_id,
    )
    .await
    {
        Ok(jeikcode_coding::SubmitReceipt::Started {
            generation,
            turn_id,
        }) => Json(serde_json::json!({
            "accepted": true,
            "disposition": "started",
            "generation": generation,
            "turn_id": turn_id,
        })),
        Ok(jeikcode_coding::SubmitReceipt::Steered {
            generation,
            turn_id,
        }) => Json(serde_json::json!({
            "accepted": true,
            "disposition": "steered",
            "generation": generation,
            "turn_id": turn_id,
        })),
        Err(error) => Json(serde_json::json!({
            "accepted": false,
            "error": format!("live submit rejected: {error:?}"),
        })),
    }
}

/// Split a submitted live message into the input fed to the model (`runtime`) vs the
/// input echoed to the live view (`echo`). BOTH keep the user's original image: the
/// runtime conversation must carry it so the image PERSISTS and reappears after a page
/// refresh (previously the sync path stripped it here, so the saved session had no
/// image). The raw bytes never reach a text-only model anyway — the provider adapter
/// degrades images at the wire when the model lacks vision (openai_compat
/// `supports_vision`). The two inputs differ only in TEXT: the runtime gets the VL
/// caption (the image description the text model needs) while the echo keeps the
/// user's ORIGINAL words, so the machine caption never overwrites what the user typed.
///
/// NOTE: relies on the active adapter degrading images for a non-vision model. That
/// holds for the default openai_compat providers; a non-degrading adapter with a
/// a text-only model) would need its own `supports_vision` gate — tracked separately.
fn split_live_inputs(
    message: String,
    original_images: Vec<jeikcode_kernel::message::ImageContent>,
    runtime_text: String,
) -> (jeikcode_coding::UserInput, jeikcode_coding::UserInput) {
    let display = (runtime_text != message).then(|| message.clone());
    (
        jeikcode_coding::UserInput {
            text: runtime_text,
            images: original_images.clone(),
            id: None,
            display_text: display,
        },
        jeikcode_coding::UserInput {
            text: message,
            images: original_images,
            id: None,
            display_text: None,
        },
    )
}

/// POST /live/stop — cancel the turn shared by the TUI and synchronized webui tabs.
#[derive(serde::Deserialize, Default)]
pub(crate) struct LiveStopReq {
    #[serde(default)]
    pub session_id: Option<String>,
}

pub(crate) async fn live_stop(
    axum::extract::Query(q): axum::extract::Query<LiveStopReq>,
) -> impl IntoResponse {
    let session_id = parse_session_id(q.session_id);
    let accepted = if let Some(ref session_id) = session_id {
        if crate::native_live::prefer_registry_live_stream(&session_id) {
            crate::native_live::cancel_via_registry(&session_id).is_ok()
        } else {
            crate::native_live::cancel_confirmed().await.is_ok()
        }
    } else {
        crate::native_live::cancel_confirmed().await.is_ok()
    };
    if let Some(ref sid) = session_id {
        jeikcode_capabilities::tools::task::cancel_subagents_for_session(sid);
        jeikcode_capabilities::tools::bash_runtime::cancel_tasks_for_session(
            sid,
            jeikcode_kernel::task_coordinator::CancelScope::TurnForegroundOnly,
        );
    }
    Json(serde_json::json!({ "accepted": accepted }))
}

#[derive(serde::Deserialize)]
pub(crate) struct LiveSwitchSessionReq {
    pub session_id: String,
}

/// POST /live/switch_session — change the WebUI/TUI *view* to an existing session.
///
/// OpenCode model: never reconfigure the bound CodingRuntime. The hub projects
/// another transcript; execution for other sessions is unaffected. `active_turn`
/// is not returned for view switches.
pub(crate) async fn live_switch_session_endpoint(
    State(state): State<AppState>,
    Json(req): Json<LiveSwitchSessionReq>,
) -> impl IntoResponse {
    match crate::native_live::resume_session(req.session_id).await {
        Ok(changed) => {
            crate::update_project_state(&mut *state.project.write().await, &changed.working_dir);
            Json(serde_json::json!({ "ok": true }))
        }
        Err(error) => Json(serde_json::json!({
            "ok": false,
            "active_turn": false,
            "error": format!("session switch rejected: {error:?}"),
        })),
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct LiveProviderReq {
    pub provider: String,
    #[serde(default)]
    pub session_id: Option<String>,
}

/// POST /live/provider — webui 切换模型即时同步。
///
/// 与"发送消息才带 provider"不同，下拉框一变就调本端点，让对端立即跟随而无需先发消息。
/// 该端点仍是 live runtime 的即时切换接口；TUI `/model` 另会更新新会话默认值。
///
/// 同一份选择必须广播到所有实例（`model_config`）：它们各自的下拉框与会话缓存
/// 都按这一份渲染；本轮仍在跑时按 `deferred` 接受，停止后下一轮自然生效。
fn model_config_ok(
    session_id: Option<&str>,
    provider: &str,
    deferred: bool,
) -> Json<serde_json::Value> {
    crate::publish_model_config(session_id, Some(provider), None, deferred);
    Json(serde_json::json!({
        "ok": true,
        "deferred": deferred,
        // Back-compat alias consumed by the WebUI selector.
        "active_turn": deferred,
    }))
}

fn model_config_queued(session_id: Option<&str>, provider: &str) -> Json<serde_json::Value> {
    // Not deferred to the next TURN: the switch is accepted for the next model
    // ROUND of the running turn. The UI must keep the selection and show a
    // "switching at the next round" hint instead of rolling back.
    crate::publish_model_config(session_id, Some(provider), None, false);
    Json(serde_json::json!({
        "ok": true,
        "deferred": false,
        "active_turn": true,
        "queued": true,
    }))
}

enum QueueRuntimeSwitchOutcome {
    /// 已排入下一小轮边界生效。
    Queued,
    /// 未启用运行中切换或无法排队，延后至下个完整回合。
    Deferred,
}

/// Queue a provider for the next kernel round without stopping the active turn.
/// Returns `(requested_at, provider_name, model, reasoning_effort)` for the ops log/UI.
async fn queue_runtime_model_switch(
    handle: &jeikcode_coding::CodingRuntimeHandle,
    runtime_config: &jeikcode_coding::CodingRuntimeConfig,
) -> Result<(u64, String, String, Option<String>), jeikcode_coding::RuntimeError> {
    let next = crate::kernel_runtime::coding_config_from_runtime(runtime_config);
    let provider_name = next.provider_name.clone();
    let model = next.model.clone();
    let reasoning_effort = next
        .chat_options
        .reasoning_effort
        .as_ref()
        .map(|effort| effort.as_str().to_string());
    let requested_at = handle
        .swap_provider_for_next_round(next, provider_name.clone(), model.clone())
        .await?;
    Ok((requested_at, provider_name, model, reasoning_effort))
}

/// 若已开启运行中切换模型，则在活跃运行态上排队登记下一小轮热切换（切模型与改思考等级共用）。
#[allow(clippy::too_many_arguments)]
async fn try_queue_runtime_switch(
    handle: &jeikcode_coding::CodingRuntimeHandle,
    config: &Config,
    provider_selection: &str,
    working_dir: &std::path::Path,
    session_id: Option<&str>,
    registry_managed: bool,
    hub_binding: Option<&crate::live_hub::LiveBinding>,
) -> QueueRuntimeSwitchOutcome {
    if !crate::api_config::runtime_model_switch_enabled() {
        return QueueRuntimeSwitchOutcome::Deferred;
    }
    let Some(sid) = session_id else {
        return QueueRuntimeSwitchOutcome::Deferred;
    };
    let runtime_config = if registry_managed {
        session_live_runtime_config(config, provider_selection, working_dir, Some(sid))
    } else {
        session_chat_runtime_config(config, provider_selection, working_dir, Some(sid))
    };
    if let Ok((requested_at, provider_name, model, reasoning_effort)) =
        queue_runtime_model_switch(handle, &runtime_config).await
    {
        log_model_switch_queued_async(
            working_dir.to_path_buf(),
            sid.to_string(),
            provider_name,
            model,
            reasoning_effort,
            requested_at,
        )
        .await;
        if registry_managed {
            // 仅已排队尚未应用时清空旧指纹，避免本轮直接结束而未消费切换时误判后续切换为已命中。
            jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global()
                .set_provider_fingerprint(&sid.to_string(), None);
        }
        if let Some(binding) = hub_binding {
            crate::native_live::clear_hub_provider_fingerprint(binding);
        }
        return QueueRuntimeSwitchOutcome::Queued;
    }
    QueueRuntimeSwitchOutcome::Deferred
}

/// Reassemble or queue the session's current provider after request parameters
/// change. Returns `(queued, deferred)` and never interrupts an active turn.
pub(crate) async fn reload_or_queue_session_provider(
    state: &AppState,
    config: &Config,
    session_id: &str,
    target: &str,
    session_wd: &Path,
) -> Result<(bool, bool), String> {
    let registry = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    let sid_key = session_id.to_string();
    let mut queued = false;
    let mut deferred = false;
    let mut hub_handled = false;

    if let Ok(join) = crate::native_live::join_for_provider(Some(session_id)) {
        if join.binding.session_id == session_id {
            let runtime_config = session_chat_runtime_config(
                config,
                target,
                &join.binding.working_dir,
                Some(session_id),
            );
            let fingerprint = crate::native_live::session_provider_fingerprint(
                config,
                target,
                &join.binding.working_dir,
                Some(session_id),
            )?;
            match crate::native_live::reload_provider(
                &join.binding,
                crate::kernel_runtime::coding_config_from_runtime(&runtime_config),
                fingerprint.clone(),
            )
            .await
            {
                Ok(_) => {
                    hub_handled = true;
                    if crate::native_live::existing_runner_handle(session_id).is_some() {
                        registry.set_provider_fingerprint(&sid_key, Some(fingerprint));
                    }
                }
                Err(crate::live_hub::HubError::ActiveTurn) => {
                    hub_handled = true;
                    let (handle, registry_managed) =
                        match crate::native_live::existing_runner_handle(session_id) {
                            Some(handle) => (Some(handle), true),
                            None => (state.active_chats.runtime_handle(session_id).await, false),
                        };
                    let Some(handle) = handle else {
                        return Ok((false, true));
                    };
                    match try_queue_runtime_switch(
                        &handle,
                        config,
                        target,
                        &join.binding.working_dir,
                        Some(session_id),
                        registry_managed,
                        Some(&join.binding),
                    )
                    .await
                    {
                        QueueRuntimeSwitchOutcome::Queued => queued = true,
                        QueueRuntimeSwitchOutcome::Deferred => deferred = true,
                    }
                }
                Err(
                    crate::live_hub::HubError::StaleBinding
                    | crate::live_hub::HubError::Unbound
                    | crate::live_hub::HubError::RuntimeUnavailable,
                ) => {}
                Err(other) => return Err(format!("provider reload rejected: {other:?}")),
            }
        }
    }

    if !hub_handled {
        let (handle, registry_managed) =
            match crate::native_live::existing_runner_handle(session_id) {
                Some(handle) => (Some(handle), true),
                None => (state.active_chats.runtime_handle(session_id).await, false),
            };
        if let Some(handle) = handle {
            use jeikcode_coding::runtime::RuntimePhase;
            let runtime_config = if registry_managed {
                session_live_runtime_config(config, target, session_wd, Some(session_id))
            } else {
                session_chat_runtime_config(config, target, session_wd, Some(session_id))
            };
            if matches!(
                handle.status().phase,
                RuntimePhase::InTurn | RuntimePhase::WaitingApproval | RuntimePhase::Reconfiguring
            ) {
                match try_queue_runtime_switch(
                    &handle,
                    config,
                    target,
                    session_wd,
                    Some(session_id),
                    registry_managed,
                    None,
                )
                .await
                {
                    QueueRuntimeSwitchOutcome::Queued => queued = true,
                    QueueRuntimeSwitchOutcome::Deferred => deferred = true,
                }
            } else {
                match handle
                    .reassemble_provider(crate::kernel_runtime::coding_config_from_runtime(
                        &runtime_config,
                    ))
                    .await
                {
                    Ok(_) => {
                        if registry_managed {
                            let fingerprint = crate::native_live::session_provider_fingerprint(
                                config,
                                target,
                                session_wd,
                                Some(session_id),
                            )?;
                            registry.set_provider_fingerprint(&sid_key, Some(fingerprint));
                        }
                    }
                    Err(jeikcode_coding::runtime::RuntimeError::Busy) => {
                        match try_queue_runtime_switch(
                            &handle,
                            config,
                            target,
                            session_wd,
                            Some(session_id),
                            registry_managed,
                            None,
                        )
                        .await
                        {
                            QueueRuntimeSwitchOutcome::Queued => queued = true,
                            QueueRuntimeSwitchOutcome::Deferred => deferred = true,
                        }
                    }
                    Err(error) => return Err(format!("provider reassemble failed: {error}")),
                }
            }
        }
    }
    Ok((queued, deferred))
}

/// 若已开启运行中切换模型，则在活跃运行态上排队登记下一小轮的模型切换。
#[allow(clippy::too_many_arguments)]
async fn try_queue_active_runtime_switch(
    handle: &jeikcode_coding::CodingRuntimeHandle,
    config: &Config,
    provider_selection: &str,
    requested_provider: &str,
    working_dir: &std::path::Path,
    session_id: Option<&str>,
    registry_managed: bool,
    hub_binding: Option<&crate::live_hub::LiveBinding>,
) -> Json<serde_json::Value> {
    match try_queue_runtime_switch(
        handle,
        config,
        provider_selection,
        working_dir,
        session_id,
        registry_managed,
        hub_binding,
    )
    .await
    {
        QueueRuntimeSwitchOutcome::Queued => model_config_queued(session_id, requested_provider),
        QueueRuntimeSwitchOutcome::Deferred => {
            model_config_ok(session_id, requested_provider, true)
        }
    }
}

async fn log_model_switch_queued_async(
    working_dir: std::path::PathBuf,
    session_id: String,
    provider: String,
    model: String,
    reasoning_effort: Option<String>,
    requested_at: u64,
) {
    let _ = crate::spawn_blocking_isolated(move || {
        log_model_switch_queued(
            &working_dir,
            &session_id,
            &provider,
            &model,
            reasoning_effort,
            requested_at,
        );
    })
    .await;
}

fn log_model_switch_queued(
    working_dir: &std::path::Path,
    session_id: &str,
    provider: &str,
    model: &str,
    reasoning_effort: Option<String>,
    requested_at: u64,
) {
    let manager = jeikcode_capabilities::session::SessionManager::for_project(working_dir);
    let record = jeikcode_capabilities::session::ModelSwitchRecord {
        v: jeikcode_capabilities::session::MODEL_SWITCH_VERSION,
        provider: provider.to_string(),
        model: model.to_string(),
        reasoning_effort,
        status: "queued".to_string(),
        requested_at,
        applied_at: None,
        message_id: None,
        wait_ms: None,
    };
    if let Err(error) = manager.append_model_switch(session_id, &record) {
        tracing::warn!(%error, %session_id, "failed to append queued model-switch log");
    } else {
        tracing::info!(
            %session_id,
            %provider,
            %model,
            requested_at,
            "runtime model switch queued for the next round"
        );
    }
}

pub(crate) async fn live_provider(
    State(state): State<AppState>,
    Json(req): Json<LiveProviderReq>,
) -> impl IntoResponse {
    let config = match Config::load(&Config::default_path()) {
        Ok(config) => config,
        Err(error) => {
            return Json(serde_json::json!({
                "ok": false,
                "error": format!("load provider config failed: {error}"),
            }));
        }
    };
    if !config.selection_exists(&req.provider) {
        return Json(serde_json::json!({
            "ok": false,
            "error": format!("provider {:?} not found", req.provider),
        }));
    }
    let requested_provider = req.provider.clone();
    let switched_account = config
        .logical_models()
        .get(&requested_provider)
        .map(|m| m.account.clone());
    crate::provider_activity::record_model_used(switched_account.as_deref(), &requested_provider);
    let working_dir = { state.project.read().await.working_dir.clone() };
    let requested_session_id = parse_session_id(req.session_id);
    if requested_session_id.is_none() {
        // New-session landing page has no session_id yet: keep the selection
        // local to the client and let `process_chat_request` promote it to the
        // global default when the first message is actually sent. Never write
        // config.toml or reload an unrelated bound runtime at selection time.
        return Json(serde_json::json!({
            "ok": true,
            "deferred": false,
            "active_turn": false,
            "queued": false,
        }));
    }
    let session_wd = requested_session_id
        .as_deref()
        .and_then(|sid| crate::resolve_session_by_id(sid).ok().flatten())
        .map(|r| std::path::PathBuf::from(r.meta.working_dir))
        .unwrap_or_else(|| live_current_working_dir(&working_dir));

    let requested_fingerprint = match crate::native_live::session_provider_fingerprint(
        &config,
        &req.provider,
        &session_wd,
        requested_session_id.as_deref(),
    ) {
        Ok(fingerprint) => fingerprint,
        Err(error) => {
            return Json(serde_json::json!({ "ok": false, "error": error }));
        }
    };

    let persist_selection = || {
        let Some(session_id) = requested_session_id.as_deref() else {
            return;
        };
        if session_is_established(&session_wd, session_id) {
            persist_session_preferred_model(&session_wd, session_id, &requested_provider);
            crate::publish_session_upsert(&session_wd, session_id);
        } else {
            crate::native_live::set_session_draft_provider(
                session_id.to_string(),
                requested_provider.clone(),
            );
        }
    };

    let join = match crate::native_live::join_for_provider(requested_session_id.as_deref()) {
        Ok(join) => Some(join),
        Err(crate::live_hub::HubError::Unbound | crate::live_hub::HubError::StaleBinding) => None,
        Err(error) => {
            let active_turn = matches!(error, crate::live_hub::HubError::ActiveTurn);
            return Json(serde_json::json!({
                "ok": false,
                "active_turn": active_turn,
                "error": format!("provider session rejected: {error:?}"),
            }));
        }
    };

    if let Some(join) = join {
        if !provider_reload_required(
            &join.binding.provider,
            &join.binding.provider_fingerprint,
            &req.provider,
            &requested_fingerprint,
        ) {
            persist_selection();
            return model_config_ok(requested_session_id.as_deref(), &requested_provider, false);
        }
        let runtime_config = session_chat_runtime_config(
            &config,
            &req.provider,
            &join.binding.working_dir,
            requested_session_id.as_deref(),
        );
        match crate::native_live::reload_provider(
            &join.binding,
            crate::kernel_runtime::coding_config_from_runtime(&runtime_config),
            requested_fingerprint.clone(),
        )
        .await
        {
            Ok(_) => {
                if let Some(sid) = requested_session_id.as_deref() {
                    if crate::native_live::existing_runner_handle(sid).is_some() {
                        jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global()
                            .set_provider_fingerprint(
                                &sid.to_string(),
                                Some(requested_fingerprint.clone()),
                            );
                    }
                }
                persist_selection();
                return model_config_ok(
                    requested_session_id.as_deref(),
                    &requested_provider,
                    false,
                );
            }
            // A turn is running: reassembling the provider would hard-kill it and drop
            // the interrupted turn's context. With `runtime_model_switch` enabled the
            // user asked to keep this turn alive and switch at the NEXT model round
            // (same conversation); otherwise the selection stays deferred to the next
            // turn exactly as before.
            Err(crate::live_hub::HubError::ActiveTurn) => {
                if let Some(sid) = requested_session_id.as_deref() {
                    let (handle, registry_managed) =
                        match crate::native_live::existing_runner_handle(sid) {
                            Some(handle) => (Some(handle), true),
                            None => (state.active_chats.runtime_handle(sid).await, false),
                        };
                    if let Some(handle) = handle {
                        persist_selection();
                        return try_queue_active_runtime_switch(
                            &handle,
                            &config,
                            &req.provider,
                            &requested_provider,
                            &join.binding.working_dir,
                            Some(sid),
                            registry_managed,
                            Some(&join.binding),
                        )
                        .await;
                    }
                }
                persist_selection();
                return model_config_ok(requested_session_id.as_deref(), &requested_provider, true);
            }
            // View identity drifted from the execution session (e.g. `/webui`
            // landing switched the hub VIEW). Reload the unique handle below.
            Err(
                crate::live_hub::HubError::StaleBinding
                | crate::live_hub::HubError::Unbound
                | crate::live_hub::HubError::RuntimeUnavailable,
            ) => {}
            Err(error) => {
                return Json(serde_json::json!({
                    "ok": false,
                    "error": format!("provider reload rejected: {error:?}"),
                }));
            }
        }
    }

    // Hub VIEW is on another session (or unbound), but this process still owns
    // a session runtime — either via `SessionRuntimeRegistry` (TUI / shared view)
    // or directly inside `ActiveChatRegistry` (pure WebUI `/chat` turn).
    let (handle, registry_managed) = match requested_session_id
        .as_deref()
        .and_then(crate::native_live::existing_runner_handle)
    {
        Some(handle) => (handle, true),
        None => match requested_session_id.as_deref() {
            Some(sid) => match state.active_chats.runtime_handle(sid).await {
                Some(handle) => (handle, false),
                None => {
                    persist_selection();
                    return model_config_ok(
                        requested_session_id.as_deref(),
                        &requested_provider,
                        false,
                    );
                }
            },
            None => {
                persist_selection();
                return model_config_ok(
                    requested_session_id.as_deref(),
                    &requested_provider,
                    false,
                );
            }
        },
    };
    if registry_managed {
        let cached_fp = requested_session_id.as_deref().and_then(|id| {
            jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global()
                .provider_fingerprint(&id.to_string())
        });
        if cached_fp.as_deref() == Some(requested_fingerprint.as_str()) {
            persist_selection();
            return model_config_ok(requested_session_id.as_deref(), &requested_provider, false);
        }
    }
    match handle.status().phase {
        jeikcode_coding::RuntimePhase::InTurn
        | jeikcode_coding::RuntimePhase::WaitingApproval
        | jeikcode_coding::RuntimePhase::Reconfiguring => {
            persist_selection();
            return try_queue_active_runtime_switch(
                &handle,
                &config,
                &req.provider,
                &requested_provider,
                &session_wd,
                requested_session_id.as_deref(),
                registry_managed,
                None,
            )
            .await;
        }
        _ => {}
    }
    let runtime_config = session_chat_runtime_config(
        &config,
        &req.provider,
        &session_wd,
        requested_session_id.as_deref(),
    );
    match handle
        .reassemble_provider(crate::kernel_runtime::coding_config_from_runtime(
            &runtime_config,
        ))
        .await
    {
        Ok(_) => {
            if registry_managed {
                if let Some(session_id) = requested_session_id.as_deref() {
                    jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global()
                        .set_provider_fingerprint(
                            &session_id.to_string(),
                            Some(requested_fingerprint),
                        );
                }
            }
            persist_selection();
            model_config_ok(requested_session_id.as_deref(), &requested_provider, false)
        }
        Err(jeikcode_coding::RuntimeError::Busy) => {
            persist_selection();
            try_queue_active_runtime_switch(
                &handle,
                &config,
                &req.provider,
                &requested_provider,
                &session_wd,
                requested_session_id.as_deref(),
                registry_managed,
                None,
            )
            .await
        }
        Err(error) => Json(serde_json::json!({
            "ok": false,
            "error": format!("provider reload rejected: {error}"),
        })),
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct LiveModeReq {
    /// "build" | "accept_edits" | "bypass" | "plan"
    pub mode: ApprovalMode,
    /// 目标 session id；提供时将模式隔离记录在该会话上，避免污染其他项目/会话。
    #[serde(default)]
    pub session_id: Option<String>,
    /// 全局模式开关。`Some(true/false)` 表示同时切换开关；`None` 表示只改模式。
    /// 开启后所有会话统一跟随本模式，且不再写会话级记录。
    #[serde(default)]
    pub global: Option<bool>,
}

#[derive(serde::Deserialize, Default)]
pub(crate) struct ApprovalModeQuery {
    /// 目标 session id；提供时优先读取该会话隔离设置的模式。
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct ApprovalModeResp {
    pub ok: bool,
    pub mode: ApprovalMode,
    /// 全局模式开关当前是否开启（前端胶囊状态）。
    pub global: bool,
}

pub(crate) async fn approval_mode_get(
    axum::extract::Query(query): axum::extract::Query<ApprovalModeQuery>,
) -> impl IntoResponse {
    let mode = live_session_approval_mode_async(query.session_id.as_deref()).await;
    Json(ApprovalModeResp {
        ok: true,
        mode,
        global: live_global_mode_enabled(),
    })
}

async fn apply_live_mode(mode: ApprovalMode) -> bool {
    apply_live_mode_scoped(None, mode).await
}

async fn apply_live_mode_scoped(session_id: Option<&str>, mode: ApprovalMode) -> bool {
    live_set_mode_for_session(session_id, mode);
    if let Ok(binding) = crate::native_live::binding() {
        let affects_binding = match session_id {
            Some(sid) => binding.session_id == sid,
            None => true,
        };
        if affects_binding {
            let _ = crate::native_live::set_mode(native_runtime_mode(mode)).await;
        }
    }
    // Registry-backed runners (background sessions / detached turns) own their own
    // `mode` gate. A remote switch must reach the EXACT session's running handle,
    // even while this daemon's live binding is projecting another transcript.
    let registry = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    match session_id.filter(|s| !s.trim().is_empty()) {
        Some(sid) => {
            let key = sid.trim().to_string();
            if let Some(handle) = registry.handle(&key) {
                let _ = handle.set_mode(native_runtime_mode(mode)).await;
            }
        }
        None => {
            for entry in registry.list_all() {
                if let Some(handle) = registry.handle(&entry.session_id) {
                    let _ = handle.set_mode(native_runtime_mode(mode)).await;
                }
            }
        }
    }
    true
}

pub(crate) async fn approval_mode_set(
    State(state): State<AppState>,
    Json(req): Json<LiveModeReq>,
) -> impl IntoResponse {
    let session_id = req.session_id.clone();
    let ok = apply_mode_request(&state, &req).await;
    let mode = live_session_approval_mode_async(session_id.as_deref()).await;
    Json(ApprovalModeResp {
        ok,
        mode,
        global: live_global_mode_enabled(),
    })
}

/// Shared handler body for `/approval_mode` 与 `/live/mode`。
///
/// 顺序语义：先切换全局开关（若请求携带），再按“当前是否全局”决定作用域。
/// 全局开启时，任何模式切换都是全局切换；关闭时恢复各会话自己的模式并重下发给
/// 正在运行的 runner，保证后台会话不被全局态残留污染。
async fn apply_mode_request(state: &AppState, req: &LiveModeReq) -> bool {
    let was_global = live_global_mode_enabled();
    let was_global_mode = live_current_approval_mode();
    if let Some(enabled) = req.global {
        live_set_global_mode_enabled(enabled, Some(req.mode));
    }
    let now_global = live_global_mode_enabled();
    let scope: Option<&str> = if now_global {
        None
    } else {
        req.session_id.as_deref().filter(|s| !s.trim().is_empty())
    };
    let ok = apply_live_mode_scoped(scope, req.mode).await;

    // The live pill and the system-settings dialog must converge on ONE durable
    // authority. Previously only the dialog wrote `desktop-settings.json`, so a
    // refresh/restart re-ran the old policy and silently reverted the pill.
    // Write on the toggle itself and whenever the global mode changes while the
    // override is active; session-scoped switches stay in session meta only.
    if req.global.is_some() || (now_global && req.mode != was_global_mode) {
        let policy = if now_global { "global" } else { "memory" };
        let persisted_mode = req.mode;
        if let Ok(saved) = crate::spawn_blocking_isolated(move || {
            crate::api_config::persist_agent_mode_policy(policy, persisted_mode)
        })
        .await
        {
            crate::publish_global(crate::GlobalWireEvent::DesktopSettingsChanged {
                settings: saved,
            });
        }
    }

    let global_mode_changed = now_global && req.mode != was_global_mode;
    if (req.global.is_some() && was_global != now_global) || global_mode_changed {
        if !now_global {
            // 关闭全局：把每个会话原本记录的模式重新下发给各自的 runner。
            reapply_per_session_modes().await;
        }
        crate::publish_global(crate::GlobalWireEvent::ModeGlobal {
            enabled: now_global,
            mode: live_current_approval_mode().wire().to_string(),
        });
    }

    if req.mode == ApprovalMode::Auto {
        clear_pending_permissions_on_auto(state, scope).await;
    }
    ok
}

async fn clear_pending_permissions_on_auto(state: &AppState, scope: Option<&str>) {
    match scope {
        Some(sid) => {
            let sid_trimmed = sid.trim().to_string();
            state
                .pending_permissions
                .deliver_all_for_session(&sid_trimmed, PermissionDecision::AllowOnce);
            let _ = crate::spawn_blocking_isolated(move || {
                jeikcode_capabilities::session::SessionManager::clear_pending_permission_any_project(
                    &sid_trimmed,
                );
            })
            .await;
        }
        None => {
            state
                .pending_permissions
                .deliver_all(PermissionDecision::AllowOnce);
            let mut cleared_ids = std::collections::HashSet::new();
            if let Ok(binding) = crate::native_live::binding() {
                let sid = binding.session_id.clone();
                if cleared_ids.insert(sid.clone()) {
                    let _ = crate::spawn_blocking_isolated(move || {
                        jeikcode_capabilities::session::SessionManager::clear_pending_permission_any_project(
                            &sid,
                        );
                    })
                    .await;
                }
            }
            for entry in jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global()
                .list_all()
            {
                let sid = entry.session_id;
                if cleared_ids.insert(sid.clone()) {
                    let _ = crate::spawn_blocking_isolated(move || {
                        jeikcode_capabilities::session::SessionManager::clear_pending_permission_any_project(
                            &sid,
                        );
                    })
                    .await;
                }
            }
        }
    }
}

/// 进程冷启动初始化：读取 `~/.jeikcode/desktop-settings.json` 中的 Agent 模式策略。
/// `agent_mode_policy == "global"` 时开启全局统一模式；否则以记忆模式启动（关闭全局覆盖，
/// 各会话按自身 `meta.approval_mode` 恢复，新会话回落为 Build）。
pub(crate) fn init_agent_mode_from_desktop_settings() {
    let settings = crate::api_config::load_desktop_settings_payload();
    if settings.agent_mode_policy == "global" {
        let mode = parse_approval_mode_wire(Some(&settings.agent_global_mode))
            .unwrap_or(ApprovalMode::Build);
        live_set_global_mode_enabled(true, Some(mode));
    } else {
        live_set_global_mode_enabled(false, Some(ApprovalMode::Build));
    }
}

/// 保存系统设置中的 Agent 模式策略后立即生效，并向全部实例广播 `ModeGlobal` 状态。
pub(crate) async fn apply_persisted_agent_mode_policy(
    state: &AppState,
    policy: &str,
    global_mode_wire: &str,
) {
    let is_global = policy.trim().eq_ignore_ascii_case("global");
    let target_mode =
        parse_approval_mode_wire(Some(global_mode_wire)).unwrap_or(ApprovalMode::Build);
    if is_global {
        live_set_global_mode_enabled(true, Some(target_mode));
        let _ = apply_live_mode_scoped(None, target_mode).await;
        if target_mode == ApprovalMode::Auto {
            clear_pending_permissions_on_auto(state, None).await;
        }
    } else {
        live_set_global_mode_enabled(false, None);
        reapply_per_session_modes().await;
    }
    crate::publish_global(crate::GlobalWireEvent::ModeGlobal {
        enabled: is_global,
        mode: if is_global {
            target_mode.wire().to_string()
        } else {
            live_current_approval_mode().wire().to_string()
        },
    });
}

/// 关闭全局开关后，把各会话恢复为自己的模式（仅影响正在运行的 runner）。
/// 复杂度 = O(当前正在运行的 runtime)，与磁盘上的会话总数无关；
/// 每个会话只读自己已知 working_dir 下的一个小 meta 文件，不做目录扫描。
async fn reapply_per_session_modes() {
    let registry = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::global();
    for entry in registry.list_all() {
        if let Some(handle) = registry.handle(&entry.session_id) {
            let mode = live_session_approval_mode_in_dir_async(
                entry.working_dir.clone(),
                entry.session_id.clone(),
            )
            .await;
            let _ = handle.set_mode(native_runtime_mode(mode)).await;
        }
    }
    if let Ok(binding) = crate::native_live::binding() {
        let mode = live_session_approval_mode_in_dir_async(
            binding.working_dir.clone(),
            binding.session_id.clone(),
        )
        .await;
        let _ = crate::native_live::set_mode(native_runtime_mode(mode)).await;
    }
}

/// POST /live/mode — webui 底栏「模式」pill 切换审批模式
/// （build / accept_edits / bypass / plan）。
///
/// 更新进程级 LIVE_APPROVAL_MODE 或会话隔离模式；若当前已有 live 会话，则广播 ModeChanged 让
/// 其他 webui tab / TUI 实时跟随。没有 live 会话时不为一次普通模式切换创建会话。
/// 下一轮实际用哪个 PermissionDecider 由 run_turn 读 LIVE_APPROVAL_MODE 或 session 模式决定。
/// 模式是运行时会话状态，不写入 config（与 provider 持久化为默认不同）——避免
/// Auto（wire: bypass）这种危险态被静默持久化。
pub(crate) async fn live_mode(
    State(state): State<AppState>,
    Json(req): Json<LiveModeReq>,
) -> impl IntoResponse {
    let session_id = req.session_id.clone();
    let ok = apply_mode_request(&state, &req).await;
    let mode = live_session_approval_mode_async(session_id.as_deref()).await;
    Json(ApprovalModeResp {
        ok,
        mode,
        global: live_global_mode_enabled(),
    })
}

#[derive(serde::Deserialize)]
pub(crate) struct LiveReasoningEffortReq {
    /// 目标 provider；None 时取当前默认 provider。
    #[serde(default)]
    pub provider: Option<String>,
    /// 目标 session id；提供时同步重载该活跃 session 的 provider。
    #[serde(default)]
    pub session_id: Option<String>,
    /// 思考等级："off" | "low" | "medium" | "high" | "xhigh" | "max" | null（恢复默认）。
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    /// 自定义思考预算（可选）。
    #[serde(default)]
    pub thinking_budget: Option<u32>,
    /// 显式清空思考预算。
    #[serde(default)]
    pub clear_thinking_budget: bool,
}

#[derive(serde::Deserialize)]
pub(crate) struct SessionRequestParamsReq {
    pub session_id: String,
    pub provider: String,
    #[serde(default)]
    pub context_window: Option<u32>,
    #[serde(default)]
    pub reasoning_history: Option<String>,
    /// Clear one field instead of setting it; used by "restore model default".
    #[serde(default)]
    pub clear_context_window: bool,
    #[serde(default)]
    pub clear_reasoning_history: bool,
}

#[derive(serde::Deserialize)]
pub(crate) struct SessionRequestParamsQuery {
    pub session_id: String,
    pub provider: Option<String>,
}

fn session_request_params_wire(
    config: &Config,
    working_dir: &Path,
    session_id: &str,
    provider: &str,
) -> Result<crate::SessionRequestParamsWire, String> {
    jeikcode_capabilities::session::request_params::resolve_session_request_params(
        config,
        working_dir,
        Some(session_id),
        provider,
    )
    .map(Into::into)
}

fn resolve_request_param_session(session_id: &str) -> Result<PathBuf, String> {
    if let Some(draft_dir) = crate::native_live::session_draft_working_dir(session_id) {
        return Ok(draft_dir);
    }
    match crate::resolve_session_by_id(session_id) {
        Ok(Some(record)) => Ok(PathBuf::from(record.meta.working_dir)),
        Ok(None) => jeikcode_capabilities::session::SessionManager::find_session_request_dir(
            &jeikcode_capabilities::session::SessionManager::sessions_root(),
            session_id,
        )
        .ok_or_else(|| format!("session {session_id:?} not found")),
        Err(error) => Err(error.to_string()),
    }
}

pub(crate) async fn get_session_request_params(
    axum::extract::Query(query): axum::extract::Query<SessionRequestParamsQuery>,
) -> impl IntoResponse {
    let sid = query.session_id.trim();
    let provider = query
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if sid.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": "session_id is required"})),
        )
            .into_response();
    }
    let config = match Config::load(&Config::default_path()) {
        Ok(config) => config,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"ok": false, "error": error.to_string()})),
            )
                .into_response()
        }
    };
    if provider.is_some_and(|provider| !config.selection_exists(provider)) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": "provider not found"})),
        )
            .into_response();
    }
    let working_dir = match resolve_request_param_session(sid) {
        Ok(dir) => dir,
        Err(error) => {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({"ok": false, "error": error})),
            )
                .into_response()
        }
    };
    let request_params: serde_json::Value = match provider {
        Some(provider) => match session_request_params_wire(&config, &working_dir, sid, provider) {
            Ok(request) => serde_json::to_value(request).unwrap_or(serde_json::Value::Null),
            Err(error) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({"ok": false, "error": error})),
                )
                    .into_response()
            }
        },
        None => {
            let mut providers: Vec<_> = config.logical_models().into_keys().collect();
            providers.sort();
            let overrides =
                match jeikcode_capabilities::session::SessionManager::for_project(&working_dir)
                    .read_session_request_params(sid)
                {
                    Ok(overrides) => overrides,
                    Err(error) => {
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(serde_json::json!({"ok": false, "error": error.to_string()})),
                        )
                            .into_response();
                    }
                };
            let mut requests = std::collections::BTreeMap::new();
            for provider in providers {
                let resolved = match config.resolve_model(Some(&provider)) {
                    Ok(resolved) => resolved,
                    Err(error) => {
                        tracing::warn!(
                            %provider,
                            %error,
                            "skipping unresolvable model in session request params listing"
                        );
                        continue;
                    }
                };
                match jeikcode_capabilities::session::request_params::resolve_request_params(
                    &resolved.model,
                    &resolved.provider_type,
                    resolved.base_url.as_deref().unwrap_or_default(),
                    resolved.reasoning_model,
                    resolved.thinking_enabled,
                    resolved.context_window as u32,
                    resolved.reasoning_history.as_deref(),
                    overrides.get(&provider),
                ) {
                    Ok(request) => {
                        requests.insert(provider, crate::SessionRequestParamsWire::from(request));
                    }
                    Err(error) => {
                        tracing::warn!(
                            %provider,
                            %error,
                            "skipping invalid model in session request params listing"
                        );
                        continue;
                    }
                }
            }
            serde_json::to_value(requests).unwrap_or(serde_json::Value::Null)
        }
    };
    Json(serde_json::json!({
        "ok": true,
        "request_params": request_params,
    }))
    .into_response()
}

pub(crate) async fn patch_session_request_params(
    State(state): State<AppState>,
    Json(req): Json<SessionRequestParamsReq>,
) -> impl IntoResponse {
    use jeikcode_capabilities::session::{SessionManager, SessionRequestOverride};

    let sid = req.session_id.trim();
    let provider = req.provider.trim();
    if sid.is_empty() || provider.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": "session_id and provider are required"})),
        )
            .into_response();
    }
    if req.context_window == Some(0) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": "context_window must be greater than zero"})),
        )
        .into_response();
    }
    if req
        .reasoning_history
        .as_deref()
        .is_some_and(|value| !matches!(value, "include" | "exclude"))
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": "reasoning_history must be include or exclude"})),
        )
        .into_response();
    }
    if req.clear_context_window && req.context_window.is_some()
        || req.clear_reasoning_history && req.reasoning_history.is_some()
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": "cannot set and clear the same field"})),
        )
            .into_response();
    }
    if req.context_window.is_none()
        && req.reasoning_history.is_none()
        && !req.clear_context_window
        && !req.clear_reasoning_history
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": "at least one request parameter is required"})),
        )
        .into_response();
    }
    let config = match Config::load(&Config::default_path()) {
        Ok(config) => config,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"ok": false, "error": error.to_string()})),
            )
                .into_response()
        }
    };
    let resolved = match config.resolve_model(Some(provider)) {
        Ok(resolved) => resolved,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"ok": false, "error": error.to_string()})),
            )
                .into_response()
        }
    };
    let working_dir = match resolve_request_param_session(sid) {
        Ok(dir) => dir,
        Err(error) => {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({"ok": false, "error": error})),
            )
                .into_response()
        }
    };
    let manager = SessionManager::for_project(&working_dir);
    let before = match manager.read_session_request_params(sid) {
        Ok(params) => params,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"ok": false, "error": error.to_string()})),
            )
                .into_response()
        }
    };
    let before_provider = before.get(provider).cloned();
    let after_provider = match manager.update_session_request_params(sid, &working_dir, |params| {
        if req.clear_context_window || req.clear_reasoning_history {
            if let Some(entry) = params.get_mut(provider) {
                if req.clear_context_window {
                    entry.context_window = None;
                }
                if req.clear_reasoning_history {
                    entry.reasoning_history = None;
                }
                if entry.context_window.is_none() && entry.reasoning_history.is_none() {
                    params.remove(provider);
                }
            }
        } else {
            let entry =
                params
                    .entry(provider.to_string())
                    .or_insert_with(|| SessionRequestOverride {
                        model: resolved.model.clone(),
                        context_window: None,
                        reasoning_history: None,
                    });
            if entry.model != resolved.model {
                entry.model = resolved.model.clone();
                entry.context_window = None;
                entry.reasoning_history = None;
            }
            if let Some(context_window) = req.context_window {
                entry.context_window = Some(context_window);
            }
            if let Some(reasoning_history) = req.reasoning_history {
                entry.reasoning_history = Some(reasoning_history);
            }
            if entry.context_window.is_none() && entry.reasoning_history.is_none() {
                params.remove(provider);
            }
        }
        params.get(provider).cloned()
    }) {
        Ok(after) => after,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"ok": false, "error": error.to_string()})),
            )
                .into_response();
        }
    };

    let request = match session_request_params_wire(&config, &working_dir, sid, provider) {
        Ok(request) => request,
        Err(error) => {
            let _ = manager.update_session_request_params(sid, &working_dir, |params| {
                // A concurrent writer may have updated this provider after our
                // successful save. Roll back only our own exact persisted state.
                if params.get(provider) == after_provider.as_ref() {
                    if let Some(previous) = before_provider.clone() {
                        params.insert(provider.to_string(), previous);
                    } else {
                        params.remove(provider);
                    }
                }
            });
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"ok": false, "error": error})),
            )
                .into_response();
        }
    };

    // Editing another provider's row only persists it for later use. Never
    // disturb the model that is currently running in this session.
    let active_provider = crate::native_live::live_binding()
        .filter(|binding| binding.session_id == sid)
        .map(|binding| binding.provider)
        .or_else(|| crate::native_live::get_session_draft_provider(sid))
        .or_else(|| {
            manager
                .read_meta(sid)
                .ok()
                .and_then(|meta| meta.preferred_model)
        })
        .unwrap_or_default();
    let (mut queued, mut deferred) = (false, false);
    if provider == active_provider {
        match reload_or_queue_session_provider(&state, &config, sid, provider, &working_dir).await {
            Ok((next_queued, next_deferred)) => {
                queued = next_queued;
                deferred = next_deferred;
            }
            Err(error) => {
                let _ = manager.update_session_request_params(sid, &working_dir, |params| {
                    if params.get(provider) == after_provider.as_ref() {
                        if let Some(previous) = before_provider.clone() {
                            params.insert(provider.to_string(), previous);
                        } else {
                            params.remove(provider);
                        }
                    }
                });
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({"ok": false, "error": error})),
                )
                    .into_response();
            }
        }
    }
    crate::publish_model_config_with_request(
        Some(sid),
        Some(provider),
        None,
        Some(request.clone()),
        deferred,
    );
    crate::publish_session_upsert(&working_dir, sid);
    Json(serde_json::json!({
        "ok": true,
        "request_params": request,
        "queued": queued,
        "deferred": deferred,
        "active_turn": queued || deferred,
    }))
    .into_response()
}

/// POST /live/reasoning_effort — webui 设置模型的 reasoning_effort 与 thinking_budget。
///
/// 与 /live/provider 同源：持久化进目标 provider 的 `config.reasoning_effort` 等字段，
/// 下一轮 turn 经 `build_turn_parts` → `create_provider` 自动生效——live 与
/// /chat 两条路径都现读 config，故两端都会跟随。
pub(crate) async fn live_reasoning_effort(
    State(state): State<AppState>,
    Json(req): Json<LiveReasoningEffortReq>,
) -> impl IntoResponse {
    let effort_raw = req.reasoning_effort.as_deref().map(str::trim);
    let (effort, thinking_enabled, thinking_type, budget_val) = match effort_raw {
        None | Some("") => (None, None, None, None),
        Some(v) => {
            let lower = v.to_ascii_lowercase();
            if lower == "none" || lower == "off" {
                (
                    Some("off".to_string()),
                    Some(false),
                    Some("disabled".to_string()),
                    Some(0),
                )
            } else if lower == "default" {
                (None, None, None, None)
            } else {
                (
                    Some(v.to_string()),
                    Some(true),
                    Some("enabled".to_string()),
                    req.thinking_budget,
                )
            }
        }
    };
    let store = jeikcode_config::ConfigStore::default_store();
    let requested = req.provider;
    let clear_budget = req.clear_thinking_budget;
    let stored_effort = effort.clone();
    let stored_budget = if clear_budget { None } else { budget_val };
    let session_scope = req
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut deferred = false;
    let mut queued = false;

    if let Some(sid) = session_scope.as_deref() {
        // 会话级思考强度调整：绝不改写全局 config.toml，避免同模型的其他并发会话及新建会话被篡改。
        let config = match store.read() {
            Ok(snap) => snap.config,
            Err(_) => match Config::load(&Config::default_path()) {
                Ok(c) => c,
                Err(error) => {
                    return (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        Json(serde_json::json!({
                            "ok": false,
                            "error": format!("load provider config failed: {error}"),
                        })),
                    )
                        .into_response();
                }
            },
        };
        let working_dir = { state.project.read().await.working_dir.clone() };
        let session_wd = crate::resolve_session_by_id(sid)
            .ok()
            .flatten()
            .map(|r| std::path::PathBuf::from(r.meta.working_dir))
            .unwrap_or_else(|| live_current_working_dir(&working_dir));

        let manager = jeikcode_capabilities::session::SessionManager::for_project(&session_wd);
        let meta_before = manager.read_meta(sid).ok();
        // 未显式传 provider 时优先跟随当前会话已选模型，再回退全局默认模型。
        let target = requested
            .clone()
            .or_else(|| meta_before.as_ref().and_then(|m| m.preferred_model.clone()))
            .or_else(|| crate::native_live::get_session_draft_provider(sid))
            .or_else(|| config.effective_model_selection())
            .unwrap_or_default();
        if !config.selection_exists(&target) {
            return (
                axum::http::StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "ok": false,
                    "error": format!("provider {target:?} not found"),
                })),
            )
                .into_response();
        }

        let prev_meta_state: Option<(Option<String>, Option<u32>)>;
        let mut updated_meta = false;
        if let Some(before) = meta_before {
            prev_meta_state = Some((before.reasoning_effort, before.thinking_budget));
            if manager
                .update_meta(sid, |meta| {
                    meta.reasoning_effort = stored_effort.clone();
                    meta.thinking_budget = stored_budget;
                })
                .is_ok()
            {
                updated_meta = true;
            }
        } else {
            prev_meta_state = crate::native_live::get_session_draft_effort(sid);
            crate::native_live::set_session_draft_effort(
                sid.to_string(),
                stored_effort.clone(),
                stored_budget,
            );
        }

        let rollback_session_effort = || {
            if updated_meta {
                if let Some((prev_eff, prev_bud)) = prev_meta_state.as_ref() {
                    let _ = manager.update_meta(sid, |meta| {
                        meta.reasoning_effort = prev_eff.clone();
                        meta.thinking_budget = *prev_bud;
                    });
                }
            } else if let Some((prev_eff, prev_bud)) = prev_meta_state.as_ref() {
                crate::native_live::set_session_draft_effort(
                    sid.to_string(),
                    prev_eff.clone(),
                    *prev_bud,
                );
            } else {
                let _ = crate::native_live::take_session_draft_effort(sid);
            }
        };

        match reload_or_queue_session_provider(&state, &config, sid, &target, &session_wd).await {
            Ok((next_queued, next_deferred)) => {
                queued = next_queued;
                deferred = next_deferred;
            }
            Err(error) => {
                rollback_session_effort();
                return Json(serde_json::json!({
                    "ok": false,
                    "error": format!("provider reload rejected: {error}"),
                }))
                .into_response();
            }
        }

        crate::publish_model_config(
            Some(sid),
            Some(&target),
            Some(crate::ModelEffortWire {
                reasoning_effort: stored_effort,
                thinking_budget: stored_budget,
            }),
            deferred,
        );
        crate::publish_session_upsert(&session_wd, sid);
        return Json(serde_json::json!({
            "ok": true,
            "deferred": deferred,
            "active_turn": queued || deferred,
            "queued": queued,
        }))
        .into_response();
    }

    // 无会话作用域时调整的是 provider 默认思考参数：持久化到 config.toml 并广播 ConfigReloaded。
    let mut target = String::new();
    let mut previous_effort = None;
    let mut previous_thinking_enabled = None;
    let mut previous_thinking_type = None;
    let mut previous_thinking_budget = None;
    let mut provider_missing = false;
    let commit = match store.update(|config| {
        target = requested
            .clone()
            .or_else(|| config.effective_model_selection())
            .unwrap_or_default();
        // Schema-aware write: new-schema models live in `[models.*]`, legacy in
        // `[providers.*]`.
        let found = config.update_selection_reasoning(&target, |r| {
            previous_effort = r.reasoning_effort.clone();
            previous_thinking_enabled = *r.thinking_enabled;
            previous_thinking_type = r.thinking_type.clone();
            previous_thinking_budget = *r.thinking_budget;
            *r.reasoning_effort = effort.clone();
            if thinking_enabled.is_some() {
                *r.thinking_enabled = thinking_enabled;
            } else if effort_raw == Some("default")
                || effort_raw == Some("")
                || effort_raw.is_none()
            {
                *r.thinking_enabled = None;
            }
            if thinking_type.is_some() {
                *r.thinking_type = thinking_type;
            } else if effort_raw == Some("default")
                || effort_raw == Some("")
                || effort_raw.is_none()
            {
                *r.thinking_type = None;
            }
            if clear_budget {
                *r.thinking_budget = None;
            } else if let Some(b) = budget_val {
                *r.thinking_budget = Some(b);
            }
        });
        if !found {
            provider_missing = true;
            anyhow::bail!("provider {target:?} not found");
        }
        Ok(())
    }) {
        Ok(commit) => commit,
        Err(_) if provider_missing => {
            return (
                axum::http::StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "ok": false,
                    "error": format!("provider {target:?} not found"),
                })),
            )
                .into_response();
        }
        Err(error) => {
            return (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "ok": false,
                    "error": format!("save provider config failed: {error}"),
                })),
            )
                .into_response();
        }
    };
    let config = commit.snapshot.config.clone();

    if let Ok(binding) = crate::native_live::binding() {
        // 仅当当前绑定会话正使用目标模型且未设置会话级覆写时才重载/排队，避免误切其他模型。
        let inherits_global = {
            let mgr =
                jeikcode_capabilities::session::SessionManager::for_project(&binding.working_dir);
            let meta_override = mgr
                .read_meta(&binding.session_id)
                .ok()
                .is_some_and(|m| m.reasoning_effort.is_some() || m.thinking_budget.is_some());
            let draft_override = crate::native_live::get_session_draft_effort(&binding.session_id)
                .is_some_and(|(e, b)| e.is_some() || b.is_some());
            !meta_override && !draft_override
        };
        if binding.provider == target && inherits_global {
            let runtime_config = session_chat_runtime_config(
                &config,
                &target,
                &binding.working_dir,
                Some(&binding.session_id),
            );
            let reload_result = match crate::native_live::session_provider_fingerprint(
                &config,
                &target,
                &binding.working_dir,
                Some(&binding.session_id),
            ) {
                Ok(fingerprint) => {
                    crate::native_live::reload_provider(
                        &binding,
                        crate::kernel_runtime::coding_config_from_runtime(&runtime_config),
                        fingerprint,
                    )
                    .await
                }
                Err(error) => Err(crate::live_hub::HubError::RuntimeRejected(error)),
            };
            if let Err(error) = reload_result {
                match error {
                    crate::live_hub::HubError::ActiveTurn => {
                        let (handle, registry_managed) =
                            match crate::native_live::existing_runner_handle(&binding.session_id) {
                                Some(handle) => (Some(handle), true),
                                None => (
                                    state.active_chats.runtime_handle(&binding.session_id).await,
                                    false,
                                ),
                            };
                        if let Some(handle) = handle {
                            match try_queue_runtime_switch(
                                &handle,
                                &config,
                                &target,
                                &binding.working_dir,
                                Some(&binding.session_id),
                                registry_managed,
                                Some(&binding),
                            )
                            .await
                            {
                                QueueRuntimeSwitchOutcome::Queued => queued = true,
                                QueueRuntimeSwitchOutcome::Deferred => deferred = true,
                            }
                        } else {
                            deferred = true;
                        }
                    }
                    other => {
                        // 真正的拒绝：完整回滚所有被改写的 provider 思考配置字段。
                        let rollback_error =
                            match store.update_if_revision(&commit.snapshot.revision, |config| {
                                config.update_selection_reasoning(&target, |r| {
                                    *r.reasoning_effort = previous_effort.clone();
                                    *r.thinking_enabled = previous_thinking_enabled;
                                    *r.thinking_type = previous_thinking_type.clone();
                                    *r.thinking_budget = previous_thinking_budget;
                                });
                                Ok(())
                            }) {
                                Ok(Some(_)) | Ok(None) => None,
                                Err(error) => Some(error.to_string()),
                            };
                        return Json(serde_json::json!({
                            "ok": false,
                            "error": match rollback_error {
                                Some(rollback) => format!(
                                    "provider reload rejected: {other:?}; config rollback failed: {rollback}"
                                ),
                                None => format!("provider reload rejected: {other:?}"),
                            },
                        }))
                        .into_response();
                    }
                }
            }
        }
    }

    // 思考强度/预算是“模型参数”：所有实例的下拉框与会话缓存必须跟着变。
    crate::publish_model_config(
        None,
        Some(&target),
        Some(crate::ModelEffortWire {
            reasoning_effort: stored_effort,
            thinking_budget: stored_budget,
        }),
        deferred,
    );
    // provider 级默认强度也变了：让各端重读模型列表（默认 effort/预算展示同源）。
    crate::publish_global(crate::GlobalWireEvent::ConfigReloaded);
    Json(serde_json::json!({
        "ok": true,
        "deferred": deferred,
        "active_turn": queued || deferred,
        "queued": queued,
    }))
    .into_response()
}

#[derive(serde::Deserialize)]
pub(crate) struct LivePermissionReq {
    pub decision: String, // "allow" | "deny" | "always_allow" | "allow_persist"
    /// Exact concrete runtime owner that emitted the approval request.
    pub runtime_instance_id: String,
    /// Exact runtime generation that emitted the approval request.
    pub generation: u64,
    /// Exact native runtime request id from the `permission_request` event.
    pub request_id: u64,
    /// Full MCP tool name (`mcp__{server}__{tool}`); required for `allow_persist`.
    #[serde(default)]
    pub tool_name: Option<String>,
    /// Exact session that emitted this approval request. Required so a stale
    /// browser card cannot fall through to a different hub/registry runtime.
    pub session_id: String,
}

/// POST /live/permission — Deliver a permission decision for a pending live-session tool-approval
/// request. The hub correlates the response with the pending native request.
///
/// Decision mapping mirrors /chat/permission:
///   "allow"        → PermissionDecision::AllowOnce
///   "always_allow" → PermissionDecision::AllowAlways (persisted for the session)
///   anything else  → PermissionDecision::Deny
pub(crate) async fn live_permission(
    State(_state): State<AppState>,
    Json(req): Json<LivePermissionReq>,
) -> impl IntoResponse {
    use jeikcode_capabilities::tools::{parse_permission_decision, PermissionDecision};

    let session_id = req.session_id.trim();
    let runtime_instance_id = req.runtime_instance_id.trim();
    if session_id.is_empty() || runtime_instance_id.is_empty() {
        return Json(serde_json::json!({ "accepted": false }));
    }
    let decision = parse_permission_decision(&req.decision);
    let response = match decision {
        PermissionDecision::AllowOnce => jeikcode_capabilities::tools::ApprovalResponse::allow(),
        PermissionDecision::AllowAlways => {
            jeikcode_capabilities::tools::ApprovalResponse::allow_always()
        }
        _ => jeikcode_capabilities::tools::ApprovalResponse::deny(),
    };
    let value = serde_json::to_value(response).unwrap_or(serde_json::Value::Null);
    let accepted = if crate::native_live::prefer_registry_live_stream(session_id) {
        crate::native_live::resolve_via_registry_confirmed(
            session_id,
            runtime_instance_id,
            req.generation,
            req.request_id,
            value,
            jeikcode_capabilities::tools::APPROVAL_KIND,
        )
        .await
        .is_ok()
    } else if crate::native_live::live_execution_session_id().as_deref() == Some(session_id) {
        crate::native_live::respond_confirmed_for_runtime(
            runtime_instance_id,
            req.generation,
            req.request_id,
            jeikcode_capabilities::tools::APPROVAL_KIND,
            value,
        )
        .await
        .is_ok()
    } else {
        false
    };

    // The live permission route deliberately has no daemon-level persistence side effect.
    // Caller-provided tool metadata must not update MCP/config policy directly.
    // AllowAlways is honored by the runtime approval middleware only after consuming
    // this exact `(session_id, request_id)` response.
    let _reported_tool_name = req.tool_name.as_deref();
    Json(serde_json::json!({ "accepted": accepted }))
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct UserInputAnswerReq {
    pub request_id: u64,
    #[serde(default)]
    pub declined: bool,
    #[serde(default)]
    pub selected: Vec<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub images: Vec<jeikcode_kernel::message::ImageContent>,
    /// Present for a multi-question batch: one response object per question. When set,
    /// the daemon responds `{ "responses": [...] }`; otherwise the flat single shape.
    #[serde(default)]
    pub responses: Option<serde_json::Value>,
    /// Target session when the hub is bound to a different view.
    #[serde(default)]
    pub session_id: Option<String>,
}

const MAX_USER_INPUT_TOTAL_BASE64_BYTES: usize = 24 * 1024 * 1024;
const MAX_USER_INPUT_HARD_BASE64_BYTES: usize = 56 * 1024 * 1024;

impl UserInputAnswerReq {
    /// 按当前运行期「单次请求最大图片张数」与编码负载预算校验交互提问图片，防止超出前端限制或挤爆快照上限（`MAX_SNAPSHOT_BYTES` = 64 MiB）。
    pub(crate) fn validate_image_budget(&self) -> Result<(), String> {
        let max_per_question = crate::api_config::shared_context_compaction_config()
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .max_single_request_images
            .max(1) as usize;
        self.validate_image_budget_with_limit(max_per_question)
    }

    pub(crate) fn validate_image_budget_with_limit(
        &self,
        max_per_question: usize,
    ) -> Result<(), String> {
        let max_per_question = max_per_question.max(1);
        // 默认 10 张沿用 24 MiB 编码预算；调高单次图片上限时按每超出 1 张 +2 MiB 线性扩容（封顶 56 MiB 低于 64 MiB 快照红线）。
        let extra_slots = max_per_question.saturating_sub(10);
        let max_total_bytes = MAX_USER_INPUT_TOTAL_BASE64_BYTES
            .saturating_add(extra_slots.saturating_mul(2 * 1024 * 1024))
            .min(MAX_USER_INPUT_HARD_BASE64_BYTES);
        let mut total_bytes: usize = 0;
        let check_images = |imgs: &[jeikcode_kernel::message::ImageContent],
                            total: &mut usize|
         -> Result<(), String> {
            if imgs.len() > max_per_question {
                return Err(format!(
                    "too many images for one question (max {max_per_question})"
                ));
            }
            for img in imgs {
                *total = total.saturating_add(img.data.len());
                if *total > max_total_bytes {
                    return Err(format!(
                        "user-input image payload exceeds {} MiB budget",
                        max_total_bytes / (1024 * 1024)
                    ));
                }
            }
            Ok(())
        };
        if let Some(responses) = &self.responses {
            if let Some(items) = responses.as_array() {
                for item in items {
                    if let Some(raw_imgs) = item.get("images") {
                        let imgs: Vec<jeikcode_kernel::message::ImageContent> =
                            serde_json::from_value(raw_imgs.clone())
                                .map_err(|e| format!("invalid image payload in batch: {e}"))?;
                        check_images(&imgs, &mut total_bytes)?;
                    }
                }
            }
        } else {
            check_images(&self.images, &mut total_bytes)?;
        }
        Ok(())
    }

    pub(crate) fn into_response_value(self) -> serde_json::Value {
        match self.responses {
            Some(responses) => serde_json::json!({ "responses": responses }),
            None => serde_json::json!({
                "declined": self.declined,
                "selected": self.selected,
                "text": self.text,
                "images": self.images,
            }),
        }
    }
}

/// POST /live/user-input — Deliver the user's answer to a pending `request_user_input`
/// question raised by the agent, correlated by native request id.
///
/// Request body: `{ "request_id": u64, "declined": bool, "selected": [string], "text": string|null, "images": [{"media_type": string, "data": base64}] }`.
/// For batches, include images in each `responses` entry.
/// Response: `{ "accepted": bool }` — false if there is no live session or no pending request
/// with that id.
pub(crate) async fn live_user_input(
    State(_state): State<AppState>,
    Json(req): Json<UserInputAnswerReq>,
) -> axum::response::Response {
    if let Err(err) = req.validate_image_budget() {
        return (
            axum::http::StatusCode::PAYLOAD_TOO_LARGE,
            axum::Json(serde_json::json!({ "accepted": false, "error": err })),
        )
            .into_response();
    }
    let session_id = parse_session_id(req.session_id.clone());
    let request_id = req.request_id;
    let value = req.into_response_value();
    let result = if let Some(session_id) = session_id
        .as_ref()
        .filter(|id| crate::native_live::prefer_registry_live_stream(id))
    {
        crate::native_live::resolve_via_registry(
            session_id,
            request_id,
            value,
            jeikcode_capabilities::tools::request_user_input::REQUEST_USER_INPUT_KIND,
        )
    } else {
        crate::native_live::respond_confirmed(request_id, value)
            .await
            .map_err(|error| format!("{error:?}"))
    };
    match result {
        Ok(()) => axum::Json(serde_json::json!({ "accepted": true })).into_response(),
        Err(error) => axum::Json(serde_json::json!({
            "accepted": false,
            "expired": true,
            "error": format!("user input request was not accepted: {error}"),
        }))
        .into_response(),
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct LiveCommandReq {
    /// 形如 `/status` 的斜杠命令行（带不带前导 `/` 都接受）。
    pub command: String,
}

/// POST /live/command —— 手机 App 请求桌面 TUI 执行一条斜杠命令。
/// 白名单（只读信息类）在 TUI 侧校验；输出经 /live 的 `command_output` 事件
/// 广播回来。返回 `{"accepted": bool}`：false 表示没有 TUI 附着（headless），
/// 命令无人执行。
pub(crate) async fn live_command(
    State(_state): State<AppState>,
    Json(req): Json<LiveCommandReq>,
) -> impl IntoResponse {
    let line = req.command.trim().to_string();
    let ok = !line.is_empty() && crate::native_live::send_remote_command(line);
    Json(serde_json::json!({ "accepted": ok }))
}

/// POST /live/cancel —— 取消当前正在运行的 turn(停止生成)。
/// 任一视图(手机 App「停止」/ webui / TUI)都可调用,先到先停。
/// 返回 `{"cancelled": bool}`:false 表示当前没有运行中的 turn。
/// POST /live/cancel —— 取消当前正在运行的 turn(停止生成)。
/// Optional `?session_id=` routes cancel through the L2 registry when the hub
/// is bound to a different view.
#[derive(serde::Deserialize, Default)]
pub(crate) struct LiveCancelReq {
    #[serde(default)]
    pub session_id: Option<String>,
}

pub(crate) async fn live_cancel(
    State(_state): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<LiveCancelReq>,
) -> impl IntoResponse {
    let session_id = parse_session_id(q.session_id);
    let cancelled = if let Some(session_id) = session_id {
        if crate::native_live::prefer_registry_live_stream(&session_id) {
            crate::native_live::cancel_via_registry(&session_id).is_ok()
        } else {
            crate::native_live::cancel_confirmed().await.is_ok()
        }
    } else {
        crate::native_live::cancel_confirmed().await.is_ok()
    };
    Json(serde_json::json!({ "cancelled": cancelled }))
}

/// POST /live/compact —— webui/手机端在 sync 模式请求对共享实时运行时执行一次
/// 手动压缩。派发 `DriverCommand::Compact(None)` 到 live hub；压缩结果经既有的
/// `NativeLiveWireProjector`（CompactionFinished → Warning）回流到各视图。
/// 返回 `{"accepted": bool}`：false 表示当前没有绑定的实时运行时（无可压缩对象）。
pub(crate) async fn live_compact(State(_state): State<AppState>) -> impl IntoResponse {
    let accepted =
        crate::native_live::dispatch(jeikcode_coding::DriverCommand::Compact(None)).is_ok();
    Json(serde_json::json!({ "accepted": accepted }))
}

#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct LiveMcpTrustReq {
    #[serde(default)]
    pub(crate) working_dir: Option<String>,
}

/// POST /live/mcp/trust — Trust the target (or current live) project so its
/// `.mcp.json` servers are allowed to connect. Rebuilds the MCP pool registry
/// and triggers runtime capability reload (or defers if a turn is active).
pub(crate) async fn live_mcp_trust(
    State(state): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<LiveMcpTrustReq>,
    body: axum::body::Bytes,
) -> impl IntoResponse {
    let body_wd = serde_json::from_slice::<LiveMcpTrustReq>(&body)
        .ok()
        .and_then(|b| b.working_dir);
    let requested_wd = body_wd.or(q.working_dir);
    let working_dir = if let Some(raw) = requested_wd.as_deref().filter(|s| !s.trim().is_empty()) {
        crate::resolve_capability_project(&state, Some(raw)).await
    } else {
        let fallback = { state.project.read().await.working_dir.clone() };
        live_current_working_dir(&fallback)
    };
    match jeikcode_capabilities::mcp::trust::trust_project(&working_dir) {
        Ok(()) => {
            let new_registry = state.mcp_pool.reload_full(&working_dir).await;
            let daemon_dir = { state.project.read().await.working_dir.clone() };
            if working_dir == daemon_dir {
                *state.mcp_registry.write().await = new_registry;
            }
            let (reloaded, deferred, ok) = match crate::native_live::binding() {
                Ok(_) => match crate::native_live::reload_capabilities().await {
                    Ok(_) => (true, false, true),
                    Err(crate::live_hub::HubError::ActiveTurn) => {
                        jeikcode_capabilities::config_reload::request_config_reload();
                        (false, true, true)
                    }
                    Err(_) => (false, false, false),
                },
                Err(_) => (true, false, true),
            };
            crate::publish_global(crate::GlobalWireEvent::CapabilitiesChanged {
                working_dir: Some(jeikcode_capabilities::pathnorm::to_display(&working_dir)),
            });
            Json(serde_json::json!({
                "ok": ok,
                "trusted": true,
                "reloaded": reloaded,
                "deferred": deferred,
            }))
            .into_response()
        }
        Err(e) => (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::message::Message;

    #[test]
    fn live_snapshot_tail_is_bounded_to_48_messages() {
        let messages: Vec<Message> = (0..100)
            .map(|index| Message::user(format!("question {index}")))
            .collect();
        let (offset, tail) = snapshot_tail(&messages);
        assert_eq!(offset, 52);
        assert_eq!(tail.len(), 48);
        assert_eq!(tail[0].text, "question 52");
        assert_eq!(tail[47].text, "question 99");
    }

    #[test]
    fn in_turn_and_approval_block_a_new_submit_until_preempted() {
        assert!(phase_blocks_new_turn(jeikcode_coding::RuntimePhase::InTurn));
        assert!(phase_blocks_new_turn(
            jeikcode_coding::RuntimePhase::WaitingApproval
        ));
        assert!(phase_blocks_new_turn(
            jeikcode_coding::RuntimePhase::Reconfiguring
        ));
        assert!(!phase_blocks_new_turn(jeikcode_coding::RuntimePhase::Ready));
        assert!(!phase_blocks_new_turn(
            jeikcode_coding::RuntimePhase::AwaitingProvider
        ));
    }

    fn img(tag: &str) -> jeikcode_kernel::message::ImageContent {
        jeikcode_kernel::message::ImageContent {
            media_type: "image/png".into(),
            data: tag.into(),
            origin: None,
        }
    }

    // A reloaded VL-stripped user message renders as a "missing image" placeholder
    // (see MessageInfo::from_kernel). Other clients only recover the thumbnail if the
    // ORIGINAL bytes were stashed to the display-only sidecar during the turn.
    fn missing_user_msg() -> crate::MessageInfo {
        crate::MessageInfo {
            turn_id: None,
            seq: None,
            role: "user".into(),
            content: "识别一下".into(),
            reasoning: None,
            synthetic: false,
            internal_origin: None,
            tool_calls: None,
            tool_result: None,
            artifacts: None,
            images: Some(vec![crate::ImageData {
                media_type: "image/png".into(),
                data: String::new(),
                missing: true,
            }]),
            created_at: None,
            elapsed_ms: None,
            id: None,
            ..Default::default()
        }
    }

    #[test]
    fn vl_stripped_image_survives_reload_via_display_sidecar() {
        // Repro of "image lost after refresh for other users": on a VL-strip turn the
        // persisted user message is image-less, so the ORIGINAL image MUST be stashed to
        // the display-only sidecar for a fresh reload to refill it. The /live path did
        // this; the /chat path did NOT — both now share `stash_vl_display_images`.
        let dir = tempfile::tempdir().unwrap();
        let wd = dir.path();
        let sid = "sess-vl-reload";
        // NOTE: the sessions dir is deliberately NOT pre-created — stash_vl_display_images
        // must create it itself (a brand-new session's first /chat turn reaches the stash
        // before any snapshot save has made the dir).

        // BUG: no sidecar written → a fresh reload keeps the "missing" placeholder.
        let mut before = vec![missing_user_msg()];
        crate::attach_display_images(&mut before, wd, sid);
        assert!(
            before[0].images.as_ref().unwrap()[0].missing,
            "no sidecar → other clients still see the missing placeholder"
        );

        // FIX: the shared helper stashes the original bytes (VL caption + image present).
        stash_vl_display_images(
            wd,
            sid,
            "识别一下\n\n[图片内容（由 vl 识别）]\na cat",
            &[img("REAL-BYTES")],
        );

        let mut after = vec![missing_user_msg()];
        crate::attach_display_images(&mut after, wd, sid);
        let refilled = &after[0].images.as_ref().unwrap()[0];
        assert!(!refilled.missing, "sidecar present → placeholder refilled");
        assert_eq!(refilled.data, "REAL-BYTES");

        // Gating: no VL caption OR no image → nothing stashed (don't pollute the sidecar).
        let sid2 = "sess-no-vl";
        stash_vl_display_images(wd, sid2, "plain text, no caption", &[img("X")]);
        stash_vl_display_images(wd, sid2, "[图片内容（由 vl 识别）] no image", &[]);
        let mut plain = vec![missing_user_msg()];
        crate::attach_display_images(&mut plain, wd, sid2);
        assert!(
            plain[0].images.as_ref().unwrap()[0].missing,
            "no VL caption / no image → nothing stashed → stays missing"
        );
    }

    #[test]
    fn split_live_inputs_keeps_image_in_runtime_for_persistence_when_vl_preprocessed() {
        // A text-only model preprocessed the image into a caption. The RUNTIME gets the
        // caption text BUT keeps the original image so it persists (survives a refresh);
        // the adapter degrades the image at the wire for the text-only model. The ECHO
        // keeps the user's ORIGINAL text + image so the caption never overwrites the
        // user's message. (Fixes: image gone after refresh + caption-overwrite.)
        let (runtime, echo) = split_live_inputs(
            "look at this".into(),
            vec![img("orig-bytes")],
            "look at this\n\n[图片内容（由 vl 识别）]\na chart".into(),
        );
        assert_eq!(
            runtime.text,
            "look at this\n\n[图片内容（由 vl 识别）]\na chart"
        );
        assert_eq!(
            runtime.images,
            vec![img("orig-bytes")],
            "runtime conversation must KEEP the image so it persists across a refresh"
        );
        assert_eq!(
            echo.text, "look at this",
            "display must show the user's original text"
        );
        assert_eq!(
            echo.images,
            vec![img("orig-bytes")],
            "display must keep the image"
        );
    }

    #[test]
    fn split_live_inputs_keeps_image_for_vision_model_when_not_preprocessed() {
        // A vision model needs no caption: runtime_text == message, so the raw image
        // flows to BOTH the model and the echo unchanged.
        let (runtime, echo) = split_live_inputs("hi".into(), vec![img("orig-bytes")], "hi".into());
        assert_eq!(runtime.text, "hi");
        assert_eq!(runtime.images, vec![img("orig-bytes")]);
        assert_eq!(echo.text, "hi");
        assert_eq!(echo.images, vec![img("orig-bytes")]);
    }

    #[test]
    fn resolve_provider_name_prefers_override_then_default() {
        let mut config = Config::default();
        config.default_provider = "default-prov".to_string();

        // Explicit override wins.
        assert_eq!(resolve_provider_name(&config, Some("chosen")), "chosen");
        // No override → falls back to the config default.
        assert_eq!(resolve_provider_name(&config, None), "default-prov");
    }

    /// Trust round-trip at the daemon layer: trust_project → is_project_trusted → partition_by_trust
    /// clears blocked list.  Uses JEIKCODE_MCP_TRUST_STORE as the test seam so we never touch the
    /// developer's real trust store.
    #[test]
    #[serial_test::serial]
    fn mcp_trust_round_trip_clears_blocked() {
        use jeikcode_capabilities::mcp::config::{
            McpConfigSource, McpServerConfig, McpTransportConfig,
        };
        use jeikcode_capabilities::mcp::trust::{
            is_project_trusted, partition_by_trust, trust_project,
        };

        let store_dir = tempfile::tempdir().unwrap();
        // SAFETY: test seam; serial attribute prevents concurrent mutation.
        unsafe {
            std::env::set_var(
                "JEIKCODE_MCP_TRUST_STORE",
                store_dir.path().join("mcp_trust_daemon_test.json"),
            );
        }

        let proj = store_dir.path().join("fake-project");

        // Before trust: project-source server appears in blocked.
        let project_cfg = McpServerConfig {
            name: "untrusted-server".to_string(),
            disabled: false,
            config: McpTransportConfig::Stdio {
                command: "true".to_string(),
                args: vec![],
                env: Default::default(),
                timeout_ms: None,
            },
            source: McpConfigSource::Project,
            trust: false,
            auto_approve: vec![],
            max_concurrent_calls: jeikcode_capabilities::mcp::config::DEFAULT_MAX_CONCURRENT_CALLS,
            scope: jeikcode_capabilities::mcp::McpScope::Project,
        };
        let part_before = partition_by_trust(vec![project_cfg.clone()], &proj);
        assert_eq!(
            part_before.blocked.len(),
            1,
            "untrusted project: server should be blocked"
        );
        assert!(part_before.allowed.is_empty());
        assert!(
            !is_project_trusted(&proj),
            "fresh store: project must be untrusted"
        );

        // Trust the project.
        trust_project(&proj).expect("trust_project must not fail");
        assert!(
            is_project_trusted(&proj),
            "after trust_project: project must be trusted"
        );

        // After trust: same config yields empty blocked.
        let part_after = partition_by_trust(vec![project_cfg], &proj);
        assert!(
            part_after.blocked.is_empty(),
            "trusted project: blocked must be empty"
        );
        assert_eq!(part_after.allowed.len(), 1);

        // Cleanup env so other serial tests see a clean state.
        unsafe { std::env::remove_var("JEIKCODE_MCP_TRUST_STORE") };
    }

    #[test]
    fn real_empty_terminal_snapshot_clears_the_conversation() {
        // Seed the buffer with a cold-summary synthetic (kernel encoding) + a real
        // user message; an empty authoritative terminal must wipe BOTH — inline cold
        // summaries are just messages now, so nothing survives an empty snapshot.
        let mut cold = Message::user(format!(
            "{}stale summary",
            jeikcode_kernel::message::LEGACY_COLD_SUMMARY_PREFIX
        ));
        cold.synthetic = true;
        cold.internal_origin =
            Some(jeikcode_kernel::message::LEGACY_COLD_SUMMARY_ORIGIN.to_string());
        let mut buffer = vec![cold, Message::user("cancelled prompt")];

        install_authoritative_terminal_snapshot(&mut buffer, SessionSnapshot::new(Vec::new()), &[]);

        assert!(buffer.is_empty());
        assert!(jeikcode_kernel::message::cold_summaries_from_messages(&buffer).is_empty());
    }

    /// The webui `/live/mode` body + `mode`/`snapshot` SSE events serialize the
    /// mode as lowercase `build`/`accept_edits`/`bypass`/`plan`. The frontend `ApprovalMode`
    /// union depends on these EXACT strings — lock the wire contract.
    #[test]
    fn approval_mode_wire_strings_are_lowercase() {
        let cases = [
            (ApprovalMode::Build, "build"),
            (ApprovalMode::AcceptEdits, "accept_edits"),
            (ApprovalMode::Plan, "plan"),
            (ApprovalMode::Auto, "bypass"),
        ];
        for (mode, wire) in cases {
            // Serialize (used by Snapshot.mode + ModeChanged broadcast).
            assert_eq!(serde_json::to_value(mode).unwrap(), serde_json::json!(wire));
            // Deserialize (the `/live/mode` request body → LiveModeReq.mode).
            let back: ApprovalMode = serde_json::from_value(serde_json::json!(wire)).unwrap();
            assert_eq!(back, mode);
        }
        // Default is Build (the safe interactive-approval mode).
        assert_eq!(ApprovalMode::default(), ApprovalMode::Build);
    }

    #[test]
    fn fallback_approval_is_closed_for_prompt_required_modes() {
        assert!(matches!(
            fallback_approval_decision(ApprovalMode::Plan),
            PermissionDecision::Deny
        ));
        assert!(matches!(
            fallback_approval_decision(ApprovalMode::AcceptEdits),
            PermissionDecision::Deny
        ));
        assert!(matches!(
            fallback_approval_decision(ApprovalMode::Build),
            PermissionDecision::AllowOnce
        ));
        assert!(matches!(
            fallback_approval_decision(ApprovalMode::Auto),
            PermissionDecision::AllowOnce
        ));
    }

    #[test]
    fn native_runtime_mode_preserves_all_approval_modes() {
        let cases = [
            (ApprovalMode::Build, jeikcode_coding::RuntimeMode::Build),
            (
                ApprovalMode::AcceptEdits,
                jeikcode_coding::RuntimeMode::AcceptEdits,
            ),
            (ApprovalMode::Auto, jeikcode_coding::RuntimeMode::Auto),
            (ApprovalMode::Plan, jeikcode_coding::RuntimeMode::Plan),
        ];

        for (approval_mode, runtime_mode) in cases {
            assert_eq!(native_runtime_mode(approval_mode), runtime_mode);
        }
    }

    #[tokio::test]
    async fn approval_mode_get_returns_current_runtime_mode() {
        let _mode_guard = ScopedApprovalModeForTest::new();
        live_set_mode(ApprovalMode::Auto);

        let response = approval_mode_get(axum::extract::Query(ApprovalModeQuery::default()))
            .await
            .into_response();
        assert_eq!(response.status().as_u16(), 200);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read response body");
        let value: serde_json::Value =
            serde_json::from_slice(&body).expect("approval mode response json");

        assert_eq!(
            value,
            serde_json::json!({ "ok": true, "mode": "bypass", "global": false })
        );
    }

    #[tokio::test]
    async fn approval_mode_session_scoped_isolation() {
        let _mode_guard = ScopedApprovalModeForTest::new();
        live_set_mode(ApprovalMode::Build);
        live_set_session_approval_mode(Some("session-alpha"), ApprovalMode::Plan);

        // The session switch becomes the process-lifetime default.
        let resp_default = approval_mode_get(axum::extract::Query(ApprovalModeQuery::default()))
            .await
            .into_response();
        let body_default = axum::body::to_bytes(resp_default.into_body(), usize::MAX)
            .await
            .expect("read response body");
        let val_default: serde_json::Value = serde_json::from_slice(&body_default).expect("json");
        assert_eq!(
            val_default,
            serde_json::json!({ "ok": true, "mode": "plan", "global": false })
        );

        // Scoped query for session-alpha returns isolated Plan mode.
        let resp_alpha = approval_mode_get(axum::extract::Query(ApprovalModeQuery {
            session_id: Some("session-alpha".to_string()),
        }))
        .await
        .into_response();
        let body_alpha = axum::body::to_bytes(resp_alpha.into_body(), usize::MAX)
            .await
            .expect("read response body");
        let val_alpha: serde_json::Value = serde_json::from_slice(&body_alpha).expect("json");
        assert_eq!(
            val_alpha,
            serde_json::json!({ "ok": true, "mode": "plan", "global": false })
        );

        // Other session without explicit override falls back to the process default.
        let resp_beta = approval_mode_get(axum::extract::Query(ApprovalModeQuery {
            session_id: Some("session-beta".to_string()),
        }))
        .await
        .into_response();
        let body_beta = axum::body::to_bytes(resp_beta.into_body(), usize::MAX)
            .await
            .expect("read response body");
        let val_beta: serde_json::Value = serde_json::from_slice(&body_beta).expect("json");
        assert_eq!(
            val_beta,
            serde_json::json!({ "ok": true, "mode": "plan", "global": false })
        );

        // Clearing session-alpha restores fallback to the process default.
        live_clear_session_approval_mode("session-alpha");
        let resp_cleared = approval_mode_get(axum::extract::Query(ApprovalModeQuery {
            session_id: Some("session-alpha".to_string()),
        }))
        .await
        .into_response();
        let body_cleared = axum::body::to_bytes(resp_cleared.into_body(), usize::MAX)
            .await
            .expect("read response body");
        let val_cleared: serde_json::Value = serde_json::from_slice(&body_cleared).expect("json");
        assert_eq!(
            val_cleared,
            serde_json::json!({ "ok": true, "mode": "plan", "global": false })
        );
    }

    #[test]
    fn global_mode_switch_overrides_every_session_and_reverts_cleanly() {
        let _guard = ScopedApprovalModeForTest::new();
        live_set_session_approval_mode(Some("sess-a"), ApprovalMode::Plan);
        live_set_session_approval_mode(Some("sess-b"), ApprovalMode::AcceptEdits);

        // 默认关闭：各会话独立。
        assert!(!live_global_mode_enabled());
        assert_eq!(
            live_session_approval_mode(Some("sess-a")),
            ApprovalMode::Plan
        );

        // 开启全局：所有会话统一跟随全局模式，会话级记录被暂时忽略。
        live_set_global_mode_enabled(true, Some(ApprovalMode::Auto));
        assert!(live_global_mode_enabled());
        assert_eq!(
            live_session_approval_mode(Some("sess-a")),
            ApprovalMode::Auto
        );
        assert_eq!(
            live_session_approval_mode(Some("sess-b")),
            ApprovalMode::Auto
        );
        // 全局开启时不再暴露会话级真相（避免反向覆盖）。
        assert!(live_session_approval_mode_cached(Some("sess-a")).is_none());

        // 关闭全局：各会话恢复自己的记录。
        live_set_global_mode_enabled(false, None);
        assert!(!live_global_mode_enabled());
        assert_eq!(
            live_session_approval_mode(Some("sess-a")),
            ApprovalMode::Plan
        );
        assert_eq!(
            live_session_approval_mode(Some("sess-b")),
            ApprovalMode::AcceptEdits
        );
    }

    /// Session rows/details must report the GLOBAL mode while the switch is on;
    /// otherwise a cold start reads the session's stale disk value and flashes
    /// the old mode before the broadcast corrects it.
    #[test]
    fn display_mode_helper_reports_global_while_switch_is_on() {
        let _guard = ScopedApprovalModeForTest::new();
        live_set_session_approval_mode(Some("s1"), ApprovalMode::Plan);
        assert_eq!(live_display_approval_mode_wire("s1", Some("plan")), "plan");

        live_set_global_mode_enabled(true, Some(ApprovalMode::Auto));
        assert_eq!(
            live_display_approval_mode_wire("s1", Some("plan")),
            "bypass",
            "session row must follow the global switch"
        );
        assert_eq!(
            live_display_approval_mode_wire("never-seen", None),
            "bypass"
        );

        live_set_global_mode_enabled(false, None);
        assert_eq!(live_display_approval_mode_wire("s1", Some("plan")), "plan");
        // Meta absent → in-memory session cache still wins over the process default.
        assert_eq!(live_display_approval_mode_wire("s1", None), "plan");
    }

    #[test]
    fn mode_global_event_serializes_its_switch_state() {
        let on = serde_json::to_value(crate::GlobalWireEvent::ModeGlobal {
            enabled: true,
            mode: "plan".into(),
        })
        .unwrap();
        assert_eq!(on["type"], "mode_global");
        assert_eq!(on["enabled"], true);
        assert_eq!(on["mode"], "plan");

        let off = serde_json::to_value(crate::GlobalWireEvent::ModeGlobal {
            enabled: false,
            mode: "build".into(),
        })
        .unwrap();
        assert_eq!(off["enabled"], false);
    }

    #[tokio::test]
    async fn approval_mode_broadcasts_to_global_bus() {
        let _mode_guard = ScopedApprovalModeForTest::new();
        let mut global_rx = crate::global_events().subscribe();

        // 切换 session 专属模式
        live_set_mode_for_session(Some("session-sync-test"), ApprovalMode::Auto);

        // 验证广播事件
        let event = tokio::time::timeout(std::time::Duration::from_millis(500), global_rx.recv())
            .await
            .expect("receive global event in time")
            .expect("valid event");

        match event {
            crate::GlobalWireEvent::SessionMode { session_id, mode } => {
                assert_eq!(session_id, Some("session-sync-test".to_string()));
                assert_eq!(mode, "bypass");
            }
            other => panic!("expected SessionMode event, got: {other:?}"),
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn persisted_agent_mode_policy_applies_broadcasts_and_cold_starts() {
        let home = crate::tests::ScopedChatHome::new();
        let _mode_guard = ScopedApprovalModeForTest::new();
        let state = crate::tests::chat_test_state(&home);
        let mut global_rx = crate::global_events().subscribe();

        // 保存“全局模式 = plan”，当场生效并广播 ModeGlobal(enabled=true, mode="plan")。
        crate::api_config::post_desktop_settings(
            axum::extract::State(state.clone()),
            axum::Json(crate::api_config::DesktopSettingsUpdate {
                close_action: None,
                agent_mode_policy: Some("global".to_string()),
                agent_global_mode: Some("plan".to_string()),
                ..Default::default()
            }),
        )
        .await;

        assert!(live_global_mode_enabled());
        assert_eq!(live_current_approval_mode(), ApprovalMode::Plan);

        let mut saw_global_plan = false;
        while let Ok(Ok(ev)) =
            tokio::time::timeout(std::time::Duration::from_millis(50), global_rx.recv()).await
        {
            if matches!(
                ev,
                crate::GlobalWireEvent::ModeGlobal {
                    enabled: true,
                    ref mode
                } if mode == "plan"
            ) {
                saw_global_plan = true;
                break;
            }
        }
        assert!(
            saw_global_plan,
            "saving global agent mode policy must broadcast ModeGlobal(enabled=true, mode=plan)"
        );

        // 模拟进程大退冷启动：重置内存状态后再调用 init_agent_mode_from_desktop_settings()。
        live_set_global_mode_enabled(false, Some(ApprovalMode::Build));
        init_agent_mode_from_desktop_settings();
        assert!(live_global_mode_enabled());
        assert_eq!(live_current_approval_mode(), ApprovalMode::Plan);

        // 切回“记忆模式”：保存后当场关闭全局覆盖并广播 ModeGlobal(enabled=false)。
        crate::api_config::post_desktop_settings(
            axum::extract::State(state),
            axum::Json(crate::api_config::DesktopSettingsUpdate {
                close_action: None,
                agent_mode_policy: Some("memory".to_string()),
                agent_global_mode: None,
                ..Default::default()
            }),
        )
        .await;

        assert!(!live_global_mode_enabled());
        let mut saw_memory_switch = false;
        while let Ok(Ok(ev)) =
            tokio::time::timeout(std::time::Duration::from_millis(50), global_rx.recv()).await
        {
            if matches!(
                ev,
                crate::GlobalWireEvent::ModeGlobal { enabled: false, .. }
            ) {
                saw_memory_switch = true;
                break;
            }
        }
        assert!(
            saw_memory_switch,
            "saving memory agent mode policy must broadcast ModeGlobal(enabled=false)"
        );

        // 冷启动再次以记忆模式启动（global=false）。
        live_set_global_mode_enabled(true, Some(ApprovalMode::Auto));
        init_agent_mode_from_desktop_settings();
        assert!(!live_global_mode_enabled());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn approval_mode_global_toggle_persists_and_survives_cold_start() {
        let home = crate::tests::ScopedChatHome::new();
        let _mode_guard = ScopedApprovalModeForTest::new();
        let state = crate::tests::chat_test_state(&home);
        live_set_global_mode_enabled(false, Some(ApprovalMode::Build));

        // The bottom-bar pill toggles the global override through `/approval_mode`;
        // it must write the same desktop-settings.json policy as the dialog.
        let _ = approval_mode_set(
            axum::extract::State(state.clone()),
            axum::Json(LiveModeReq {
                mode: ApprovalMode::Plan,
                session_id: None,
                global: Some(true),
            }),
        )
        .await;
        let path = home.path().join("desktop-settings.json");
        let saved = crate::api_config::load_desktop_settings_payload_at(&path);
        assert_eq!(saved.agent_mode_policy, "global");
        assert_eq!(saved.agent_global_mode, "plan");
        assert!(live_global_mode_enabled());
        assert_eq!(live_current_approval_mode(), ApprovalMode::Plan);

        // A mode switch while the override stays on updates the durable default.
        let _ = approval_mode_set(
            axum::extract::State(state.clone()),
            axum::Json(LiveModeReq {
                mode: ApprovalMode::Auto,
                session_id: Some("ignored-while-global".into()),
                global: None,
            }),
        )
        .await;
        let saved = crate::api_config::load_desktop_settings_payload_at(&path);
        assert_eq!(saved.agent_mode_policy, "global");
        assert_eq!(saved.agent_global_mode, "bypass");

        // Cold start must restore the override + mode from disk, not the process default.
        live_set_global_mode_enabled(false, Some(ApprovalMode::Build));
        init_agent_mode_from_desktop_settings();
        assert!(live_global_mode_enabled());
        assert_eq!(live_current_approval_mode(), ApprovalMode::Auto);

        // Turning the override off persists the memory policy: refresh/restart keeps it off.
        let _ = approval_mode_set(
            axum::extract::State(state),
            axum::Json(LiveModeReq {
                mode: ApprovalMode::Auto,
                session_id: None,
                global: Some(false),
            }),
        )
        .await;
        let saved = crate::api_config::load_desktop_settings_payload_at(&path);
        assert_eq!(saved.agent_mode_policy, "memory");

        live_set_global_mode_enabled(true, Some(ApprovalMode::Plan));
        init_agent_mode_from_desktop_settings();
        assert!(!live_global_mode_enabled());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn session_scoped_switch_sets_process_default_without_persisting() {
        let home = crate::tests::ScopedChatHome::new();
        let _mode_guard = ScopedApprovalModeForTest::new();
        let state = crate::tests::chat_test_state(&home);
        live_set_global_mode_enabled(false, Some(ApprovalMode::Build));

        // Explicit session switch also becomes the process-lifetime default, but
        // session-scoped requests with global=None never write desktop-settings.
        let _ = approval_mode_set(
            axum::extract::State(state.clone()),
            axum::Json(LiveModeReq {
                mode: ApprovalMode::Plan,
                session_id: Some("sess-lifetime".into()),
                global: None,
            }),
        )
        .await;
        assert_eq!(live_current_approval_mode(), ApprovalMode::Plan);
        let saved = crate::api_config::load_desktop_settings_payload_at(
            &home.path().join("desktop-settings.json"),
        );
        assert_eq!(saved.agent_mode_policy, "memory");
        assert_eq!(saved.agent_global_mode, "build");

        // Daemon cold start without an explicit global policy resets to Build.
        live_set_global_mode_enabled(false, Some(ApprovalMode::Build));
        init_agent_mode_from_desktop_settings();
        assert_eq!(live_current_approval_mode(), ApprovalMode::Build);
    }

    #[tokio::test]
    async fn live_provider_without_session_id_keeps_global_default_until_first_turn() {
        let home = crate::tests::ScopedChatHome::new();
        std::fs::write(
            home.path().join("config.toml"),
            r#"default_model = "model-a"
default_provider = "model-a"

[providers.model-a]
type = "openai"
api_key = "k"
base_url = "https://example.test/v1"
model = "m-a"

[providers.model-b]
type = "openai"
api_key = "k"
base_url = "https://example.test/v1"
model = "m-b"
"#,
        )
        .unwrap();

        let before = jeikcode_config::ConfigStore::default_store()
            .read()
            .unwrap()
            .config;
        assert_eq!(before.default_provider, "model-a");

        let state = crate::tests::chat_test_state(&home);
        let _ = live_provider(
            axum::extract::State(state),
            axum::Json(LiveProviderReq {
                provider: "model-b".into(),
                session_id: None,
            }),
        )
        .await;

        let after = jeikcode_config::ConfigStore::default_store()
            .read()
            .unwrap()
            .config;
        assert_eq!(after.default_model.as_deref(), Some("model-a"));
        assert_eq!(after.default_provider, "model-a");
    }

    #[tokio::test]
    async fn live_provider_scoped_to_session_draft_does_not_mutate_global_config() {
        let home = crate::tests::ScopedChatHome::new();
        std::fs::write(
            home.path().join("config.toml"),
            "default_provider = \"base-model\"\n",
        )
        .unwrap();

        let initial_default = jeikcode_config::ConfigStore::default_store()
            .read()
            .unwrap()
            .config
            .default_provider
            .clone();

        crate::native_live::set_session_draft_provider(
            "draft-provider-test".to_string(),
            "special-isolated-model".to_string(),
        );

        assert_eq!(
            crate::native_live::get_session_draft_provider("draft-provider-test").as_deref(),
            Some("special-isolated-model")
        );

        let after_default = jeikcode_config::ConfigStore::default_store()
            .read()
            .unwrap()
            .config
            .default_provider
            .clone();
        assert_eq!(initial_default, after_default);

        assert_eq!(
            crate::native_live::take_session_draft_provider("draft-provider-test").as_deref(),
            Some("special-isolated-model")
        );
        assert!(crate::native_live::get_session_draft_provider("draft-provider-test").is_none());
    }

    /// Regression guard (2nd occurrence — see the `never eprintln` note near the
    /// top of this file). Under `/webui` the live path runs IN the TUI
    /// process, so a console print writes straight to the shared terminal and
    /// corrupts the TUI — a stray native-runtime startup diagnostic
    /// landed on the input line when a dir switch during sync spun up the live
    /// stack. Every diagnostic in this file must use the file-sink `ctrace!`.
    ///
    /// This scans our own source for the print-macro family (`print!` / `println!`
    /// / `eprint!` / `eprintln!`) plus `dbg!`, which cover the realistic
    /// regressions. It does NOT catch raw handle writes (`write!(io::stdout(), …)`)
    /// — those are left to the module-level `#![deny(clippy::print_stdout, …)]`
    /// and review, since a `stdout(`/`stderr(` substring scan false-positives on
    /// `Command::stdout(Stdio::…)` and friends. Backstop, not a proof.
    #[test]
    fn no_console_prints_in_live_path() {
        let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/live_api.rs"))
            .expect("read live_api.rs source");
        // Needles built at runtime so this test body doesn't match itself. The
        // "println" needle also catches the eprintln variant (it ends the same
        // way); the "print" needle catches the eprint variant; "dbg" catches the
        // one-keystroke debug print that writes to stderr.
        let needles = [
            format!("{}{}", "println", "!("),
            format!("{}{}", "print", "!("),
            format!("{}{}", "dbg", "!("),
        ];
        for (i, line) in src.lines().enumerate() {
            if let Some(hit) = needles.iter().find(|n| line.contains(n.as_str())) {
                panic!(
                    "console print (`{}`) at live_api.rs:{} — use ctrace! (file sink), \
                     never a console print: the /webui live path runs in the TUI process \
                     and any stdout/stderr write here corrupts the terminal. Line: {}",
                    hit,
                    i + 1,
                    line.trim(),
                );
            }
        }
    }

    // 回归：/live/message 必须解析显式 provider，但不接受 per-message mode 覆盖。
    #[test]
    fn live_message_parses_optional_provider() {
        // 带 provider 的请求体被解析。
        // `approval_mode` is deliberately ignored here: live approval mode is
        // global runtime state changed only through /approval_mode or /live/mode,
        // not a per-message override.
        let req: LiveMessageReq =
            serde_json::from_str(r#"{"message":"hi","provider":"openai","approval_mode":"plan"}"#)
                .unwrap();
        assert_eq!(req.provider.as_deref(), Some("openai"));

        // 不带 provider 的请求体默认 None。
        let req2: LiveMessageReq = serde_json::from_str(r#"{"message":"hi"}"#).unwrap();
        assert_eq!(req2.provider, None);
    }

    #[test]
    fn live_message_reloads_only_when_the_runtime_provider_identity_changes() {
        assert!(!provider_reload_required(
            "ds-gf",
            "fingerprint-a",
            "ds-gf",
            "fingerprint-a",
        ));
        assert!(provider_reload_required(
            "ds-gf",
            "fingerprint-a",
            "ds-gf",
            "fingerprint-b",
        ));
        assert!(provider_reload_required(
            "ds-gf",
            "fingerprint-a",
            "other",
            "fingerprint-a",
        ));
    }

    /// Regression: the registry path of `/live/message` must consult the
    /// registry's cached provider fingerprint and decide whether to
    /// reassemble. Mirrors the comparison the request handler performs
    /// before issuing `reassemble_provider`, so an incorrect cache lookup
    /// shows up here even without spinning up a full AppState.
    #[test]
    fn registry_fingerprint_cache_triggers_reload_on_change() {
        let reg = jeikcode_coding::session_runtime_registry::SessionRuntimeRegistry::new();
        let session = "test-session".to_string();

        // No cached fingerprint yet — the handler treats this as "needs
        // reload" so a freshly attached registry handle is force-aligned
        // with the request's `provider` on first submit.
        let requested_fp = "fingerprint-b";
        let needs_reload = reg
            .provider_fingerprint(&session)
            .as_deref()
            .map(|bound| bound != requested_fp)
            .unwrap_or(true);
        assert!(
            needs_reload,
            "missing cache must trigger reload on first submit"
        );

        // After the handler caches the bound fingerprint, a request that
        // matches must NOT trigger a reload (reassembly is heavyweight).
        reg.set_provider_fingerprint(&session, Some(requested_fp.to_string()));
        let needs_reload = reg
            .provider_fingerprint(&session)
            .as_deref()
            .map(|bound| bound != requested_fp)
            .unwrap_or(true);
        assert!(
            !needs_reload,
            "matching fingerprint must skip reload to avoid pointless reassembly"
        );

        // A different requested fingerprint must trigger a reload so the
        // registry handle does not silently keep using the stale model.
        let needs_reload = reg
            .provider_fingerprint(&session)
            .as_deref()
            .map(|bound| bound != "fingerprint-c")
            .unwrap_or(true);
        assert!(
            needs_reload,
            "mismatched fingerprint must trigger reload to honor the new model"
        );
    }

    #[test]
    #[serial_test::serial]
    fn live_working_dir_updates_daemon_project_view() {
        let dir_a = std::path::PathBuf::from("/tmp/jeikcode-test-a");
        let dir_b = std::path::PathBuf::from("/tmp/jeikcode-test-b");

        // Initialize DAEMON_PROJECT with a test ProjectStateStore.
        let project_state = crate::ProjectState {
            working_dir: dir_a.clone(),
            previous_dir: None,
            recent_dirs: vec![dir_a.clone()],
            name: "test-a".to_string(),
        };
        let project_store = Arc::new(tokio::sync::RwLock::new(project_state));
        *crate::DAEMON_PROJECT.lock().unwrap() = Some(project_store.clone());

        live_set_working_dir(dir_b.clone());

        {
            let project = project_store.blocking_read();
            assert_eq!(project.working_dir, dir_b);
            assert_eq!(project.previous_dir.as_ref(), Some(&dir_a));
            assert_eq!(project.name, "jeikcode-test-b");
            assert_eq!(project.recent_dirs, vec![dir_b.clone(), dir_a.clone()]);
        }

        *crate::DAEMON_PROJECT.lock().unwrap() = None;
    }

    // 回归：无图时视觉预处理是直通的——caption 原样返回，不触碰 config/网络。
    // （有图的 VL 流式路径覆盖在 jeikcode_coding::vision::run_vl_caption 的单测里。）
    #[tokio::test]
    async fn preprocess_live_caption_is_passthrough_without_images() {
        let out =
            preprocess_live_caption("看下这个图片", &[], None, None, &std::env::temp_dir()).await;
        assert_eq!(out, "看下这个图片");
    }

    #[test]
    fn live_runtime_config_parks_interactive_requests_without_timeout() {
        let runtime = live_runtime_config(
            &jeikcode_config::config::Config::default(),
            "missing-test-provider",
            &std::env::temp_dir(),
        );
        assert!(runtime.interactive);
        assert_eq!(
            crate::kernel_runtime::coding_config_from_runtime(&runtime).request_timeout,
            None
        );
    }

    #[test]
    fn format_user_input_as_final_answer_lists_abcd_options() {
        let payload = serde_json::json!({
            "header": "部署方式",
            "question": "选哪种？",
            "mode": "single",
            "options": [
                { "label": "Docker", "description": "容器" },
                { "label": "裸机" }
            ]
        });
        let text = format_user_input_as_final_answer(&payload);
        assert!(
            text.contains("再发一条消息"),
            "must ask user to send next message"
        );
        assert!(text.contains("部署方式"));
        assert!(text.contains("选哪种"));
        assert!(text.contains("**A.** Docker"));
        assert!(text.contains("**B.** 裸机"));
    }

    #[test]
    fn format_user_input_as_final_answer_batch_questions() {
        let payload = serde_json::json!({
            "questions": [
                {
                    "header": "Q1",
                    "question": "first?",
                    "mode": "single",
                    "options": [{ "label": "Yes" }, { "label": "No" }]
                },
                {
                    "header": "Q2",
                    "question": "second?",
                    "mode": "text"
                }
            ]
        });
        let text = format_user_input_as_final_answer(&payload);
        assert!(text.contains("### 问题 1"));
        assert!(text.contains("### 问题 2"));
        assert!(text.contains("**A.** Yes"));
    }

    #[test]
    fn residual_user_input_decline_is_declined_true() {
        let single = residual_user_input_decline(
            &serde_json::json!({
                "header": "H",
                "question": "Q?",
                "mode": "text"
            }),
            "wait for next message",
        );
        assert_eq!(single["declined"], true);
        assert_eq!(single["text"], "wait for next message");
        assert!(single.get("responses").is_none());

        let batch = residual_user_input_decline(
            &serde_json::json!({
                "questions": [
                    { "header": "A", "question": "1?", "mode": "text" },
                    { "header": "B", "question": "2?", "mode": "text" }
                ]
            }),
            "wait for next message",
        );
        assert!(batch["responses"].as_array().unwrap().len() == 2);
        assert_eq!(batch["responses"][0]["declined"], true);
        assert_eq!(batch["responses"][1]["text"], "wait for next message");
    }

    #[tokio::test]
    async fn chat_permission_wait_reports_driver_timeout() {
        let (_tx, rx) = tokio::sync::oneshot::channel();
        let outcome =
            await_chat_permission_response(rx, Some(std::time::Duration::from_millis(1))).await;

        assert!(matches!(outcome, ChatPermissionWaitOutcome::TimedOut));
    }

    #[tokio::test]
    async fn chat_permission_cancel_wins_when_submission_is_already_ready() {
        let responders = crate::permission_bridge::PermissionResponders::new();
        let (tx, rx) = tokio::sync::oneshot::channel();
        responders.register("session-1".into(), "approval-1".into(), "bash".into(), tx);
        let delivery = responders.deliver(
            "session-1",
            "approval-1",
            crate::permission_bridge::PermissionSubmission {
                decision: PermissionDecision::AllowOnce,
                persist: false,
            },
        );
        let crate::permission_bridge::PermissionDelivery::Submitted { accepted, .. } = delivery
        else {
            panic!("approval submission must be queued")
        };

        let cancel = CancellationToken::new();
        cancel.cancel();
        let event = {
            let response =
                await_chat_permission_response(rx, Some(std::time::Duration::from_secs(1)));
            tokio::pin!(response);
            next_chat_permission_driver_event(&cancel, false, response.as_mut()).await
        };

        assert!(matches!(event, ChatPermissionDriverEvent::Cancelled));
        assert!(
            accepted.await.is_err(),
            "a cancellation-winning approval race must not acknowledge HTTP success"
        );
    }

    #[tokio::test]
    async fn chat_stop_gate_prevents_runtime_consumption_after_stop_linearizes() {
        let stop_gate = Arc::new(tokio::sync::Mutex::new(true));
        let cancel = CancellationToken::new();
        cancel.cancel();
        let consumed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let consumed_by_future = consumed.clone();

        let result = consume_chat_permission_if_running(&stop_gate, &cancel, async move {
            consumed_by_future.store(true, std::sync::atomic::Ordering::SeqCst);
            7usize
        })
        .await;

        assert_eq!(result, None);
        assert!(!consumed.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn interactive_chat_driver_disables_the_kernel_request_timeout() {
        let config = jeikcode_config::config::Config::default();
        let mut runtime_cfg = jeikcode_coding::CodingRuntimeConfig::from_config(
            &config,
            std::path::Path::new("."),
            None,
            false,
            false,
        );
        assert!(runtime_cfg.agent_config().request_timeout.is_some());
        configure_chat_runtime_interactivity(&mut runtime_cfg, true);
        assert!(runtime_cfg.agent_config().request_timeout.is_none());
    }

    #[tokio::test]
    async fn chat_permission_wait_returns_the_received_decision() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        tx.send(
            crate::permission_bridge::PermissionSubmissionEnvelope::without_ack(
                crate::permission_bridge::PermissionSubmission {
                    decision: PermissionDecision::AllowOnce,
                    persist: false,
                },
            ),
        )
        .unwrap();

        let outcome =
            await_chat_permission_response(rx, Some(std::time::Duration::from_secs(1))).await;

        let ChatPermissionWaitOutcome::Submission(envelope) = outcome else {
            panic!("queued decision must be returned")
        };
        assert_eq!(
            envelope.accept(),
            crate::permission_bridge::PermissionSubmission {
                decision: PermissionDecision::AllowOnce,
                persist: false,
            }
        );
    }

    #[tokio::test]
    async fn chat_user_input_wait_degrades_to_null_at_driver_timeout() {
        let (_tx, rx) = tokio::sync::oneshot::channel();
        let value =
            await_chat_user_input_response(rx, Some(std::time::Duration::from_millis(1))).await;
        assert!(value.is_null());
    }

    #[tokio::test]
    async fn chat_user_input_wait_returns_the_correlated_answer() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        tx.send(serde_json::json!({ "selected": ["Blue"] }))
            .unwrap();
        let value =
            await_chat_user_input_response(rx, Some(std::time::Duration::from_secs(1))).await;
        assert_eq!(value["selected"][0], "Blue");
    }

    #[test]
    fn restore_images_from_turn_base_preserves_history_user_display_payload() {
        let original_user = Message::user_with_images("识别图片内容", vec![img("aW1hZ2U=")]);
        let final_user =
            Message::user("识别图片内容\n\n[图片内容（由 vl-provider 识别）]\n一张图片");

        let messages = restore_images_from_turn_base(vec![final_user], &[original_user]);

        assert_eq!(messages[0].text, "识别图片内容");
        assert_eq!(messages[0].images.len(), 1);
        assert_eq!(messages[0].images[0].data, "aW1hZ2U=");
    }

    #[test]
    fn restore_images_from_turn_base_matches_user_turns_when_final_snapshot_has_system_prefix() {
        let original_user = Message::user_with_images("分析", vec![img("aW1hZ2U=")]);
        let final_messages = vec![
            Message::system("session context"),
            Message::system("memory"),
            Message::user("分析\n\n[图片内容（由 vl-provider 识别）]\n一张图片"),
            Message::assistant("done", Vec::new()),
        ];

        let messages = restore_images_from_turn_base(final_messages, &[original_user]);

        assert_eq!(messages[2].text, "分析");
        assert_eq!(messages[2].images.len(), 1);
        assert_eq!(messages[2].images[0].data, "aW1hZ2U=");
    }

    #[test]
    fn restore_images_from_turn_base_keeps_user_turn_ordinal_with_prior_text_user() {
        let prior_user = Message::user("上一轮问题");
        let image_user = Message::user_with_images("分析", vec![img("aW1hZ2U=")]);
        let final_messages = vec![
            Message::system("session context"),
            Message::user("上一轮问题"),
            Message::assistant("上一轮回答", Vec::new()),
            Message::user("分析\n\n[图片内容（由 vl-provider 识别）]\n一张图片"),
            Message::assistant("done", Vec::new()),
        ];

        let messages = restore_images_from_turn_base(final_messages, &[prior_user, image_user]);

        // The prior text-only user turn stays untouched (no images restored onto it).
        assert_eq!(messages[1].text, "上一轮问题");
        assert!(messages[1].images.is_empty());
        assert_eq!(messages[3].text, "分析");
        assert_eq!(messages[3].images.len(), 1);
        assert_eq!(messages[3].images[0].data, "aW1hZ2U=");
    }

    #[test]
    fn restore_images_from_turn_base_ignores_synthetic_user_ordinals() {
        let image_user = Message::user_with_images("分析图片", vec![img("aW1hZ2U=")]);
        let final_messages = vec![
            Message::synthetic_user("[Auto-read from error: src/main.rs]\nfn main() {}"),
            Message::user("分析图片\n\n[图片内容（由 vl-provider 识别）]\n一张图片"),
            Message::assistant("done", Vec::new()),
        ];

        let messages = restore_images_from_turn_base(
            final_messages,
            &[
                Message::synthetic_user("[Auto-read from error: src/main.rs]"),
                image_user,
            ],
        );

        // The synthetic user is skipped (not counted as a real user ordinal), so
        // its text is untouched and it never receives restored images.
        assert!(messages[0].synthetic);
        assert!(messages[0].text.contains("Auto-read"));
        assert!(messages[0].images.is_empty());
        assert_eq!(messages[1].text, "分析图片");
        assert_eq!(messages[1].images.len(), 1);
        assert_eq!(messages[1].images[0].data, "aW1hZ2U=");
    }

    #[test]
    fn native_live_projector_preserves_rate_limit_fields() {
        let mut projector = NativeLiveWireProjector::default();
        let wire = projector
            .project(crate::live_hub::LiveViewEvent::Runtime(
                CodingRuntimeEvent::Agent(jeikcode_kernel::event::AgentEvent::RateLimited {
                    reset_at_display: "18:09".into(),
                    reset_label: "5h".into(),
                    secs_until_reset: Some(7200),
                    auto_resuming: false,
                    server_message: Some("provider quota exhausted".into()),
                }),
            ))
            .expect("rate limit must reach the live wire");
        let json = serde_json::to_value(wire).unwrap();
        assert_eq!(json["type"], "rate_limited");
        assert_eq!(json["reset_at_display"], "18:09");
        assert_eq!(json["reset_label"], "5h");
        assert_eq!(json["secs_until_reset"], 7200);
        assert_eq!(json["server_message"], "provider quota exhausted");
    }

    #[test]
    fn native_live_projector_anchors_notices_to_the_streaming_round() {
        use jeikcode_kernel::event::AgentEvent as Kernel;

        let mut projector = NativeLiveWireProjector::default();
        // 回合边界（AssistantMessage）只记录身份，本身不上屏。
        assert!(projector
            .project(crate::live_hub::LiveViewEvent::Runtime(
                CodingRuntimeEvent::Agent(Kernel::AssistantMessage {
                    message_id: "m-round".into(),
                }),
            ))
            .is_none());

        // 黄色提示必须携带该轮的 message_id，否则前端只能挂到“最后一条”，
        // 压缩标记就会逐轮漂移到时间线尾部。
        let warning = projector
            .project(crate::live_hub::LiveViewEvent::Runtime(
                CodingRuntimeEvent::Agent(Kernel::Warning("conversation compacted".into())),
            ))
            .expect("warning must reach the live wire");
        let json = serde_json::to_value(&warning).unwrap();
        assert_eq!(json["type"], "warning");
        assert_eq!(json["message_id"], "m-round");

        let limited = projector
            .project(crate::live_hub::LiveViewEvent::Runtime(
                CodingRuntimeEvent::Agent(Kernel::RateLimited {
                    reset_at_display: "18:09".into(),
                    reset_label: "5h".into(),
                    secs_until_reset: Some(7200),
                    auto_resuming: false,
                    server_message: None,
                }),
            ))
            .expect("rate limit must reach the live wire");
        let json = serde_json::to_value(&limited).unwrap();
        assert_eq!(json["message_id"], "m-round");
    }

    #[test]
    fn native_live_projector_preserves_the_authoritative_stop_reason() {
        for (reason, expected) in [
            (jeikcode_kernel::event::StopReason::MaxRounds, "max_rounds"),
            (
                jeikcode_kernel::event::StopReason::RepeatLoop,
                "repeat_loop",
            ),
            (
                jeikcode_kernel::event::StopReason::ToolLoopDetected,
                "tool_loop_detected",
            ),
        ] {
            let mut projector = NativeLiveWireProjector::default();
            let wire = projector
                .project(crate::live_hub::LiveViewEvent::Runtime(
                    CodingRuntimeEvent::TurnFinished(jeikcode_coding::TurnCompletion::Completed {
                        turn_id: 7,
                        reason,
                        snapshot: std::sync::Arc::new(
                            jeikcode_kernel::message::SessionSnapshot::new(Vec::new()),
                        ),
                        stats: jeikcode_coding::RuntimeTurnStats::default(),
                    }),
                ))
                .expect("turn terminal must reach the live wire");
            let json = serde_json::to_value(wire).unwrap();
            assert_eq!(json["type"], "state");
            assert_eq!(json["running"], false);
            assert_eq!(json["stop_reason"], expected);
            assert!(json.get("message").is_none());
        }
    }

    #[test]
    fn native_live_projector_projects_runtime_stop_as_authoritative_state() {
        let mut projector = NativeLiveWireProjector::default();
        projector
            .tools
            .insert("call-1".into(), ("bash".into(), std::time::Instant::now()));
        let wire = projector
            .project(crate::live_hub::LiveViewEvent::Runtime(
                CodingRuntimeEvent::RuntimeStopped(jeikcode_coding::RuntimeExit {
                    reason: jeikcode_coding::RuntimeExitReason::OwnerStopped,
                    forced: false,
                }),
            ))
            .expect("runtime stop must reach the live wire");
        let json = serde_json::to_value(wire).unwrap();
        assert_eq!(json["type"], "state");
        assert_eq!(json["running"], false);
        assert_eq!(json["stop_reason"], "runtime_stopped");
        assert!(json["message"].as_str().is_some_and(|m| !m.is_empty()));
        assert!(projector.tools.is_empty());
    }

    #[test]
    fn native_live_projector_prioritizes_snapshot_failure_over_inner_stop_reason() {
        let mut projector = NativeLiveWireProjector::default();
        let wire = projector
            .project(crate::live_hub::LiveViewEvent::Runtime(
                CodingRuntimeEvent::TurnFinished(
                    jeikcode_coding::TurnCompletion::SnapshotUnavailable {
                        turn_id: 7,
                        reason: jeikcode_kernel::event::StopReason::Stopped,
                        error: jeikcode_coding::RuntimeSnapshotError {
                            message: "snapshot failed".into(),
                        },
                        stats: jeikcode_coding::RuntimeTurnStats::default(),
                    },
                ),
            ))
            .expect("snapshot failure must reach the live wire");
        let json = serde_json::to_value(wire).unwrap();
        assert_eq!(json["type"], "state");
        assert_eq!(json["running"], false);
        assert_eq!(json["stop_reason"], "snapshot_unavailable");
        assert_eq!(json["message"], "snapshot failed");
    }

    #[test]
    fn user_input_answer_preserves_single_and_batch_images() {
        let image = serde_json::json!({"media_type":"image/png", "data":"QUJD"});
        let single: UserInputAnswerReq =
            serde_json::from_value(serde_json::json!({"request_id": 1, "images": [image.clone()]}))
                .unwrap();
        assert_eq!(
            single.into_response_value()["images"],
            serde_json::json!([image.clone()])
        );
        let batch: UserInputAnswerReq = serde_json::from_value(serde_json::json!({"request_id": 2, "responses": [{"declined": false, "images": [image.clone()]}]})).unwrap();
        assert_eq!(
            batch.into_response_value()["responses"][0]["images"],
            serde_json::json!([image])
        );
        let legacy: UserInputAnswerReq =
            serde_json::from_value(serde_json::json!({"request_id": 3})).unwrap();
        assert_eq!(
            legacy.into_response_value()["images"],
            serde_json::json!([])
        );
    }

    #[test]
    fn user_input_answer_enforces_image_count_and_byte_budget() {
        let small = serde_json::json!({"media_type":"image/png", "data":"QUJD"});
        let ok: UserInputAnswerReq =
            serde_json::from_value(serde_json::json!({"request_id": 1, "images": [small]}))
                .unwrap();
        assert!(ok.validate_image_budget().is_ok());

        let eleven_imgs = vec![serde_json::json!({"media_type":"image/png", "data":"QUJD"}); 11];
        let eleven: UserInputAnswerReq =
            serde_json::from_value(serde_json::json!({"request_id": 2, "images": eleven_imgs}))
                .unwrap();
        assert!(eleven.validate_image_budget_with_limit(10).is_err());
        assert!(eleven.validate_image_budget_with_limit(20).is_ok());

        let huge_data = "A".repeat(MAX_USER_INPUT_TOTAL_BASE64_BYTES + 1);
        let huge_batch: UserInputAnswerReq = serde_json::from_value(serde_json::json!({
            "request_id": 3,
            "responses": [{"declined": false, "images": [{"media_type":"image/png", "data": huge_data}]}]
        }))
        .unwrap();
        assert!(huge_batch.validate_image_budget_with_limit(10).is_err());
    }

    #[test]
    fn native_live_projector_exposes_only_typed_user_input_requests() {
        use jeikcode_capabilities::tools::request_user_input::REQUEST_USER_INPUT_KIND;

        let mut projector = NativeLiveWireProjector::default();
        let request = jeikcode_coding::RuntimeRequest {
            id: 42,
            kind: REQUEST_USER_INPUT_KIND.into(),
            payload: serde_json::json!({
                "header": "Pick one",
                "question": "Red or blue?",
                "mode": "single",
                "options": [{ "label": "Red" }, { "label": "Blue" }]
            }),
            snapshot: None,
        };
        let wire = projector
            .project(crate::live_hub::LiveViewEvent::Runtime(
                CodingRuntimeEvent::Request(request),
            ))
            .expect("typed request must reach the live wire");
        let json = serde_json::to_value(wire).unwrap();
        assert_eq!(json["type"], "user_input_request");
        assert_eq!(json["request_id"], 42);
        assert_eq!(json["mode"], "single");
        assert_eq!(json["options"][0]["label"], "Red");

        let unknown = jeikcode_coding::RuntimeRequest {
            id: 43,
            kind: "unknown_future_kind".into(),
            payload: serde_json::Value::Null,
            snapshot: None,
        };
        assert!(projector
            .project(crate::live_hub::LiveViewEvent::Runtime(
                CodingRuntimeEvent::Request(unknown),
            ))
            .is_none());

        let resolved = projector
            .project(crate::live_hub::LiveViewEvent::RequestResolved {
                request_id: 42,
                kind: REQUEST_USER_INPUT_KIND.into(),
            })
            .expect("typed request terminal must reach the live wire");
        assert_eq!(
            serde_json::to_string(&resolved).unwrap(),
            r#"{"type":"user_input_resolved","request_id":42}"#
        );
        assert!(projector
            .project(crate::live_hub::LiveViewEvent::RequestResolved {
                request_id: 43,
                kind: "unknown_future_kind".into(),
            })
            .is_none());
    }

    #[test]
    fn native_live_permission_projects_runtime_generation_with_request_id() {
        use jeikcode_capabilities::tools::{ApprovalRequest, APPROVAL_KIND};

        let mut projector = NativeLiveWireProjector::default();
        let request = jeikcode_coding::RuntimeRequest {
            id: 1,
            kind: APPROVAL_KIND.into(),
            payload: serde_json::to_value(ApprovalRequest {
                call_id: "call-1".into(),
                tool: "write_file".into(),
                args: "{\"path\":\"README.md\"}".into(),
            })
            .unwrap(),
            snapshot: None,
        };
        let wire = projector
            .project_at_generation(
                Some("runtime-1"),
                9,
                crate::live_hub::LiveViewEvent::Runtime(CodingRuntimeEvent::Request(request)),
            )
            .expect("approval request must reach the live wire");
        let json = serde_json::to_value(wire).unwrap();
        assert_eq!(json["type"], "permission_request");
        assert_eq!(json["runtime_instance_id"], "runtime-1");
        assert_eq!(json["generation"], 9);
        assert_eq!(json["request_id"], 1);
        assert_eq!(json["call_id"], "call-1");
    }

    #[test]
    fn native_live_projector_ignores_raw_steer_runtime_event() {
        let mut projector = NativeLiveWireProjector::default();
        assert!(projector
            .project(crate::live_hub::LiveViewEvent::Runtime(
                jeikcode_coding::CodingRuntimeEvent::Agent(
                    jeikcode_kernel::event::AgentEvent::Steered {
                        count: 1,
                        inputs: vec![jeikcode_kernel::event::SteeredInput {
                            text: "unanchored duplicate".into(),
                            images: Vec::new(),
                            message_id: Some("m-steer-1".into()),
                            display_text: None,
                        }],
                    },
                ),
            ))
            .is_none());
    }

    #[test]
    fn native_live_projector_exposes_exact_steered_inputs() {
        let mut projector = NativeLiveWireProjector::default();
        let wire = projector
            .project(crate::live_hub::LiveViewEvent::Steered {
                count: 1,
                inputs: vec![jeikcode_kernel::event::SteeredInput {
                    text: "use the smaller fix".into(),
                    images: Vec::new(),
                    message_id: Some("m-steer-1".into()),
                    display_text: None,
                }],
                client_input_ids: vec![Some("web-1".into())],
                anchor_message_id: Some("assistant-before".into()),
            })
            .expect("steer acknowledgement must reach the live wire");
        let json = serde_json::to_value(wire).unwrap();
        assert_eq!(json["type"], "steered");
        assert_eq!(json["count"], 1);
        assert_eq!(json["inputs"][0]["text"], "use the smaller fix");
        assert_eq!(json["inputs"][0]["images"], serde_json::json!([]));
        assert_eq!(json["inputs"][0]["message_id"], "m-steer-1");
        assert_eq!(json["client_input_ids"][0], "web-1");
        assert_eq!(json["anchor_message_id"], "assistant-before");
    }

    #[test]
    fn native_live_projector_exposes_the_stored_user_prompt_identity() {
        let mut projector = NativeLiveWireProjector::default();
        let wire = projector
            .project(crate::live_hub::LiveViewEvent::Runtime(
                CodingRuntimeEvent::Agent(jeikcode_kernel::event::AgentEvent::UserMessage {
                    message_id: "m-user-1".into(),
                    turn_ordinal: 4,
                    message_index: 11,
                }),
            ))
            .expect("the stored user identity must reach the live wire");
        let json = serde_json::to_value(wire).unwrap();
        assert_eq!(json["type"], "user_identified");
        assert_eq!(json["message_id"], "m-user-1");
        assert_eq!(json["turn_ordinal"], 4);
        assert!(
            json.get("absolute_index").is_none(),
            "absolute_index 是内核 snapshot 下标，不是 display 下标，不得下发"
        );
    }

    #[test]
    fn native_live_projector_keeps_warning_and_tool_progress_distinct() {
        let mut projector = NativeLiveWireProjector::default();
        let warning = projector
            .project(crate::live_hub::LiveViewEvent::Runtime(
                CodingRuntimeEvent::Agent(jeikcode_kernel::event::AgentEvent::Warning(
                    "conversation compacted".into(),
                )),
            ))
            .expect("warning must reach the live wire");
        assert_eq!(
            serde_json::to_string(&warning).unwrap(),
            r#"{"type":"warning","message":"conversation compacted"}"#
        );

        let progress = projector
            .project(crate::live_hub::LiveViewEvent::Runtime(
                CodingRuntimeEvent::Agent(jeikcode_kernel::event::AgentEvent::ToolProgress {
                    call_id: "c1".into(),
                    message: "\u{1e}explore#4 · grep unwrap".into(),
                }),
            ))
            .expect("ephemeral tool progress must reach the live wire");
        let json = serde_json::to_value(progress).unwrap();
        assert_eq!(json["type"], "tool_progress");
        assert_eq!(json["id"], "c1");
        assert_eq!(json["progress"], "explore#4 · grep unwrap");

        let output = projector
            .project(crate::live_hub::LiveViewEvent::Runtime(
                CodingRuntimeEvent::Agent(jeikcode_kernel::event::AgentEvent::ToolProgress {
                    call_id: "c2".into(),
                    message: "compiling foo v0.1.0".into(),
                }),
            ))
            .expect("committed tool output must reach the live wire");
        let out_json = serde_json::to_value(output).unwrap();
        assert_eq!(out_json["type"], "tool_output");
        assert_eq!(out_json["id"], "c2");
        assert_eq!(out_json["chunk"], "compiling foo v0.1.0");
    }

    #[test]
    fn committed_compaction_event_exposes_exact_kernel_snapshot_messages() {
        use jeikcode_coding::runtime::{CompactionCompletion, CompactionOutcome};
        use jeikcode_kernel::message::{CompactTrigger, Message, SessionSnapshot};

        let mut kernel_message = Message::user("after compact");
        kernel_message.synthetic = true;
        let event = CodingRuntimeEvent::CompactionFinished {
            completion: CompactionCompletion::Completed(CompactionOutcome {
                trigger: CompactTrigger::Manual { focus: None },
                epoch: 1,
                removed_messages: 2,
                bytes_before: 100,
                bytes_after: 50,
                committed: true,
                estimated_tokens_before: 25,
                estimated_tokens_after: 12,
                fold_reason: None,
                committed_snapshot: Some(std::sync::Arc::new(SessionSnapshot::new(vec![
                    kernel_message,
                ]))),
            }),
        };

        let snapshot = committed_compaction_snapshot(&event)
            .expect("valid completion")
            .expect("committed snapshot");
        assert_eq!(snapshot.messages.len(), 1);
        assert!(snapshot.messages[0].synthetic);
        assert_eq!(snapshot.messages[0].text, "after compact");
        // Cold summaries live inline as synthetic messages; none tagged here.
        assert!(
            jeikcode_kernel::message::cold_summaries_from_messages(&snapshot.messages).is_empty()
        );
    }

    #[test]
    fn prepare_catalog_session_resume_any_project_locates_session_in_another_bucket() {
        use jeikcode_capabilities::session::{SessionManager, SessionMeta};
        use jeikcode_kernel::message::SessionSnapshot;

        let root = tempfile::tempdir().unwrap();
        let proj1_dir = root.path().join("proj1");
        let proj2_dir = root.path().join("proj2");
        std::fs::create_dir_all(&proj1_dir).unwrap();
        std::fs::create_dir_all(&proj2_dir).unwrap();

        let bucket1 = SessionManager::project_hash(&proj1_dir);
        let bucket2 = SessionManager::project_hash(&proj2_dir);

        let mgr2 = SessionManager::with_root(root.path().join(&bucket2));
        let lease2 = mgr2.acquire_lease("session-in-proj2").unwrap();
        let mut meta2 = SessionMeta::new("session-in-proj2", proj2_dir.to_string_lossy(), 1000);
        meta2.owner = jeikcode_capabilities::session::StorageOwner::Native;
        let snap2 = SessionSnapshot::new(vec![]);
        let pres2 = jeikcode_capabilities::session::PresentationFile::default();
        mgr2.commit_native_import(&lease2, Some(&snap2), Some(&pres2), &meta2)
            .unwrap();
        drop(lease2);

        // Searching explicitly in proj1 bucket fails
        let res1 = crate::legacy_convert::prepare_catalog_session_resume_in_project_root(
            root.path(),
            &bucket1,
            "session-in-proj2",
        )
        .unwrap();
        assert!(res1.is_none());

        // Searching across any project finds it in proj2 bucket
        let res2 = crate::legacy_convert::prepare_catalog_session_resume_any_project_in_root(
            root.path(),
            "session-in-proj2",
        )
        .unwrap();
        assert!(res2.is_some());
        let prepared = res2.unwrap();
        assert_eq!(prepared.project_bucket, bucket2);
        assert_eq!(prepared.view.meta.working_dir, proj2_dir.to_string_lossy());
    }

    #[test]
    fn session_draft_effort_override_is_isolated_from_other_sessions() {
        let config = jeikcode_config::config::Config::default();
        let dir = tempfile::tempdir().unwrap();
        crate::native_live::set_session_draft_effort(
            "draft-s1".to_string(),
            Some("high".into()),
            Some(16384),
        );

        let mut rt_s1 = jeikcode_coding::CodingRuntimeConfig::from_config(
            &config,
            dir.path(),
            None,
            false,
            false,
        );
        apply_session_effort_override(&mut rt_s1, dir.path(), Some("draft-s1"));
        assert_eq!(rt_s1.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(rt_s1.thinking_budget, Some(16384));

        let baseline = jeikcode_coding::CodingRuntimeConfig::from_config(
            &config,
            dir.path(),
            None,
            false,
            false,
        );
        let mut rt_s2 = jeikcode_coding::CodingRuntimeConfig::from_config(
            &config,
            dir.path(),
            None,
            false,
            false,
        );
        apply_session_effort_override(&mut rt_s2, dir.path(), Some("draft-s2"));
        assert_eq!(rt_s2.reasoning_effort, baseline.reasoning_effort);
        assert_eq!(rt_s2.thinking_budget, baseline.thinking_budget);

        assert_eq!(
            crate::native_live::take_session_draft_effort("draft-s1"),
            Some((Some("high".into()), Some(16384)))
        );
    }

    #[test]
    fn apply_session_effort_override_syncs_thinking_flags_and_clears_stale_budget() {
        let dir = tempfile::tempdir().unwrap();
        let manager = jeikcode_capabilities::session::SessionManager::for_project(dir.path());
        let session_id = "sess-effort-override";
        let lease = manager.acquire_lease(session_id).unwrap();
        let mut meta = jeikcode_capabilities::session::SessionMeta::new(
            session_id,
            dir.path().to_string_lossy(),
            1,
        );
        meta.owner = jeikcode_capabilities::session::StorageOwner::Native;
        meta.reasoning_effort = Some("high".into());
        meta.thinking_budget = None;
        manager
            .commit_native_import(
                &lease,
                Some(&jeikcode_kernel::message::SessionSnapshot::new(Vec::new())),
                Some(&jeikcode_capabilities::session::PresentationFile::default()),
                &meta,
            )
            .unwrap();
        drop(lease);

        let config = jeikcode_config::config::Config::default();
        let mut runtime = jeikcode_coding::CodingRuntimeConfig::from_config(
            &config,
            dir.path(),
            None,
            false,
            false,
        );
        // 模拟全局 config.toml 对同一模型默认禁用思考并遗留旧预算
        runtime.reasoning_effort = Some("low".into());
        runtime.thinking_enabled = Some(false);
        runtime.thinking_type = Some("disabled".into());
        runtime.thinking_budget = Some(16384);

        apply_session_effort_override(&mut runtime, dir.path(), Some(session_id));
        assert_eq!(runtime.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(runtime.thinking_enabled, Some(true));
        assert_eq!(runtime.thinking_type.as_deref(), Some("enabled"));
        assert_eq!(runtime.thinking_budget, None);

        // 会话显式切换为 off 时，需同步禁用 thinking_enabled 并清零预算
        manager
            .update_meta(session_id, |m| {
                m.reasoning_effort = Some("off".into());
                m.thinking_budget = None;
            })
            .unwrap();
        apply_session_effort_override(&mut runtime, dir.path(), Some(session_id));
        assert_eq!(runtime.reasoning_effort.as_deref(), Some("off"));
        assert_eq!(runtime.thinking_enabled, Some(false));
        assert_eq!(runtime.thinking_type.as_deref(), Some("disabled"));
        assert_eq!(runtime.thinking_budget, Some(0));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn live_reasoning_effort_queues_next_round_swap_for_active_chat_runtime() {
        use jeikcode_coding::{
            CodingAgentConfig, CodingProviderFactory, CodingRuntime, CodingRuntimeEvent,
            CodingRuntimeStart, PrepareOptions, ProviderBuildError,
        };
        use jeikcode_kernel::message::Message as KernelMessage;
        use jeikcode_kernel::provider::{ChatOptions, LlmProvider, ReasoningEffort};
        use jeikcode_kernel::stream::{ProviderError, StreamEvent};
        use jeikcode_kernel::tool::{ToolCall, ToolDef};

        struct RuntimeModelSwitchGuard(bool);
        impl RuntimeModelSwitchGuard {
            fn enable() -> Self {
                let prev = crate::api_config::runtime_model_switch_enabled();
                crate::api_config::set_runtime_model_switch(true);
                Self(prev)
            }
        }
        impl Drop for RuntimeModelSwitchGuard {
            fn drop(&mut self) {
                crate::api_config::set_runtime_model_switch(self.0);
            }
        }

        struct GatedEffortRoundOneProvider {
            round1_streaming: Arc<tokio::sync::Notify>,
            round1_release: Arc<tokio::sync::Notify>,
        }

        #[async_trait::async_trait]
        impl LlmProvider for GatedEffortRoundOneProvider {
            fn model_name(&self) -> &str {
                "model-a"
            }

            async fn chat_stream(
                &self,
                _messages: &[KernelMessage],
                _tools: &[ToolDef],
                _options: &ChatOptions,
            ) -> Result<futures::stream::BoxStream<'static, StreamEvent>, ProviderError>
            {
                use futures::StreamExt as _;
                let round1_streaming = Arc::clone(&self.round1_streaming);
                let round1_release = Arc::clone(&self.round1_release);
                let tail = futures::stream::once(async move {
                    round1_streaming.notify_one();
                    round1_release.notified().await;
                    StreamEvent::ToolCall(ToolCall {
                        id: "call-effort-swap-1".into(),
                        name: "glob".into(),
                        arguments: r#"{"pattern":"*.nonexistent"}"#.into(),
                    })
                })
                .chain(futures::stream::iter([StreamEvent::Done {
                    truncated: false,
                }]));
                let stream =
                    futures::stream::once(async { StreamEvent::TextDelta("round1-low".into()) })
                        .chain(tail);
                Ok(Box::pin(stream))
            }
        }

        struct EffortRoundTwoProvider {
            observed_efforts: Arc<std::sync::Mutex<Vec<Option<ReasoningEffort>>>>,
        }

        #[async_trait::async_trait]
        impl LlmProvider for EffortRoundTwoProvider {
            fn model_name(&self) -> &str {
                "model-a"
            }

            async fn chat_stream(
                &self,
                _messages: &[KernelMessage],
                _tools: &[ToolDef],
                options: &ChatOptions,
            ) -> Result<futures::stream::BoxStream<'static, StreamEvent>, ProviderError>
            {
                self.observed_efforts
                    .lock()
                    .unwrap()
                    .push(options.reasoning_effort.clone());
                Ok(Box::pin(futures::stream::iter(vec![
                    StreamEvent::TextDelta("round2-high".into()),
                    StreamEvent::Done { truncated: false },
                ])))
            }
        }

        struct EffortSwapTestFactory {
            round1_streaming: Arc<tokio::sync::Notify>,
            round1_release: Arc<tokio::sync::Notify>,
            observed_efforts: Arc<std::sync::Mutex<Vec<Option<ReasoningEffort>>>>,
        }

        impl CodingProviderFactory for EffortSwapTestFactory {
            fn build(
                &self,
                config: &CodingAgentConfig,
                _session_id: Option<&str>,
            ) -> Result<Arc<dyn LlmProvider>, ProviderBuildError> {
                if config.chat_options.reasoning_effort == Some(ReasoningEffort::High) {
                    Ok(Arc::new(EffortRoundTwoProvider {
                        observed_efforts: Arc::clone(&self.observed_efforts),
                    }))
                } else {
                    Ok(Arc::new(GatedEffortRoundOneProvider {
                        round1_streaming: Arc::clone(&self.round1_streaming),
                        round1_release: Arc::clone(&self.round1_release),
                    }))
                }
            }
        }

        let home = crate::tests::ScopedChatHome::new();
        let state = crate::tests::chat_test_state(&home);
        let _switch_guard = RuntimeModelSwitchGuard::enable();

        let cfg_path = Config::default_path();
        if let Some(parent) = cfg_path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(
            &cfg_path,
            r#"default_provider = "p-test"

[providers.p-test]
type = "openai"
api_key = "test-key"
base_url = "https://example.test/v1"
model = "model-a"
reasoning_effort = "low"
"#,
        )
        .unwrap();

        let round1_streaming = Arc::new(tokio::sync::Notify::new());
        let round1_release = Arc::new(tokio::sync::Notify::new());
        let observed_efforts = Arc::new(std::sync::Mutex::new(Vec::new()));

        let mut agent = CodingAgentConfig::new(
            "test-key",
            "https://example.test/v1",
            "model-a",
            home.path(),
        );
        agent.provider_name = "p-test".into();

        let start = CodingRuntimeStart {
            agent,
            prepare: PrepareOptions {
                request_user_input: true,
                session: jeikcode_coding::SessionMode::Disabled,
                skill_dirs: Some(Vec::new()),
                plugin_skill_dirs: Vec::new(),
                shared_mcp_registry: None,
                mcp: false,
                memory: false,
                web: false,
                review: false,
                rate_limit_source: None,
                ..Default::default()
            },
            provider_factory: Arc::new(EffortSwapTestFactory {
                round1_streaming: Arc::clone(&round1_streaming),
                round1_release: Arc::clone(&round1_release),
                observed_efforts: Arc::clone(&observed_efforts),
            }),
            plugin_hooks: Arc::new(jeikcode_coding::StaticPluginHookSource::default()),
            image_preprocessor: None,
        };

        let mut runtime = CodingRuntime::start(start).await.unwrap();
        let session_id = "chat-effort-hot-swap".to_string();
        let admission = state
            .active_chats
            .admit(Some(&session_id), None)
            .await
            .expect("admit active chat");
        state
            .active_chats
            .install_runtime_handle(&admission.operation_id, runtime.handle.clone())
            .await;

        runtime
            .handle
            .submit(jeikcode_coding::UserInput::from(
                "run tool then swap effort",
            ))
            .await
            .unwrap();

        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            round1_streaming.notified(),
        )
        .await
        .expect("round 1 did not start streaming");

        let response = live_reasoning_effort(
            State(state.clone()),
            Json(LiveReasoningEffortReq {
                provider: Some("p-test".into()),
                session_id: Some(session_id),
                reasoning_effort: Some("high".into()),
                thinking_budget: None,
                clear_thinking_budget: true,
            }),
        )
        .await
        .into_response();
        assert_eq!(response.status().as_u16(), 200);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["ok"], true);
        assert_eq!(json["deferred"], false);
        assert_eq!(json["active_turn"], true);
        assert_eq!(json["queued"], true);

        round1_release.notify_one();

        let mut saw_model_switched = false;
        let mut saw_round2_text = false;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(std::time::Duration::from_secs(2), runtime.events.recv())
                .await
            {
                Ok(Some(seq)) => match seq.event {
                    CodingRuntimeEvent::ModelSwitched {
                        provider, model, ..
                    } => {
                        assert_eq!(provider, "p-test");
                        assert_eq!(model, "model-a");
                        assert!(!saw_round2_text, "ModelSwitched 必须在第二轮正文前到达");
                        saw_model_switched = true;
                    }
                    CodingRuntimeEvent::Agent(jeikcode_kernel::event::AgentEvent::TextDelta(
                        ref t,
                    )) if t == "round2-high" => {
                        saw_round2_text = true;
                    }
                    CodingRuntimeEvent::TurnFinished(_) => break,
                    _ => {}
                },
                _ => break,
            }
        }
        assert!(
            saw_model_switched,
            "仅修改同模型思考等级时也应触发 ModelSwitched 事件"
        );
        assert!(saw_round2_text, "第二轮应切换至 high 思考等级的 provider");
        assert_eq!(
            *observed_efforts.lock().unwrap(),
            vec![Some(ReasoningEffort::High)]
        );
        let _ = runtime.handle.shutdown().await;
    }

    /// 临时请求参数只写会话 sidecar，绝不污染模型配置；指纹必须随有效参数变化。
    #[test]
    fn session_request_params_change_fingerprint_but_not_global_config() {
        use jeikcode_capabilities::session::{SessionManager, SessionRequestOverride};

        let home = crate::tests::ScopedChatHome::new();
        let working_dir = home.path();
        let config: Config = serde_json::from_value(serde_json::json!({
            "default_model": "sel",
            "provider_accounts": { "acct": { "provider": "openai", "base_url": "https://example.test/v1" } },
            "models": {
                "sel": {
                    "account": "acct",
                    "model": "gpt-5",
                    "context_window": 128000,
                    "reasoning_history": "exclude"
                }
            }
        }))
        .unwrap();
        let manager = SessionManager::for_project(working_dir);
        let base = crate::native_live::session_provider_fingerprint(
            &config,
            "sel",
            working_dir,
            Some("sid-params"),
        )
        .unwrap();

        manager
            .update_session_request_params("sid-params", working_dir, |params| {
                params.insert(
                    "sel".into(),
                    SessionRequestOverride {
                        model: "gpt-5".into(),
                        context_window: Some(262_144),
                        reasoning_history: None,
                    },
                );
            })
            .unwrap();

        let with_window = crate::native_live::session_provider_fingerprint(
            &config,
            "sel",
            working_dir,
            Some("sid-params"),
        )
        .unwrap();
        assert_ne!(base, with_window, "临时上下文窗口必须参与指纹");

        // 其他会话不受影响：临时值不是模型默认值。
        let other_session = crate::native_live::session_provider_fingerprint(
            &config,
            "sel",
            working_dir,
            Some("sid-other"),
        )
        .unwrap();
        assert_eq!(base, other_session);

        // 配置对象本身未被修改。
        let resolved = config.resolve_model(Some("sel")).unwrap();
        assert_eq!(resolved.context_window, 128_000);
        assert!(!home.path().join("config.toml").exists());
    }

    /// PATCH/GET 往返：写入临时值后读到的有效参数来自会话，模型配置保持不变。
    #[tokio::test]
    async fn session_request_params_roundtrip_stays_session_scoped() {
        use jeikcode_capabilities::session::SessionManager;

        let home = crate::tests::ScopedChatHome::new();
        std::fs::write(
            home.path().join("config.toml"),
            r#"
default_model = "sel"

[provider_accounts.acct]
provider = "openai"
base_url = "https://example.test/v1"

[models.sel]
account = "acct"
model = "gpt-5"
context_window = 128000
reasoning_history = "exclude"
"#,
        )
        .unwrap();

        let working_dir = home.path().to_path_buf();
        let manager = SessionManager::for_project(&working_dir);
        let sid = "sid-roundtrip";

        manager
            .update_session_request_params(sid, &working_dir, |params| {
                params.insert(
                    "sel".into(),
                    jeikcode_capabilities::session::SessionRequestOverride {
                        model: "gpt-5".into(),
                        context_window: Some(327_680),
                        reasoning_history: Some("include".into()),
                    },
                );
            })
            .unwrap();

        let config = Config::load(&home.path().join("config.toml")).unwrap();
        let request =
            jeikcode_capabilities::session::request_params::resolve_session_request_params(
                &config,
                &working_dir,
                Some(sid),
                "sel",
            )
            .unwrap();
        assert_eq!(request.context_window, 327_680);
        assert_eq!(
            request.context_window_source,
            jeikcode_capabilities::session::SessionRequestSource::Session
        );
        assert_eq!(request.reasoning_history, "include");

        let resolved = config.resolve_model(Some("sel")).unwrap();
        assert_eq!(resolved.context_window, 128_000);
        assert_eq!(resolved.reasoning_history.as_deref(), Some("exclude"));
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn get_session_request_params_skips_invalid_models_and_returns_valid_overrides() {
        use jeikcode_capabilities::session::SessionManager;

        let home = crate::tests::ScopedChatHome::new();
        std::fs::write(
            home.path().join("config.toml"),
            r#"
default_model = "sel"

[provider_accounts.acct]
provider = "openai"
base_url = "https://example.test/v1"

[models.sel]
account = "acct"
model = "gpt-5"
context_window = 128000
reasoning_history = "exclude"

[models.zero_ctx]
account = "acct"
model = "broken-zero"
context_window = 0

[models.dangling]
account = "missing_acct"
model = "broken-acct"
context_window = 128000
"#,
        )
        .unwrap();

        let working_dir = home.path().to_path_buf();
        let manager = SessionManager::for_project(&working_dir);
        let sid = "sid-skip-invalid";

        manager
            .update_session_request_params(sid, &working_dir, |params| {
                params.insert(
                    "sel".into(),
                    jeikcode_capabilities::session::SessionRequestOverride {
                        model: "gpt-5".into(),
                        context_window: Some(1_048_576),
                        reasoning_history: Some("include".into()),
                    },
                );
            })
            .unwrap();

        let resp = get_session_request_params(axum::extract::Query(SessionRequestParamsQuery {
            session_id: sid.to_string(),
            provider: None,
        }))
        .await
        .into_response();

        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["request_params"]["sel"]["context_window"], 1_048_576);
        assert_eq!(
            body["request_params"]["sel"]["context_window_source"],
            "session"
        );
        assert_eq!(
            body["request_params"]["sel"]["reasoning_history"],
            "include"
        );
        assert!(body["request_params"].get("zero_ctx").is_none());
        assert!(body["request_params"].get("dangling").is_none());
    }

    #[tokio::test]
    async fn drive_prepared_chat_turn_cancel_on_idle_runtime_exits_immediately() {
        use jeikcode_coding::runtime::{
            coding_runtime_control_channel, CodingRuntimeControl, RuntimeSnapshotReceipt,
        };
        use jeikcode_coding::{CodingRuntimeEvent, SequencedRuntimeEvent};
        use jeikcode_kernel::message::{Message as KernelMsg, SessionSnapshot};

        let (handle, mut controls) = coding_runtime_control_channel();
        let (raw_tx, raw_rx) = tokio::sync::mpsc::unbounded_channel::<SequencedRuntimeEvent>();
        let (_steer_tx, steer_rx) = tokio::sync::mpsc::unbounded_channel::<ChatSteerSignal>();
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<CodingRuntimeEvent>();

        // 模拟 CodingRuntime 已处于空闲（active_turn == None），CancelWithTerminalCheck 返回 Ok(false)
        let ctrl_task = tokio::spawn(async move {
            let mut seq = 0u64;
            while let Some(ctrl) = controls.recv().await {
                match ctrl {
                    CodingRuntimeControl::CancelWithTerminalCheck { done, .. } => {
                        let _ = done.send(Ok(false));
                    }
                    CodingRuntimeControl::Snapshot { done, .. } => {
                        let _ = done.send(Ok(RuntimeSnapshotReceipt::new(
                            Arc::new(SessionSnapshot::new(vec![KernelMsg::assistant(
                                "final after sleep",
                                vec![],
                            )])),
                            Arc::new(SessionSnapshot::new(vec![])),
                            1,
                        )));
                    }
                    CodingRuntimeControl::Shutdown { .. } => {
                        let _ = raw_tx.send(SequencedRuntimeEvent {
                            generation: 0,
                            sequence: seq,
                            event: CodingRuntimeEvent::RuntimeStopped(
                                jeikcode_coding::RuntimeExit {
                                    reason: jeikcode_coding::RuntimeExitReason::ShutdownRequested,
                                    forced: false,
                                },
                            ),
                        });
                        break;
                    }
                    _ => {}
                }
                seq += 1;
            }
        });

        let conv = Arc::new(Mutex::new(vec![KernelMsg::user("hello")]));
        let cancel = CancellationToken::new();
        let driver_cancel = cancel.clone();
        let driver = tokio::spawn(drive_prepared_chat_turn(
            "sid-idle-cancel".into(),
            conv.clone(),
            vec![],
            handle,
            ChatTurnEventSource::Owned(raw_rx),
            1,
            std::path::PathBuf::from("."),
            std::path::PathBuf::from("."),
            None,
            out_tx,
            driver_cancel,
            Arc::new(tokio::sync::Mutex::new(false)),
            None,
            None,
            ApprovalMode::Build,
            steer_rx,
            "proj".into(),
            "sid-idle-cancel".into(),
            None,
        ));

        // 模拟前端点击停止（cancel.cancel()），即使 CodingRuntime 不会发 TurnFinished，驱动也必须秒退而非挂死 20s+/永久假忙
        cancel.cancel();
        tokio::time::timeout(std::time::Duration::from_secs(2), driver)
            .await
            .expect("cancel on already-idle runtime must terminate immediately instead of hanging active_chats")
            .unwrap();

        let mut saw_cancelled_terminal = false;
        while let Ok(ev) = out_rx.try_recv() {
            if let CodingRuntimeEvent::TurnFinished(jeikcode_coding::TurnCompletion::Completed {
                reason: jeikcode_kernel::event::StopReason::Cancelled,
                ..
            }) = ev
            {
                saw_cancelled_terminal = true;
            }
        }
        assert!(
            saw_cancelled_terminal,
            "idle runtime cancel must emit clean Cancelled TurnFinished so projector closes without error"
        );
        let guard = conv.lock().await;
        assert_eq!(guard.len(), 1);
        assert_eq!(guard[0].text, "final after sleep");
        drop(guard);

        drop(out_rx);
        ctrl_task.abort();
    }

    #[tokio::test]
    async fn drive_prepared_chat_turn_skips_turn_finished_only_on_turn_continuation_pending() {
        use jeikcode_coding::runtime::coding_runtime_control_channel;
        use jeikcode_coding::{
            CodingRuntimeEvent, RuntimeTurnStats, SequencedRuntimeEvent, TurnCompletion,
        };
        use jeikcode_kernel::event::StopReason;
        use jeikcode_kernel::message::{Message as KernelMsg, SessionSnapshot};

        let (handle, _controls) = coding_runtime_control_channel();
        let (raw_tx, raw_rx) = tokio::sync::mpsc::unbounded_channel::<SequencedRuntimeEvent>();
        let (_steer_tx, steer_rx) = tokio::sync::mpsc::unbounded_channel::<ChatSteerSignal>();
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<CodingRuntimeEvent>();

        // 仅当收到 TurnContinuationPending { turn_id: 1 } 时，Turn 1 的 TurnFinished(Stopped) 才跳过并等待 Turn 2；
        // Turn 2 不带 TurnContinuationPending 直接结束，绝不无限挂起。
        raw_tx
            .send(SequencedRuntimeEvent {
                generation: 0,
                sequence: 1,
                event: CodingRuntimeEvent::TurnContinuationPending { turn_id: 1 },
            })
            .unwrap();
        raw_tx
            .send(SequencedRuntimeEvent {
                generation: 0,
                sequence: 2,
                event: CodingRuntimeEvent::TurnFinished(TurnCompletion::Completed {
                    turn_id: 1,
                    reason: StopReason::Stopped,
                    snapshot: Arc::new(SessionSnapshot::new(vec![KernelMsg::assistant(
                        "p1",
                        vec![],
                    )])),
                    stats: RuntimeTurnStats::default(),
                }),
            })
            .unwrap();
        raw_tx
            .send(SequencedRuntimeEvent {
                generation: 0,
                sequence: 3,
                event: CodingRuntimeEvent::TurnFinished(TurnCompletion::Completed {
                    turn_id: 2,
                    reason: StopReason::Stopped,
                    snapshot: Arc::new(SessionSnapshot::new(vec![KernelMsg::assistant(
                        "p2",
                        vec![],
                    )])),
                    stats: RuntimeTurnStats::default(),
                }),
            })
            .unwrap();

        let conv = Arc::new(Mutex::new(vec![]));
        let driver = drive_prepared_chat_turn(
            "sid-cont".into(),
            conv.clone(),
            vec![],
            handle,
            ChatTurnEventSource::Owned(raw_rx),
            1,
            std::path::PathBuf::from("."),
            std::path::PathBuf::from("."),
            None,
            out_tx,
            CancellationToken::new(),
            Arc::new(tokio::sync::Mutex::new(false)),
            None,
            None,
            ApprovalMode::Build,
            steer_rx,
            "proj".into(),
            "sid-cont".into(),
            None,
        );

        tokio::time::timeout(std::time::Duration::from_secs(2), driver)
            .await
            .expect("Turn 2 terminal must settle immediately without TurnContinuationPending");

        let mut finished_ids = Vec::new();
        while let Ok(ev) = out_rx.try_recv() {
            if let CodingRuntimeEvent::TurnFinished(TurnCompletion::Completed { turn_id, .. }) = ev
            {
                finished_ids.push(turn_id);
            }
        }
        assert_eq!(finished_ids, vec![2]);
        assert_eq!(conv.lock().await[0].text, "p2");
    }
}
