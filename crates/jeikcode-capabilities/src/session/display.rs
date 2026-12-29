//! Append-only DISPLAY transcript.
//!
//! The model snapshot is intentionally compacted: old turns are drained into a
//! summary anchor so the provider context stays bounded. The WebUI/TUI, however,
//! must keep showing the full conversation. This module persists one JSONL record
//! per message, **outside** the model context, and never compacts it.
//!
//! Ordering: the file is append-only; a record's identity is `(turn_id, index)`.
//! `turn_id` is the kernel's monotonic turn counter, so a retried terminal can be
//! skipped idempotently. Unlike `snapshot.messages` indices, these never shift
//! when compaction replaces old history with a summary.
//!
//! Images are stored inline (base64) in v1. They are part of the record, so a
//! later compaction cannot remove them. A content-addressed blob store can be
//! layered under the same field without changing the read model.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use jeikcode_kernel::event::{NoticeKind, NoticeSeverity, NoticeStatus, StopReason, SystemNotice};
use jeikcode_kernel::hook::{LifecycleHooks, TurnCtx};
use jeikcode_kernel::message::{CompactReport, CompactTrigger, Conversation, Message, Role};
use serde::{Deserialize, Serialize};

use super::manager::SessionManager;
use super::{SessionResult, SessionStoreError};

pub const DISPLAY_VERSION: u32 = 5;
pub const MAX_DISPLAY_BYTES: usize = 512 * 1024 * 1024;
/// The reader loads the whole log (records + inline images). Keep a bounded
/// read but align it with realistic image-heavy sessions; beyond this the
/// daemon falls back to the snapshot projection and must not retry a backfill
/// that cannot be read back. A future streaming/indexed reader can lift this.
pub const MAX_DISPLAY_READ_BYTES: usize = 256 * 1024 * 1024;
pub const MAX_DISPLAY_LINES: usize = 1_000_000;

/// One image attached to a user display row. `missing` marks a VL-preprocessed
/// submission whose original lives in the daemon's `.images.json` sidecar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayImage {
    pub media_type: String,
    pub data: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// One display message. It mirrors the kernel message fields the UI needs, but is
/// a standalone DTO so it can never be fed back to a provider.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DisplayRecord {
    #[serde(default = "display_version")]
    pub v: u32,
    pub session_id: String,
    pub turn_id: u64,
    /// Position within this turn's conversation slice. `(turn_id, index)` is the
    /// idempotent identity for a retried terminal.
    pub index: u32,
    /// Session-global append order. Unlike `index`, this never resets per turn
    /// and never shifts on migration; it is the v4 log's `seq` cursor.
    #[serde(default)]
    pub seq: u64,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default)]
    pub synthetic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub internal_origin: Option<String>,
    /// 是否属于当前回合内的 mid-turn steer 用户输入（与 `promoted_steer` 或原始 steer 包裹一致）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_steer: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<DisplayToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default)]
    pub is_error: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<DisplayImage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    /// v5 系统通知字段：同 `event_id` 对应同一故障/边界，跨轮次按 `anchor_message_id` 就位。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_part_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_kind: Option<NoticeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<NoticeSeverity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<NoticeStatus>,
    /// 强类型后台系统事件元数据（仅由 `TaskCoordinator` 注入的可视化事件卡携带）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_event: Option<jeikcode_kernel::task_coordinator::SystemEventMeta>,
    /// 只读回合根提问分组外键（独立于 `id`/`turn_id`/`part_id`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_root_message_id: Option<String>,
}

impl Default for DisplayRecord {
    fn default() -> Self {
        Self {
            v: DISPLAY_VERSION,
            session_id: String::new(),
            turn_id: 0,
            index: 0,
            seq: 0,
            role: String::new(),
            id: None,
            content: String::new(),
            reasoning: None,
            synthetic: false,
            internal_origin: None,
            is_steer: false,
            tool_calls: Vec::new(),
            tool_call_id: None,
            is_error: false,
            images: Vec::new(),
            created_at: None,
            elapsed_ms: None,
            event_id: None,
            part_id: None,
            anchor_message_id: None,
            anchor_part_id: None,
            notice_kind: None,
            revision: None,
            severity: None,
            status: None,
            system_event: None,
            turn_root_message_id: None,
        }
    }
}

fn display_version() -> u32 {
    DISPLAY_VERSION
}

impl DisplayRecord {
    pub fn from_system_notice(session_id: &str, turn_id: u64, notice: &SystemNotice) -> Self {
        Self {
            v: DISPLAY_VERSION,
            session_id: session_id.to_string(),
            turn_id,
            index: 0,
            seq: 0,
            role: "assistant".to_string(),
            id: Some(notice.event_id.clone()),
            content: notice.text.clone(),
            internal_origin: Some("turn_diagnostic".to_string()),
            created_at: Some(u64::try_from(super::now_ms()).unwrap_or(0)),
            event_id: Some(notice.event_id.clone()),
            part_id: Some(notice.part_id.clone()),
            anchor_message_id: notice.anchor_message_id.clone(),
            anchor_part_id: notice.anchor_part_id.clone(),
            notice_kind: Some(notice.kind),
            revision: Some(notice.revision),
            severity: Some(notice.severity),
            status: Some(notice.status),
            ..Self::default()
        }
    }

    pub fn from_message(
        session_id: &str,
        working_dir: &std::path::Path,
        turn_id: u64,
        index: u32,
        message: &Message,
    ) -> Self {
        let role = match message.role {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        };
        let mut images: Vec<DisplayImage> = message
            .images
            .iter()
            .map(|image| DisplayImage {
                media_type: image.media_type.clone(),
                data: image.data.clone(),
                missing: false,
            })
            .collect();
        // VL-preprocessed submissions keep a textual vision marker and no image
        // (the original lives in the daemon sidecar). Persist a placeholder so
        // the read path can re-attach the sidecar set in order.
        if message.role == Role::User
            && images.is_empty()
            && (message.text.contains("[图片内容（由") || message.text.contains("[图片识别失败]"))
        {
            images.push(DisplayImage {
                media_type: "image/png".into(),
                data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==".into(),
                missing: true,
            });
        }
        let content = if message.role == Role::User {
            if message.system_event.is_some() {
                message.text.clone()
            } else if let Some(raw) = message.display_text.as_deref() {
                raw.to_string()
            } else {
                super::user_text_for_display(working_dir, &message.text)
            }
        } else {
            message.text.clone()
        };
        Self {
            v: DISPLAY_VERSION,
            session_id: session_id.to_string(),
            turn_id,
            index,
            seq: 0,
            role: role.to_string(),
            id: message.id.clone(),
            content,
            reasoning: message
                .reasoning
                .clone()
                .filter(|reasoning| !reasoning.is_empty()),
            synthetic: message.synthetic,
            internal_origin: message.internal_origin.clone(),
            is_steer: message.is_steer,
            tool_calls: message
                .tool_calls
                .iter()
                .map(|call| DisplayToolCall {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    arguments: call.arguments.clone(),
                })
                .collect(),
            tool_call_id: message.tool_call_id.clone(),
            is_error: message.is_error,
            images,
            created_at: (message.created_at_ms > 0).then_some(message.created_at_ms),
            elapsed_ms: message
                .meta
                .as_ref()
                .map(|meta| meta.elapsed_ms)
                .filter(|elapsed| *elapsed > 0),
            event_id: message
                .notice
                .as_ref()
                .and_then(|notice| notice.event_id.clone()),
            part_id: message
                .notice
                .as_ref()
                .and_then(|notice| notice.part_id.clone()),
            anchor_message_id: message
                .notice
                .as_ref()
                .and_then(|notice| notice.anchor_message_id.clone()),
            anchor_part_id: message
                .notice
                .as_ref()
                .and_then(|notice| notice.anchor_part_id.clone()),
            notice_kind: message.notice.as_ref().map(|notice| notice.kind),
            revision: message.notice.as_ref().and_then(|notice| notice.revision),
            severity: message.notice.as_ref().map(|notice| notice.severity),
            status: message.notice.as_ref().map(|notice| notice.status),
            system_event: message.system_event.clone(),
            turn_root_message_id: message.turn_root_message_id.clone(),
            ..Self::default()
        }
    }
}

/// Cap on the exact turn/prompt id sets. A session with more turns is far beyond
/// any realistic UI; the high-water mark still orders new appends.
const MAX_COMPLETED_TURNS: usize = 8192;
const MAX_FLUSHED_RECORD_IDS: usize = 65_536;
/// 与 `MAX_FLUSHED_RECORD_IDS`、`MAX_COMPLETED_TURNS` 的理论体积上限对齐，避免长会话在元数据落盘时触发 64 KiB 截断导致账本与 meta 撕裂。
const MAX_DISPLAY_META_BYTES: usize = 16 * 1024 * 1024;

/// 预校验并序列化 `.display.meta.json`，确保在追加 `.display.jsonl` 之前就能发现体积超限。
fn serialize_display_meta(meta: &DisplayMeta) -> SessionResult<Vec<u8>> {
    let bytes = serde_json::to_vec_pretty(meta).map_err(|error| SessionStoreError::Corrupt {
        kind: "display meta",
        message: error.to_string(),
    })?;
    super::manager::ensure_size("display meta", bytes.len(), MAX_DISPLAY_META_BYTES)?;
    Ok(bytes)
}

fn read_display_meta_file(path: &std::path::Path) -> SessionResult<Option<DisplayMeta>> {
    crate::session::manager::read_json_optional_bounded::<DisplayMeta>(
        path,
        "display meta",
        MAX_DISPLAY_META_BYTES,
    )
}

/// 将新落盘记录中的 `id` 与用户侧 `admitted_prompt_ids` 同步更新到元数据。
fn record_flushed_rows_in_meta<'a>(
    meta: &mut DisplayMeta,
    records: impl IntoIterator<Item = &'a DisplayRecord>,
    record_admitted_prompts: bool,
) {
    for record in records {
        if let Some(rec_id) = record.id.as_deref() {
            SessionManager::push_bounded_ids(
                &mut meta.flushed_record_ids,
                rec_id,
                MAX_FLUSHED_RECORD_IDS,
            );
        }
        if record_admitted_prompts && record.role.eq_ignore_ascii_case("user") {
            if let Some(rec_id) = record.id.as_deref() {
                SessionManager::push_bounded_ids(
                    &mut meta.admitted_prompt_ids,
                    rec_id,
                    MAX_COMPLETED_TURNS,
                );
            }
        }
    }
}

/// The prompting user row of a turn slice — the durable idempotency identity.
fn display_turn_prompt_id(records: &[DisplayRecord]) -> Option<String> {
    records
        .iter()
        .find(|record| {
            record.role.eq_ignore_ascii_case("user")
                && !record.synthetic
                && record.internal_origin.as_deref() != Some("presentation")
        })
        .or_else(|| {
            records.iter().find(|record| {
                record.role.eq_ignore_ascii_case("user")
                    && record.system_event.is_some()
                    && record.internal_origin.as_deref() != Some("presentation")
            })
        })
        .and_then(|record| record.id.clone())
        .filter(|id| !id.is_empty())
}

/// Prompt identities present in a rewritten/backfilled projection. Presentation
/// rows are display-only and must not suppress a real future prompt.
fn display_completed_prompt_ids(records: &[DisplayRecord]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for record in records {
        if !record.role.eq_ignore_ascii_case("user")
            || (record.synthetic && record.system_event.is_none())
        {
            continue;
        }
        if record.internal_origin.as_deref() == Some("presentation") {
            continue;
        }
        let Some(id) = record.id.as_deref().filter(|id| !id.is_empty()) else {
            continue;
        };
        if !ids.iter().any(|known| known == id) {
            ids.push(id.to_string());
        }
    }
    if ids.len() > MAX_COMPLETED_TURNS {
        let drop = ids.len() - MAX_COMPLETED_TURNS;
        ids.drain(..drop);
    }
    ids
}

fn display_record_ids_for_meta(records: &[DisplayRecord]) -> Vec<String> {
    let mut ids = Vec::new();
    for record in records {
        if let Some(key) = record
            .event_id
            .as_deref()
            .or(record.id.as_deref())
            .filter(|id| !id.is_empty())
        {
            if !ids.iter().any(|known| known == key) {
                ids.push(key.to_string());
            }
        }
    }
    if ids.len() > MAX_FLUSHED_RECORD_IDS {
        let drop = ids.len() - MAX_FLUSHED_RECORD_IDS;
        ids.drain(..drop);
    }
    ids
}

/// Sidecar telling the reader whether the log covers the whole session. A log
/// without meta (crash between append and meta write) is ignored and rebuilt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayMeta {
    #[serde(default = "display_version")]
    pub v: u32,
    /// False while a backfill/new log is being written.
    #[serde(default)]
    pub complete: bool,
    /// Highest kernel turn id covered. Future turns append above this.
    #[serde(default)]
    pub last_turn_id: u64,
    /// Highest session-global display sequence assigned in this log.
    #[serde(default)]
    pub last_seq: u64,
    /// Turn ids already present in this log. Unlike `last_turn_id` (a
    /// high-water mark), this is an exact set: a late terminal for a gap turn
    /// can still be appended after later turns without duplicating a turn.
    #[serde(default)]
    pub completed_turns: Vec<u64>,
    /// Prompt message ids that have a COMPLETED turn appended. Turn ids can be
    /// reused after a rewind, so the prompt id is the durable idempotency key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub completed_prompt_ids: Vec<String>,
    /// Any user row already written early (opening prompt at admission / steer
    /// at fold). This is the row-dedup set; it must not imply turn completion.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub admitted_prompt_ids: Vec<String>,
    /// 回合内检查点已经增量写盘的记录身份集合，与 `completed_prompt_ids` 严格隔离。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flushed_record_ids: Vec<String>,
    /// 增量检查点 `(turn_id, slice)` 幂等键集合。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flushed_slice_keys: Vec<String>,
    /// True when the prefix was reconstructed from the compacted snapshot/JSONL
    /// (images from already-drained turns cannot be recovered).
    #[serde(default)]
    pub backfilled: bool,
    #[serde(default)]
    pub updated_at: u64,
}

impl Default for DisplayMeta {
    fn default() -> Self {
        Self {
            v: DISPLAY_VERSION,
            complete: false,
            last_turn_id: 0,
            last_seq: 0,
            completed_turns: Vec::new(),
            completed_prompt_ids: Vec::new(),
            admitted_prompt_ids: Vec::new(),
            flushed_record_ids: Vec::new(),
            flushed_slice_keys: Vec::new(),
            backfilled: false,
            updated_at: 0,
        }
    }
}

/// One sidecar index entry for segmented v4 reads. `offset` is the byte offset
/// of the record in the display log; `content` is only stored for user rows so
/// the rail can be rebuilt without parsing assistant/tool payloads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayIndexRow {
    pub seq: u64,
    pub offset: u64,
    pub role: String,
    pub turn_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default)]
    pub synthetic: bool,
    #[serde(default)]
    pub has_system_event: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content: String,
}

fn dehydrate_record_images(root: &std::path::Path, record: &mut DisplayRecord) {
    #[cfg(feature = "codeintel")]
    if !record.images.is_empty() {
        let needs = record
            .images
            .iter()
            .any(|img| !img.missing && !img.data.is_empty() && !img.data.starts_with("blob:"));
        let has_blob = record
            .images
            .iter()
            .any(|img| img.data.starts_with("blob:"));
        if needs || has_blob {
            if let Ok(blobs) = super::blob_store::GlobalBlobStore::for_sessions_root(root) {
                if needs {
                    blobs.dehydrate_display_images(&mut record.images);
                }
                if !record.session_id.is_empty() {
                    blobs.record_image_refs_from_display(
                        "session",
                        &record.session_id,
                        &record.images,
                    );
                }
            }
        }
    }
    #[cfg(not(feature = "codeintel"))]
    let _ = (root, record);
}

fn hydrate_record_images(root: &std::path::Path, record: &mut DisplayRecord) {
    #[cfg(feature = "codeintel")]
    if record
        .images
        .iter()
        .any(|img| img.data.starts_with("blob:"))
    {
        if let Ok(blobs) = super::blob_store::GlobalBlobStore::for_sessions_root(root) {
            blobs.hydrate_display_images(&mut record.images);
        }
    }
    #[cfg(not(feature = "codeintel"))]
    let _ = (root, record);
}

fn index_rows_for_bytes(bytes: &[u8]) -> Vec<DisplayIndexRow> {
    let mut offset = 0u64;
    let mut rows = Vec::new();
    for line in bytes.split(|byte| *byte == b'\n') {
        if line.is_empty() {
            // 仍须累加换行符本身占用的 1 字节，避免空行之后全部字节偏移永久漂移。
            offset = offset.saturating_add(1);
            continue;
        }
        let Ok(record) = serde_json::from_slice::<DisplayRecord>(line) else {
            break;
        };
        rows.push(DisplayIndexRow {
            seq: record.seq,
            offset,
            role: record.role.clone(),
            turn_id: record.turn_id,
            id: record.id.clone(),
            synthetic: record.synthetic,
            has_system_event: record.system_event.is_some(),
            content: if record.role.eq_ignore_ascii_case("user") {
                record.content.clone()
            } else {
                String::new()
            },
        });
        offset = offset.saturating_add(line.len() as u64).saturating_add(1);
    }
    rows
}

/// Lifecycle hook that appends every completed turn to `<id>.display.jsonl`.
///
/// `turn_start` snapshots the conversation length AFTER the user message entered
/// history (the kernel pushes it before `run_turn`); the terminal then writes the
/// exact `[start..]` slice, preserving round order, reasoning, tool calls, tool
/// results and images.
#[derive(Clone, Debug)]
struct TurnAnchor {
    id: Option<String>,
    slice_start_id: Option<String>,
    text: String,
    display_text: Option<String>,
    synthetic: bool,
    is_system_event_only: bool,
    turn_root_message_id: Option<String>,
    start_index: usize,
}

#[derive(Clone, Debug)]
struct BufferedNotice {
    notice: SystemNotice,
    dirty: bool,
}

#[derive(Default)]
struct TurnDisplayState {
    anchor: Option<TurnAnchor>,
    notices: Vec<BufferedNotice>,
    next_slice_seq: u32,
    /// 本轮提问或前置切片是否已经安全写入显示账本（如 pre_compaction 或检查点）。
    /// 一旦置 true，即使后续压缩裁剪了 convo 里的 u-1 锚点，终态仍可续写新增回复。
    prompt_flushed_to_ledger: bool,
}

pub struct DisplayHook {
    mgr: std::sync::Arc<SessionManager>,
    session_id: String,
    working_dir: std::path::PathBuf,
    state: Mutex<TurnDisplayState>,
}

impl DisplayHook {
    pub fn new(
        mgr: std::sync::Arc<SessionManager>,
        session_id: impl Into<String>,
        working_dir: impl Into<std::path::PathBuf>,
    ) -> Self {
        Self {
            mgr,
            session_id: session_id.into(),
            working_dir: working_dir.into(),
            state: Mutex::new(TurnDisplayState::default()),
        }
    }

    fn build_slice_records(
        &self,
        convo: &Conversation,
        turn_id: u64,
        anchor: Option<&TurnAnchor>,
        skip_turn_diagnostics: bool,
        prompt_flushed_to_ledger: bool,
    ) -> Option<Vec<DisplayRecord>> {
        // Mid-turn compaction can drain messages BEFORE the recorded start index.
        // Re-anchor on the turn's prompt message (id first, then text) so the
        // display slice still starts at the real user question.
        let anchored = anchor.and_then(|anchor| {
            let start_id = anchor.slice_start_id.as_deref().or(anchor.id.as_deref());
            start_id.and_then(|id| {
                convo
                    .messages
                    .iter()
                    .rposition(|message| message.id.as_deref() == Some(id))
            })
        });
        let start = if let Some(pos) = anchored {
            pos
        } else if prompt_flushed_to_ledger {
            // 如果前置切片已落盘且巨型单轮切分/压缩裁掉了原始 u-1 锚点，
            // 从最后一个压缩锚点之后续写新增回复；避免从下标 0 扫到前置 System 脚手架。
            convo
                .messages
                .iter()
                .rposition(|message| {
                    message.synthetic
                        && (message.text.contains("<!-- jeikcode:anchor")
                            || message.text.contains("Previous Conversation Summary"))
                })
                .map_or(0, |idx| idx + 1)
        } else {
            anchor
                .map(|anchor| anchor.start_index.min(convo.messages.len()))
                .unwrap_or(convo.messages.len())
        };
        if start >= convo.messages.len() || turn_id == 0 {
            return None;
        }
        if anchored.is_none()
            && !prompt_flushed_to_ledger
            && convo.messages[start].role != Role::User
        {
            // Never write a slice that starts mid-assistant/tool without an already
            // flushed prompt: the caller falls back to `write_cancelled_user`.
            return None;
        }
        let records: Vec<DisplayRecord> = convo.messages[start..]
            .iter()
            .filter(|message| {
                !(skip_turn_diagnostics && message.is_display_only())
                    && !(prompt_flushed_to_ledger
                        && ((message.synthetic && message.system_event.is_none())
                            || message.role == Role::System))
                    // Kernel-injected `synthetic_user_with_images` messages carry tool images
                    // solely for the model & inflight recovery; UI filters synthetic rows, and
                    // writing base64 here would duplicate storage and hit MAX_JSONL_LINE_BYTES.
                    && !(message.synthetic && !message.images.is_empty())
            })
            .enumerate()
            .map(|(index, message)| {
                DisplayRecord::from_message(
                    &self.session_id,
                    &self.working_dir,
                    turn_id,
                    u32::try_from(index).unwrap_or(u32::MAX),
                    message,
                )
            })
            .collect();
        Some(records)
    }

    /// Append the conversation slice for one settled turn. Returns `false` when
    /// there is no valid prompt-anchored slice (rolled back / empty / turn_id 0).
    async fn write_slice_async(
        &self,
        convo: &Conversation,
        turn_id: u64,
        anchor: Option<&TurnAnchor>,
        skip_turn_diagnostics: bool,
        prompt_flushed_to_ledger: bool,
    ) -> bool {
        let Some(records) = self.build_slice_records(
            convo,
            turn_id,
            anchor,
            skip_turn_diagnostics,
            prompt_flushed_to_ledger,
        ) else {
            return false;
        };
        let mgr = Arc::clone(&self.mgr);
        let session_id = self.session_id.clone();
        let prompt_id = anchor.and_then(|a| a.id.clone());
        match tokio::task::spawn_blocking(move || {
            mgr.append_display_turn_with_prompt_id(
                &session_id,
                turn_id,
                &records,
                prompt_id.as_deref(),
            )
        })
        .await
        {
            Ok(Ok(())) => true,
            Ok(Err(error)) => {
                eprintln!("[DisplayHook] append display transcript failed: {error}");
                false
            }
            Err(error) => {
                eprintln!("[DisplayHook] append display worker failed: {error}");
                false
            }
        }
    }

    async fn flush_checkpoint_records_async(
        &self,
        convo: &Conversation,
        turn_id: u64,
        slice_key: &str,
    ) {
        if turn_id == 0 {
            return;
        }
        let (anchor, skip_diagnostics, prompt_flushed) = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (
                guard.anchor.clone(),
                !guard.notices.is_empty(),
                guard.prompt_flushed_to_ledger,
            )
        };
        if let Some(records) = self.build_slice_records(
            convo,
            turn_id,
            anchor.as_ref(),
            skip_diagnostics,
            prompt_flushed,
        ) {
            let mgr = Arc::clone(&self.mgr);
            let session_id = self.session_id.clone();
            let slice_key = slice_key.to_string();
            match tokio::task::spawn_blocking(move || {
                mgr.append_display_slice(&session_id, turn_id, &slice_key, &records)
            })
            .await
            {
                Ok(Ok(true)) => {
                    let mut guard = self
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    guard.prompt_flushed_to_ledger = true;
                }
                Ok(Ok(false)) => {}
                Ok(Err(error)) => {
                    eprintln!("[DisplayHook] checkpoint flush slice failed: {error}");
                }
                Err(error) => {
                    eprintln!("[DisplayHook] checkpoint flush worker failed: {error}");
                }
            }
        }
    }

    async fn flush_dirty_notices_async(&self, turn_id: u64, promote_active_to_settled: bool) {
        let pending: Vec<(SystemNotice, DisplayRecord)> = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard
                .notices
                .iter()
                .filter(|item| {
                    item.notice.persist
                        && (item.dirty
                            || (promote_active_to_settled
                                && item.notice.status == NoticeStatus::Active))
                })
                .map(|item| {
                    let mut n = item.notice.clone();
                    if promote_active_to_settled && n.status == NoticeStatus::Active {
                        n.status = NoticeStatus::Settled;
                    }
                    let record = DisplayRecord::from_system_notice(&self.session_id, turn_id, &n);
                    (n, record)
                })
                .collect()
        };
        if pending.is_empty() {
            return;
        }
        let mgr = Arc::clone(&self.mgr);
        let session_id = self.session_id.clone();
        let flushed_pairs = tokio::task::spawn_blocking(move || {
            let mut out = Vec::with_capacity(pending.len());
            for (notice, record) in pending {
                if let Err(error) = mgr.upsert_display_notice_record(&session_id, record) {
                    tracing::warn!(
                        target: "jeikcode_capabilities::session::display",
                        session_id = %session_id,
                        turn_id,
                        error = %error,
                        "flush dirty display notice failed"
                    );
                    eprintln!("[DisplayHook] upsert display notice failed: {error}");
                } else {
                    out.push((notice.event_id, notice.revision, notice.status));
                }
            }
            out
        })
        .await
        .unwrap_or_default();

        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (event_id, revision, status) in flushed_pairs {
            if let Some(entry) = guard
                .notices
                .iter_mut()
                .find(|item| item.notice.event_id == event_id)
            {
                if entry.notice.revision == revision {
                    entry.notice.status = status;
                    entry.dirty = false;
                }
            }
        }
    }

    /// CANCEL = UNDO rolls the model context back to before the prompt. The UI
    /// transcript, however, must keep the user's question — and every steer
    /// that was folded into this turn before the cancel. Otherwise a refresh
    /// (or another browser) makes it look like those questions never existed —
    /// the "ghost question" bug.
    async fn write_cancelled_user_async(
        &self,
        convo: &Conversation,
        turn_id: u64,
        anchor: Option<&TurnAnchor>,
    ) -> bool {
        let Some(anchor) = anchor else { return false };
        // 纯无提问的内部 synthetic continuation 或纯后台唤醒无人工提问时不写入 transcript_archive。
        if anchor.is_system_event_only
            || anchor.synthetic
            || turn_id == 0
            || anchor.text.trim().is_empty()
        {
            return false;
        }
        let anchor_pos = anchor
            .slice_start_id
            .as_deref()
            .or(anchor.id.as_deref())
            .and_then(|id| {
                convo
                    .messages
                    .iter()
                    .rposition(|message| message.id.as_deref() == Some(id))
            });
        let mut records: Vec<DisplayRecord> = Vec::new();
        let mut has_user_question_record = false;
        if let Some(start) = anchor_pos {
            for message in &convo.messages[start..] {
                if message.role != Role::User {
                    continue;
                }
                if message.system_event.is_some() {
                    // Cancel 后 Block 1 系统事件卡仍留在主快照中，原样持久化保证与 snapshot 一致。
                    let record = DisplayRecord::from_message(
                        &self.session_id,
                        &self.working_dir,
                        turn_id,
                        u32::try_from(records.len()).unwrap_or(u32::MAX),
                        message,
                    );
                    records.push(record);
                } else if !message.synthetic {
                    has_user_question_record = true;
                    let mut record = DisplayRecord::from_message(
                        &self.session_id,
                        &self.working_dir,
                        turn_id,
                        u32::try_from(records.len()).unwrap_or(u32::MAX),
                        message,
                    );
                    // 与压缩归档行同一语义：它在模型上下文里不存在，编辑/删除必须禁用。
                    record.internal_origin = Some("transcript_archive".into());
                    records.push(record);
                }
            }
        }
        if !has_user_question_record {
            records.push(DisplayRecord {
                v: DISPLAY_VERSION,
                session_id: self.session_id.clone(),
                turn_id,
                index: u32::try_from(records.len()).unwrap_or(u32::MAX),
                seq: 0,
                role: "user".into(),
                id: anchor.id.clone(),
                content: anchor.display_text.clone().unwrap_or_else(|| {
                    super::user_text_for_display(&self.working_dir, &anchor.text)
                }),
                internal_origin: Some("transcript_archive".into()),
                created_at: Some(u64::try_from(super::now_ms()).unwrap_or(0)),
                turn_root_message_id: anchor.turn_root_message_id.clone(),
                ..DisplayRecord::default()
            });
        }
        let mgr = Arc::clone(&self.mgr);
        let session_id = self.session_id.clone();
        let working_dir = self.working_dir.clone();
        tokio::task::spawn_blocking(move || {
            if records
                .iter()
                .any(|record| record.role.eq_ignore_ascii_case("user"))
            {
                if let Some(partial) = super::partial::load_global(&session_id) {
                    let has_partial = !partial.text.trim().is_empty()
                        || !partial.reasoning.trim().is_empty()
                        || !partial.tool_calls.is_empty();
                    if has_partial {
                        let calls: Vec<jeikcode_kernel::tool::ToolCall> = partial
                            .tool_calls
                            .iter()
                            .filter_map(|call| {
                                Some(jeikcode_kernel::tool::ToolCall {
                                    id: call.id.clone()?,
                                    name: call.name.clone()?,
                                    arguments: call.arguments.clone(),
                                })
                            })
                            .collect();
                        let mut message = Message::assistant(partial.text.clone(), calls);
                        message.reasoning = (!partial.reasoning.trim().is_empty())
                            .then(|| partial.reasoning.clone());
                        message.id = partial.message_id.clone();
                        let mut record = DisplayRecord::from_message(
                            &session_id,
                            &working_dir,
                            turn_id,
                            u32::try_from(records.len()).unwrap_or(u32::MAX),
                            &message,
                        );
                        record.internal_origin = Some("transcript_archive".into());
                        record.created_at = (partial.updated_at > 0).then_some(partial.updated_at);
                        records.push(record);
                    }
                }
            }
            match mgr.append_display_turn(&session_id, turn_id, &records) {
                Ok(()) => true,
                Err(error) => {
                    eprintln!("[DisplayHook] append cancelled turn failed: {error}");
                    false
                }
            }
        })
        .await
        .unwrap_or(false)
    }
}

#[async_trait]
impl LifecycleHooks for DisplayHook {
    async fn turn_start(&self, convo: &mut Conversation) {
        let len = convo.messages.len();
        let leading_system_event_start_id = |end_exclusive: usize| -> Option<String> {
            convo.messages[..end_exclusive]
                .iter()
                .rev()
                .take_while(|m| m.role == Role::User && m.system_event.is_some())
                .last()
                .and_then(|m| m.id.clone())
        };
        let anchor = match convo.messages.last() {
            Some(last) if last.role == Role::User && !last.synthetic => {
                // 若前面紧邻可见 Block 1（可能包含多个按类别拆组的系统事件卡），将切片起点锁在首个 Block 1。
                let slice_start_id = leading_system_event_start_id(len.saturating_sub(1))
                    .or_else(|| last.id.clone());
                Some(TurnAnchor {
                    id: last.id.clone(),
                    slice_start_id,
                    text: last.text.clone(),
                    display_text: last.display_text.clone(),
                    synthetic: false,
                    is_system_event_only: false,
                    turn_root_message_id: last.turn_root_message_id.clone(),
                    start_index: len,
                })
            }
            Some(last) if last.role == Role::User && last.system_event.is_some() => {
                // 纯 `<system-event>` 后台唤醒回合（单卡或批量多卡）：将切片起点锁在首个前置事件卡。
                let slice_start_id = leading_system_event_start_id(len).or_else(|| last.id.clone());
                Some(TurnAnchor {
                    id: last.id.clone(),
                    slice_start_id,
                    text: last.text.clone(),
                    display_text: None,
                    synthetic: last.synthetic,
                    is_system_event_only: true,
                    turn_root_message_id: last.turn_root_message_id.clone(),
                    start_index: len,
                })
            }
            _ => {
                let message = convo
                    .messages
                    .iter()
                    .rev()
                    .find(|message| message.role == Role::User && !message.synthetic)
                    .or_else(|| convo.messages.last());
                message.map(|message| TurnAnchor {
                    id: message.id.clone(),
                    slice_start_id: message.id.clone(),
                    text: message.text.clone(),
                    display_text: message.display_text.clone(),
                    synthetic: message.synthetic,
                    is_system_event_only: false,
                    turn_root_message_id: message.turn_root_message_id.clone(),
                    start_index: len,
                })
            }
        };
        *self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = TurnDisplayState {
            anchor,
            notices: Vec::new(),
            next_slice_seq: 0,
            prompt_flushed_to_ledger: false,
        };
    }

    async fn on_turn_checkpoint(&self, convo: &Conversation, ctx: &TurnCtx) {
        let slice_key = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.next_slice_seq = guard.next_slice_seq.saturating_add(1);
            format!("t{}:c{}", ctx.turn_id, guard.next_slice_seq)
        };
        self.flush_checkpoint_records_async(convo, ctx.turn_id, &slice_key)
            .await;
        self.flush_dirty_notices_async(ctx.turn_id, false).await;
    }

    async fn on_system_notice(&self, notice: &SystemNotice, convo: &Conversation, ctx: &TurnCtx) {
        let (should_flush_slice, flush_notice_key) = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut accepted = true;
            if let Some(existing) = guard
                .notices
                .iter_mut()
                .find(|item| item.notice.event_id == notice.event_id)
            {
                if (existing.notice.status == NoticeStatus::Settled
                    && notice.status != NoticeStatus::Settled)
                    || notice.revision < existing.notice.revision
                {
                    accepted = false;
                } else {
                    existing.notice = notice.clone();
                    existing.dirty = true;
                }
            } else {
                guard.notices.push(BufferedNotice {
                    notice: notice.clone(),
                    dirty: true,
                });
            }
            if !accepted || !notice.persist {
                (false, None)
            } else if notice.revision == 1 || notice.status == NoticeStatus::Settled {
                guard.next_slice_seq = guard.next_slice_seq.saturating_add(1);
                (
                    true,
                    Some(format!("t{}:n{}", ctx.turn_id, guard.next_slice_seq)),
                )
            } else {
                (false, None)
            }
        };
        if should_flush_slice {
            if let Some(slice_key) = flush_notice_key {
                self.flush_checkpoint_records_async(convo, ctx.turn_id, &slice_key)
                    .await;
            }
            self.flush_dirty_notices_async(ctx.turn_id, false).await;
        }
    }

    async fn pre_compaction(
        &self,
        convo: &Conversation,
        _trigger: &CompactTrigger,
        ctx: Option<&TurnCtx>,
    ) {
        let Some(turn_id) = ctx.map(|c| c.turn_id).filter(|&id| id > 0) else {
            return;
        };
        let slice_key = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.next_slice_seq = guard.next_slice_seq.saturating_add(1);
            format!("t{}:precompact:{}", turn_id, guard.next_slice_seq)
        };
        self.flush_checkpoint_records_async(convo, turn_id, &slice_key)
            .await;
        self.flush_dirty_notices_async(turn_id, false).await;
    }

    async fn post_compaction(
        &self,
        _report: &CompactReport,
        notice: &SystemNotice,
        _metrics: Option<&jeikcode_kernel::message::CompactionMetrics>,
        ctx: Option<&TurnCtx>,
    ) {
        let turn_id = ctx.map(|c| c.turn_id).unwrap_or(0);
        let record = DisplayRecord::from_system_notice(&self.session_id, turn_id, notice);
        let mgr = Arc::clone(&self.mgr);
        let session_id = self.session_id.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let started = std::time::Instant::now();
            if let Err(error) = mgr.upsert_display_notice_record(&session_id, record) {
                tracing::warn!(
                    target: "jeikcode_capabilities::session::display",
                    session_id = %session_id,
                    turn_id,
                    error = %error,
                    "post_compaction display notice failed"
                );
                eprintln!("[DisplayHook] post_compaction notice failed: {error}");
            } else {
                tracing::info!(
                    target: "jeikcode_capabilities::session::display",
                    session_id = %session_id,
                    turn_id,
                    lifecycle = "post_compaction_notice_done",
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "post_compaction display notice settled"
                );
            }
        })
        .await;
    }

    async fn turn_complete(&self, convo: &Conversation, reason: &StopReason, ctx: &TurnCtx) {
        // A rejected prompt never became a turn: nothing to show.
        if matches!(reason, StopReason::PromptRejected) {
            let _ = std::mem::take(
                &mut *self
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            );
            return;
        }
        let state = std::mem::take(
            &mut *self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        let skip_diagnostics = !state.notices.is_empty();
        if matches!(reason, StopReason::Cancelled) {
            let prompt_rolled_back = !state.prompt_flushed_to_ledger
                && state.anchor.as_ref().is_some_and(|a| {
                    !a.is_system_event_only
                        && a.id.as_deref().is_some_and(|id| {
                            !convo.messages.iter().any(|m| m.id.as_deref() == Some(id))
                        })
                });
            let wrote = if prompt_rolled_back {
                false
            } else {
                self.write_slice_async(
                    convo,
                    ctx.turn_id,
                    state.anchor.as_ref(),
                    skip_diagnostics,
                    state.prompt_flushed_to_ledger,
                )
                .await
            };
            if !wrote {
                let _ = self
                    .write_cancelled_user_async(convo, ctx.turn_id, state.anchor.as_ref())
                    .await;
            }
        } else {
            self.write_slice_async(
                convo,
                ctx.turn_id,
                state.anchor.as_ref(),
                skip_diagnostics,
                state.prompt_flushed_to_ledger,
            )
            .await;
        }
        // 收口并刷入本轮全部未落盘/仍处于活跃态的通知，保证终态之后不留 active 卡。
        let pending_notices: Vec<DisplayRecord> = state
            .notices
            .into_iter()
            .filter_map(|item| {
                if !item.notice.persist {
                    return None;
                }
                let mut notice = item.notice;
                let need_write = item.dirty || notice.status == NoticeStatus::Active;
                if !need_write {
                    return None;
                }
                if notice.status == NoticeStatus::Active {
                    notice.status = NoticeStatus::Settled;
                    notice.revision = notice.revision.saturating_add(1);
                }
                Some(DisplayRecord::from_system_notice(
                    &self.session_id,
                    ctx.turn_id,
                    &notice,
                ))
            })
            .collect();
        if !pending_notices.is_empty() {
            let mgr = Arc::clone(&self.mgr);
            let session_id = self.session_id.clone();
            let turn_id = ctx.turn_id;
            let _ = tokio::task::spawn_blocking(move || {
                for record in pending_notices {
                    if let Err(error) = mgr.upsert_display_notice_record(&session_id, record) {
                        tracing::warn!(
                            target: "jeikcode_capabilities::session::display",
                            session_id = %session_id,
                            turn_id,
                            error = %error,
                            "final flush display notice failed"
                        );
                        eprintln!("[DisplayHook] final flush notice failed: {error}");
                    }
                }
            })
            .await;
        }
    }
}

/// 分叉复制 `.display.jsonl` 时的截断方式。
pub enum DisplayForkCut<'a> {
    /// 按显式消息 ID 与是否包含目标本身确定性裁切（支持压缩前与压缩后任意消息分叉）。
    ByMessageId { target_id: &'a str, inclusive: bool },
    /// 按目标快照与源快照对比裁切（用于侧栏分叉等无显式 `target_message_id` 的路径）。
    BySnapshot {
        source_snapshot: &'a jeikcode_kernel::message::SessionSnapshot,
    },
}

impl SessionManager {
    /// Append-only UI transcript (never compacted). Sibling of the snapshot.
    pub fn display_path(&self, id: &str) -> SessionResult<std::path::PathBuf> {
        self.path_for(id, "display.jsonl")
    }

    /// Completeness/coverage sidecar for [`display_path`](Self::display_path).
    pub fn display_meta_path(&self, id: &str) -> SessionResult<std::path::PathBuf> {
        self.path_for(id, "display.meta.json")
    }

    /// Byte-offset/seq index for segmented v4 tail reads.
    pub fn display_index_path(&self, id: &str) -> SessionResult<std::path::PathBuf> {
        self.path_for(id, "display.idx.jsonl")
    }

    fn remove_display_index(&self, id: &str) {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
                let _ = store.delete_session_doc(id, "display_index");
            }
            return;
        }
        if let Ok(path) = self.display_index_path(id) {
            let _ = std::fs::remove_file(path);
        }
    }

    fn write_display_index(&self, id: &str, rows: &[DisplayIndexRow]) -> SessionResult<()> {
        let path = self.display_index_path(id)?;
        let mut bytes = Vec::with_capacity(rows.len() * 128);
        for row in rows {
            serde_json::to_writer(&mut bytes, row).map_err(|error| SessionStoreError::Corrupt {
                kind: "display index record",
                message: error.to_string(),
            })?;
            bytes.push(b'\n');
        }
        self.write_bytes_atomic(&path, &bytes, "display index", MAX_DISPLAY_BYTES)
    }

    pub fn read_display_meta(&self, id: &str) -> SessionResult<Option<DisplayMeta>> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _bucket)) =
            super::sqlite_engine::sqlite_context_for_bucket(self.root())
        {
            let store =
                super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir).map_err(|e| {
                    super::manager::SessionStoreError::Io {
                        path: data_dir.clone(),
                        source: e,
                    }
                })?;
            let Some(bytes) = store.load_session_doc(id, "display_meta").map_err(|e| {
                super::manager::SessionStoreError::Io {
                    path: data_dir,
                    source: e,
                }
            })?
            else {
                return Ok(None);
            };
            super::manager::ensure_size("display meta", bytes.len(), MAX_DISPLAY_META_BYTES)?;
            let meta = serde_json::from_slice::<DisplayMeta>(&bytes).map_err(|error| {
                SessionStoreError::Corrupt {
                    kind: "display meta",
                    message: error.to_string(),
                }
            })?;
            return Ok(Some(meta));
        }
        read_display_meta_file(&self.display_meta_path(id)?)
    }

    pub fn read_display_index(
        &self,
        id: &str,
    ) -> SessionResult<Option<(DisplayMeta, Vec<DisplayIndexRow>)>> {
        let Some(meta) = self.read_display_meta(id)? else {
            return Ok(None);
        };
        if !meta.complete || meta.v != DISPLAY_VERSION {
            return Ok(None);
        }
        let path = self.display_index_path(id)?;
        let Ok(bytes) = self.read_bytes_bounded(&path, "display index", MAX_DISPLAY_READ_BYTES)
        else {
            return Ok(None);
        };
        let mut rows = Vec::new();
        let lines: Vec<&[u8]> = bytes.split(|byte| *byte == b'\n').collect();
        for (index, line) in lines.iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            match serde_json::from_slice::<DisplayIndexRow>(line) {
                Ok(row) => rows.push(row),
                Err(_) if index + 1 == lines.len() => break,
                Err(_) => return Ok(None),
            }
        }
        if rows.last().map(|row| row.seq).unwrap_or(0) != meta.last_seq {
            return Ok(None);
        }
        let mut prev_offset: Option<u64> = None;
        if rows.iter().any(|row| {
            let valid = prev_offset.map_or(true, |prev| row.offset > prev);
            prev_offset = Some(row.offset);
            !valid
        }) {
            return Ok(None);
        }
        Ok(Some((meta, rows)))
    }

    /// Return the meta + a complete offset index, lazily upgrading v4 if needed and
    /// rebuilding the index once from the log when absent/stale.
    pub fn ensure_display_index(
        &self,
        id: &str,
    ) -> SessionResult<Option<(DisplayMeta, Vec<DisplayIndexRow>)>> {
        if let Some((meta, rows)) = self.read_display_index(id)? {
            return Ok(Some((meta, rows)));
        }
        let _ = self.with_display_lock(id, || self.ensure_v5_display_unlocked(id));
        if let Some((meta, rows)) = self.read_display_index(id)? {
            return Ok(Some((meta, rows)));
        }
        let Some(meta) = self.read_complete_display_meta(id)? else {
            return Ok(None);
        };
        // Compute byte offsets against the raw dehydrated `display_log` bytes (never hydrated
        // inline base64) while enforcing the exact validation contract of `parse_display_records_bytes`.
        let path = self.display_path(id)?;
        let raw_bytes = match self.read_bytes_bounded(&path, "display log", MAX_DISPLAY_READ_BYTES)
        {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut rows = if raw_bytes.is_empty() {
            Vec::new()
        } else {
            Vec::with_capacity((raw_bytes.len() / 1024).clamp(16, 4096))
        };
        let mut last_seq = 0u64;
        let mut offset = 0u64;
        let mut lines = raw_bytes.split(|byte| *byte == b'\n').peekable();
        while let Some(line) = lines.next() {
            let is_last = lines.peek().is_none();
            if !line.is_empty() {
                if rows.len() >= MAX_DISPLAY_LINES {
                    return Err(SessionStoreError::TooLarge {
                        kind: "display lines",
                        limit: MAX_DISPLAY_LINES,
                        actual: rows.len() + 1,
                    });
                }
                match serde_json::from_slice::<DisplayRecord>(line) {
                    Ok(record) if matches!(record.v, 2 | 3 | 4 | DISPLAY_VERSION) => {
                        if matches!(record.v, 4 | DISPLAY_VERSION) {
                            if record.seq == 0 || record.seq <= last_seq {
                                return Ok(None);
                            }
                            last_seq = record.seq;
                        }
                        rows.push(DisplayIndexRow {
                            seq: record.seq,
                            offset,
                            role: record.role.clone(),
                            turn_id: record.turn_id,
                            id: record.id.clone(),
                            synthetic: record.synthetic,
                            has_system_event: record.system_event.is_some(),
                            content: if record.role.eq_ignore_ascii_case("user") {
                                record.content
                            } else {
                                String::new()
                            },
                        });
                    }
                    Ok(_) => return Ok(None),
                    Err(_) if is_last => break,
                    Err(error) => {
                        return Err(SessionStoreError::Corrupt {
                            kind: "display record",
                            message: error.to_string(),
                        });
                    }
                }
            }
            offset = offset.saturating_add(line.len() as u64).saturating_add(1);
        }
        if matches!(meta.v, 4 | DISPLAY_VERSION) && meta.last_seq != last_seq {
            return Ok(None);
        }
        if self.write_display_index(id, &rows).is_err() {
            return Ok(None);
        }
        Ok(Some((meta, rows)))
    }

    /// Append one completed turn. A log is only created for a brand-new session
    /// (turn 1). For an existing session without a log, the daemon backfills on
    /// the next idle read; writing only the new turn would create a partial log.
    pub(crate) fn append_display_turn(
        &self,
        id: &str,
        turn_id: u64,
        records: &[DisplayRecord],
    ) -> SessionResult<()> {
        self.append_display_turn_with_prompt_id(id, turn_id, records, None)
    }

    pub(crate) fn append_display_turn_with_prompt_id(
        &self,
        id: &str,
        turn_id: u64,
        records: &[DisplayRecord],
        prompt_id_override: Option<&str>,
    ) -> SessionResult<()> {
        self.with_display_lock(id, || {
            self.append_display_turn_unlocked(id, turn_id, records, prompt_id_override)
        })
    }

    fn push_bounded_ids(target: &mut Vec<String>, id: &str, cap: usize) {
        if id.is_empty() || target.iter().any(|known| known == id) {
            return;
        }
        target.push(id.to_string());
        if target.len() > cap {
            let drop = target.len() - cap;
            target.drain(..drop);
        }
    }

    /// 懒升级：将完整落盘的 v4 日志原地归一化升级为 v5（不丢失历史消息与图片），
    /// 并把未带锚点的旧通知挂到所属 turn 末尾。
    fn ensure_v5_display_unlocked(&self, id: &str) -> SessionResult<()> {
        let Some(meta) = self.read_display_meta(id)? else {
            return Ok(());
        };
        if !meta.complete || !matches!(meta.v, 2 | 3 | 4) {
            return Ok(());
        }
        let Some((_, mut records)) = self.read_display_raw(id)? else {
            return Ok(());
        };
        let completed_turns = if meta.completed_turns.is_empty() && meta.v < 4 {
            let mut turns: Vec<u64> = records
                .iter()
                .filter(|record| record.turn_id != 0 && record.turn_id <= meta.last_turn_id)
                .map(|record| record.turn_id)
                .collect();
            turns.sort_unstable();
            turns.dedup();
            turns
        } else {
            meta.completed_turns.clone()
        };
        if meta.v < 4 {
            for record in &mut records {
                normalize_v4_record(record);
            }
            records = normalize_v4_unanchored_notices(records);
        }
        self.rewrite_display_rows_with_slices_unlocked(
            id,
            &records,
            meta.last_turn_id,
            &completed_turns,
            meta.backfilled,
            &meta.flushed_slice_keys,
            if meta.v >= 4 && !meta.completed_prompt_ids.is_empty() {
                Some((&meta.completed_prompt_ids, &meta.admitted_prompt_ids))
            } else {
                None
            },
            None,
        )
    }

    /// 回合内 `(turn_id, slice_key)` 增量落盘：与终态 `completed_prompt_ids` 严格分离，
    /// 保证每轮/工具批检查点及压缩前能提前落盘，同时绝不会屏蔽后续轮次或 `turn_complete`。
    pub fn append_display_slice(
        &self,
        id: &str,
        turn_id: u64,
        slice_key: &str,
        records: &[DisplayRecord],
    ) -> SessionResult<bool> {
        if records.is_empty() || turn_id == 0 || slice_key.trim().is_empty() {
            return Ok(false);
        }
        self.with_display_lock(id, || {
            self.ensure_v5_display_unlocked(id)?;
            let mut meta = match self.read_display_meta(id)? {
                Some(meta) => meta,
                None => {
                    if turn_id != 1 {
                        return Ok(false);
                    }
                    DisplayMeta {
                        complete: true,
                        ..DisplayMeta::default()
                    }
                }
            };
            if meta.v != DISPLAY_VERSION || !meta.complete {
                return Ok(false);
            }
            if meta.flushed_slice_keys.iter().any(|k| k == slice_key) {
                return Ok(true);
            }
            let prompt_id = display_turn_prompt_id(records);
            if prompt_id
                .as_deref()
                .is_some_and(|pid| meta.completed_prompt_ids.iter().any(|known| known == pid))
            {
                return Ok(true);
            }
            let append_records: Vec<&DisplayRecord> = records
                .iter()
                .filter(|record| {
                    record.id.as_deref().map_or(true, |rec_id| {
                        !meta.admitted_prompt_ids.iter().any(|known| known == rec_id)
                            && !meta
                                .completed_prompt_ids
                                .iter()
                                .any(|known| known == rec_id)
                            && !meta.flushed_record_ids.iter().any(|known| known == rec_id)
                    })
                })
                .collect();
            let mut next_seq = meta.last_seq;
            let mut log_bytes = Vec::new();
            if !append_records.is_empty() {
                log_bytes.reserve(append_records.len() * 512);
                for record in &append_records {
                    next_seq = next_seq.saturating_add(1);
                    let mut rec = (*record).clone();
                    rec.v = DISPLAY_VERSION;
                    rec.seq = next_seq;
                    dehydrate_record_images(self.root(), &mut rec);
                    serde_json::to_writer(&mut log_bytes, &rec).map_err(|error| {
                        SessionStoreError::Corrupt {
                            kind: "display record",
                            message: error.to_string(),
                        }
                    })?;
                    log_bytes.push(b'\n');
                }
                record_flushed_rows_in_meta(&mut meta, append_records.iter().copied(), true);
            }
            Self::push_bounded_ids(&mut meta.flushed_slice_keys, slice_key, MAX_COMPLETED_TURNS);
            meta.last_turn_id = meta.last_turn_id.max(turn_id);
            meta.last_seq = next_seq;
            meta.updated_at = u64::try_from(super::now_ms()).unwrap_or(0);
            // 先校验并序列化 metadata，防止追加日志后再因 meta 超限失败造成 last_seq 撕裂。
            let meta_bytes = serialize_display_meta(&meta)?;
            if !log_bytes.is_empty() {
                let path = self.display_path(id)?;
                self.append_jsonl_line_at(id, &path, "display transcript", &log_bytes)?;
            }
            self.write_display_meta_bytes(id, &meta_bytes)?;
            self.remove_display_index(id);
            Ok(true)
        })
    }

    fn append_display_turn_unlocked(
        &self,
        id: &str,
        turn_id: u64,
        records: &[DisplayRecord],
        prompt_id_override: Option<&str>,
    ) -> SessionResult<()> {
        if records.is_empty() {
            return Ok(());
        }
        self.ensure_v5_display_unlocked(id)?;
        let mut meta = match self.read_display_meta(id)? {
            Some(meta) => meta,
            None => {
                if turn_id != 1 {
                    return Ok(());
                }
                // First turn of a brand-new session: this append WILL make the
                // log complete. Do not trip the incomplete-log guard below.
                DisplayMeta {
                    complete: true,
                    ..DisplayMeta::default()
                }
            }
        };
        // Never append to a log written by a different projection. The next
        // read returns None and the daemon backfills it in the current schema.
        if meta.v != DISPLAY_VERSION {
            return Ok(());
        }
        // Idempotent terminal: a turn already present must not be written twice.
        // Identity is the PROMPT message id, not the turn id: a rewind may reuse
        // a turn id, and the old turn-id set would silently drop the NEW turn.
        // A legacy meta without prompt ids keeps the old turn-id guard until the
        // next idle read rebuilds it.
        let prompt_id = display_turn_prompt_id(records).or_else(|| {
            prompt_id_override
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
        let prompt_completed = prompt_id.as_deref().is_some_and(|prompt_id| {
            meta.completed_prompt_ids
                .iter()
                .any(|known| known == prompt_id)
        });
        // `completed_prompt_ids` is the SETTLED-turn idempotency key. Admission
        // and incremental checkpoints write to `admitted_prompt_ids` /
        // `flushed_record_ids`, never marking the turn complete early.
        if prompt_completed {
            return Ok(());
        }
        if meta.completed_prompt_ids.is_empty()
            && meta.admitted_prompt_ids.is_empty()
            && meta.flushed_record_ids.is_empty()
        {
            // Truly legacy meta (no prompt identity at all): the turn-id
            // high-water mark is all we have.
            if meta.completed_turns.contains(&turn_id)
                || (meta.completed_turns.is_empty() && meta.last_turn_id >= turn_id)
            {
                return Ok(());
            }
        } else if prompt_id.is_none() && meta.completed_turns.contains(&turn_id) {
            // Identity-less turn (legacy row): the turn id is all we have.
            return Ok(());
        }
        if !meta.complete {
            // A crashed backfill / first-turn write is incomplete. Let the reader
            // rebuild instead of appending to a partial log.
            return Ok(());
        }
        let append_records: Vec<&DisplayRecord> = records
            .iter()
            .filter(|record| {
                // 跳过入口预写和回合内检查点已经落盘的记录，避免终态重复写。
                record.id.as_deref().map_or(true, |rec_id| {
                    !meta.admitted_prompt_ids.iter().any(|known| known == rec_id)
                        && !meta
                            .completed_prompt_ids
                            .iter()
                            .any(|known| known == rec_id)
                        && !meta.flushed_record_ids.iter().any(|known| known == rec_id)
                })
            })
            .collect();
        let mut next_seq = meta.last_seq;
        let mut log_bytes = Vec::new();
        if !append_records.is_empty() {
            log_bytes.reserve(append_records.len() * 512);
            for record in &append_records {
                next_seq = next_seq.saturating_add(1);
                let mut record = (*record).clone();
                record.v = DISPLAY_VERSION;
                record.seq = next_seq;
                dehydrate_record_images(self.root(), &mut record);
                serde_json::to_writer(&mut log_bytes, &record).map_err(|error| {
                    SessionStoreError::Corrupt {
                        kind: "display record",
                        message: error.to_string(),
                    }
                })?;
                log_bytes.push(b'\n');
            }
            record_flushed_rows_in_meta(&mut meta, append_records.iter().copied(), false);
        }
        meta.last_turn_id = meta.last_turn_id.max(turn_id);
        meta.last_seq = next_seq;
        if !meta.completed_turns.contains(&turn_id) {
            meta.completed_turns.push(turn_id);
        }
        // 回合终态收口后，清理该 turn 的瞬态切片去重键，避免长会话元数据持续膨胀。
        let settled_slice_prefix = format!("t{turn_id}:");
        meta.flushed_slice_keys
            .retain(|key| !key.starts_with(&settled_slice_prefix));
        for record in records {
            if !record.role.eq_ignore_ascii_case("user") {
                continue;
            }
            let Some(id) = record.id.as_deref() else {
                continue;
            };
            Self::push_bounded_ids(&mut meta.admitted_prompt_ids, id, MAX_COMPLETED_TURNS);
        }
        if let Some(prompt_id) = prompt_id {
            Self::push_bounded_ids(
                &mut meta.completed_prompt_ids,
                &prompt_id,
                MAX_COMPLETED_TURNS,
            );
        }
        // Keep the exact sets bounded. A session with >8192 turns is far beyond
        // any realistic UI; the high-water mark still orders new appends.
        if meta.completed_turns.len() > MAX_COMPLETED_TURNS {
            let drop = meta.completed_turns.len() - MAX_COMPLETED_TURNS;
            meta.completed_turns.drain(..drop);
        }
        meta.updated_at = u64::try_from(super::now_ms()).unwrap_or(0);
        let meta_bytes = serialize_display_meta(&meta)?;
        if !log_bytes.is_empty() {
            let path = self.display_path(id)?;
            self.append_jsonl_line_at(id, &path, "display transcript", &log_bytes)?;
        }
        self.write_display_meta_bytes(id, &meta_bytes)?;
        // The append changed last_seq; the old index is stale. The next tail read
        // rebuilds it once from the (now complete) log.
        if !append_records.is_empty() {
            self.remove_display_index(id);
        }
        Ok(())
    }

    /// Replace the log with a complete snapshot-derived projection. Used for the
    /// first read of an old session (and after an explicit mutation).
    pub fn write_display_backfill(
        &self,
        id: &str,
        records: &[DisplayRecord],
        last_turn_id: u64,
    ) -> SessionResult<()> {
        self.rewrite_display_rows(id, records, last_turn_id, &[], true)
    }

    /// 检查会话是否已在主元数据或原生转录中落盘过历史轮次，避免丢失 `.display.meta.json` 时误新建半截 `complete: true` 账本吃掉早期轮次。
    fn has_prior_persisted_turns(&self, id: &str) -> bool {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            if let Ok(meta) = self.read_meta(id) {
                if meta.turn_count > 0 || !meta.turn_stats.is_empty() {
                    return true;
                }
            }
            if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
                if store
                    .stat_session_doc(id, "transcript")
                    .ok()
                    .flatten()
                    .is_some_and(|(len, _)| len > 0)
                {
                    return true;
                }
            }
            return false;
        }
        if let Ok(meta_path) = self.meta_path(id) {
            if let Ok(bytes) = std::fs::read(&meta_path) {
                if let Ok(meta) = serde_json::from_slice::<super::SessionMeta>(&bytes) {
                    if meta.turn_count > 0 || !meta.turn_stats.is_empty() {
                        return true;
                    }
                }
            }
        }
        if let Ok(jsonl_path) = self.jsonl_path(id) {
            if std::fs::metadata(&jsonl_path).is_ok_and(|m| m.len() > 0) {
                return true;
            }
        }
        false
    }

    /// Append an admitted user prompt directly to `display.jsonl` upon acceptance.
    /// This establishes the physical user record on disk BEFORE any model generation,
    /// ensuring that the prompt is already in the display transcript with an authoritative
    /// monotonic `seq` at the true beginning of the turn.
    pub fn append_display_user(
        &self,
        id: &str,
        prompt_id: &str,
        content: &str,
        images: &[DisplayImage],
        created_at: Option<u64>,
    ) -> SessionResult<Option<DisplayRecord>> {
        self.with_display_lock(id, || {
            self.ensure_v5_display_unlocked(id)?;
            let mut meta = match self.read_display_meta(id)? {
                Some(meta) => meta,
                None => {
                    if self.has_prior_persisted_turns(id) {
                        return Ok(None);
                    }
                    DisplayMeta {
                        complete: true,
                        ..DisplayMeta::default()
                    }
                }
            };
            if meta.v != DISPLAY_VERSION || !meta.complete {
                return Ok(None);
            }
            if meta.admitted_prompt_ids.iter().any(|k| k == prompt_id)
                || meta.completed_prompt_ids.iter().any(|k| k == prompt_id)
            {
                return Ok(None);
            }
            let next_seq = meta.last_seq.saturating_add(1);
            let next_turn_id = meta.last_turn_id.saturating_add(1);
            let mut record = DisplayRecord {
                v: DISPLAY_VERSION,
                session_id: id.to_string(),
                turn_id: next_turn_id,
                index: 0,
                seq: next_seq,
                role: "user".to_string(),
                id: Some(prompt_id.to_string()),
                content: content.to_string(),
                images: images.to_vec(),
                created_at,
                ..DisplayRecord::default()
            };
            dehydrate_record_images(self.root(), &mut record);
            let mut bytes = Vec::with_capacity(512);
            serde_json::to_writer(&mut bytes, &record).map_err(|error| {
                SessionStoreError::Corrupt {
                    kind: "display user record",
                    message: error.to_string(),
                }
            })?;
            bytes.push(b'\n');
            meta.last_turn_id = next_turn_id;
            meta.last_seq = next_seq;
            Self::push_bounded_ids(
                &mut meta.admitted_prompt_ids,
                prompt_id,
                MAX_COMPLETED_TURNS,
            );
            Self::push_bounded_ids(
                &mut meta.flushed_record_ids,
                prompt_id,
                MAX_FLUSHED_RECORD_IDS,
            );
            meta.updated_at = u64::try_from(super::now_ms()).unwrap_or(0);
            let meta_bytes = serialize_display_meta(&meta)?;
            let path = self.display_path(id)?;
            self.append_jsonl_line_at(id, &path, "display transcript", &bytes)?;
            self.write_display_meta_bytes(id, &meta_bytes)?;
            self.remove_display_index(id);
            Ok(Some(record))
        })
    }

    fn read_last_non_diagnostic_anchor_id(&self, id: &str) -> Option<String> {
        use std::io::{Read, Seek, SeekFrom};
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir).ok()?;
            let (len, _) = store.stat_session_doc(id, "display_log").ok()??;
            if len == 0 {
                return None;
            }
            // 与旧文件分支一致，按 64 KiB → 512 KiB → 4 MiB → 全量逐步扩大尾部窗口，
            // 避免每回合仅为读取最后一条锚点而全量解码整个 display_log。
            let mut window: u64 = 64 * 1024;
            loop {
                let start = len.saturating_sub(window);
                let buf = store
                    .load_session_doc_from_offset(id, "display_log", start)
                    .ok()??;
                let decoded = String::from_utf8_lossy(&buf);
                let mut lines: Vec<&str> = decoded.lines().collect();
                if start > 0 && !lines.is_empty() {
                    lines.remove(0);
                }
                for line in lines.iter().rev() {
                    let Ok(record) = serde_json::from_str::<DisplayRecord>(line) else {
                        continue;
                    };
                    if record.synthetic
                        || record.internal_origin.as_deref() == Some("turn_diagnostic")
                        || record.internal_origin.as_deref() == Some("verify_cadence")
                    {
                        continue;
                    }
                    if record.role.eq_ignore_ascii_case("user")
                        || record.role.eq_ignore_ascii_case("assistant")
                    {
                        return record.id;
                    }
                }
                if start == 0 {
                    return None;
                }
                window = (window.saturating_mul(8)).min(len);
            }
        }
        let path = self.display_path(id).ok()?;
        let mut file = std::fs::File::open(&path).ok()?;
        let len = file.metadata().ok()?.len();
        if len == 0 {
            return None;
        }
        // 逐步扩大尾部扫描窗口（64 KiB → 512 KiB → 4 MiB → 全量），避免单条大工具输出超过 64 KiB 时误退化为全表重写。
        let mut window: u64 = 64 * 1024;
        loop {
            let start = len.saturating_sub(window);
            file.seek(SeekFrom::Start(start)).ok()?;
            let to_read = usize::try_from(len.saturating_sub(start)).ok()?;
            let mut buf = Vec::with_capacity(to_read);
            file.by_ref()
                .take(to_read as u64)
                .read_to_end(&mut buf)
                .ok()?;
            let decoded = String::from_utf8_lossy(&buf);
            let mut lines: Vec<&str> = decoded.lines().collect();
            if start > 0 && !lines.is_empty() {
                lines.remove(0);
            }
            for line in lines.iter().rev() {
                let Ok(record) = serde_json::from_str::<DisplayRecord>(line) else {
                    continue;
                };
                if record.synthetic
                    || record.internal_origin.as_deref() == Some("turn_diagnostic")
                    || record.internal_origin.as_deref() == Some("verify_cadence")
                {
                    continue;
                }
                if record.role.eq_ignore_ascii_case("user")
                    || record.role.eq_ignore_ascii_case("assistant")
                {
                    return record.id;
                }
            }
            if start == 0 {
                return None;
            }
            window = (window.saturating_mul(8)).min(len);
        }
    }

    fn notice_insertion_index(records: &[DisplayRecord], notice: &DisplayRecord) -> usize {
        if let Some(anchor_id) = notice.anchor_message_id.as_deref() {
            if let Some(anchor_pos) = records
                .iter()
                .rposition(|record| record.id.as_deref() == Some(anchor_id))
            {
                let mut idx = anchor_pos + 1;
                while idx < records.len() {
                    let row = &records[idx];
                    if row.role.eq_ignore_ascii_case("tool") {
                        idx += 1;
                        continue;
                    }
                    if row.internal_origin.as_deref() == Some("turn_diagnostic")
                        && row.anchor_message_id.as_deref() == Some(anchor_id)
                    {
                        idx += 1;
                        continue;
                    }
                    break;
                }
                return idx;
            }
        }
        records.len()
    }

    /// 唯一账本写入/原地更新入口（v5）：同 `event_id` 按 `revision` 幂等覆盖并遵守
    /// `settled` 不降级约束；新事件若因果锚点在日志末尾则 O(1) 追加，否则按锚点插槽落位。
    pub fn upsert_display_notice_record(
        &self,
        id: &str,
        mut notice: DisplayRecord,
    ) -> SessionResult<Option<DisplayRecord>> {
        let trimmed = notice.content.trim().to_string();
        if trimmed.is_empty() {
            return Ok(None);
        }
        notice.content = trimmed;
        notice.v = DISPLAY_VERSION;
        notice.role = "assistant".to_string();
        notice.internal_origin = Some("turn_diagnostic".to_string());

        self.with_display_lock(id, || {
            self.ensure_v5_display_unlocked(id)?;
            let mut meta = match self.read_display_meta(id)? {
                Some(meta) => meta,
                // 若 `.display.meta.json` 尚未建立且磁盘上无既有轮次（例如全新会话首张通知），
                // 按完备初始元数据落盘；若已有历史轮次却丢失了展示元数据，必须拒绝新建半截账本以免吃掉早期历史。
                None => {
                    if self.has_prior_persisted_turns(id) {
                        return Ok(None);
                    }
                    DisplayMeta {
                        complete: true,
                        ..DisplayMeta::default()
                    }
                }
            };
            if meta.v != DISPLAY_VERSION || !meta.complete {
                tracing::warn!(
                    target: "jeikcode_capabilities::session::display",
                    session_id = id,
                    turn_id = notice.turn_id,
                    meta_version = meta.v,
                    complete = meta.complete,
                    event_id = notice.event_id.as_deref().unwrap_or(""),
                    "skipping display notice upsert because display meta is incomplete or mismatched"
                );
                return Ok(None);
            }
            if notice.turn_id == 0 {
                notice.turn_id = meta.last_turn_id;
            }
            let event_key = notice
                .event_id
                .clone()
                .or_else(|| notice.id.clone())
                .unwrap_or_else(|| format!("notice-{}", uuid::Uuid::new_v4()));
            notice.id = Some(event_key.clone());
            notice.event_id = Some(event_key.clone());
            if notice.part_id.is_none() {
                notice.part_id = Some(format!("{event_key}:1:notice"));
            }
            if notice.created_at.is_none() {
                notice.created_at = Some(u64::try_from(super::now_ms()).unwrap_or(0));
            }
            if notice.status.is_none() {
                notice.status = Some(NoticeStatus::Settled);
            }
            if notice.revision.is_none() {
                notice.revision = Some(1);
            }

            let maybe_existing = meta.flushed_record_ids.iter().any(|k| k == &event_key);
            if maybe_existing {
                crate::session::perf_trace::record_op("read_display_caller:notice_update", Some(id), 0, 0.0);
                // Rewrite path never needs inline base64 image payloads hydrated.
                if let Some((_read_meta, mut records)) = self.read_display_raw(id)? {
                    if let Some(pos) = records.iter().rposition(|row| {
                        row.event_id.as_deref() == Some(&event_key)
                            || row.id.as_deref() == Some(&event_key)
                    }) {
                        let existing = &records[pos];
                        let existing_settled = existing.status == Some(NoticeStatus::Settled);
                        let incoming_settled = notice.status == Some(NoticeStatus::Settled);
                        if (existing_settled && !incoming_settled)
                            || (existing.revision.unwrap_or(0) > notice.revision.unwrap_or(0))
                        {
                            return Ok(Some(existing.clone()));
                        }
                        if existing.content == notice.content
                            && existing.status == notice.status
                            && existing.severity == notice.severity
                            && existing.notice_kind == notice.notice_kind
                        {
                            return Ok(Some(existing.clone()));
                        }
                        let mut updated = notice.clone();
                        updated.seq = existing.seq;
                        updated.created_at = existing.created_at.or(notice.created_at);
                        if updated.anchor_message_id.is_none() {
                            updated.anchor_message_id = existing.anchor_message_id.clone();
                        }
                        if updated.anchor_part_id.is_none() {
                            updated.anchor_part_id = existing.anchor_part_id.clone();
                        }
                        records[pos] = updated;
                        let updated_out = records[pos].clone();
                        self.rewrite_display_rows_with_slices_unlocked(
                            id,
                            &records,
                            meta.last_turn_id,
                            &meta.completed_turns,
                            meta.backfilled,
                            &meta.flushed_slice_keys,
                            Some((&meta.completed_prompt_ids, &meta.admitted_prompt_ids)),
                            Some((pos, false)),
                        )?;
                        return Ok(Some(updated_out));
                    }
                }
            }

            let upsert_started = std::time::Instant::now();
            let last_display_anchor = notice
                .anchor_message_id
                .as_deref()
                .and_then(|_| self.read_last_non_diagnostic_anchor_id(id));
            let can_fast_append = notice.anchor_message_id.as_deref().is_none_or(|anchor| {
                last_display_anchor.as_deref() == Some(anchor)
            });
            if !can_fast_append {
                crate::session::perf_trace::record_op("read_display_caller:notice_insert", Some(id), 0, 0.0);
                // Rewrite path never needs inline base64 image payloads hydrated.
                let read_started = std::time::Instant::now();
                if let Some((_, mut records)) = self.read_display_raw(id)? {
                    let read_ms = read_started.elapsed().as_millis() as u64;
                    // 按 anchor_message_id 找到因果插槽，保持历史顺序与直播一致。
                    if let Some(pos) = records.iter().rposition(|row| {
                        row.event_id.as_deref() == Some(&event_key)
                            || row.id.as_deref() == Some(&event_key)
                    }) {
                        return Ok(Some(records[pos].clone()));
                    }
                    let insert_at = Self::notice_insertion_index(&records, &notice);
                    let total_records = records.len();
                    if insert_at < total_records {
                        records.insert(insert_at, notice);
                        let inserted_out = records[insert_at].clone();
                        let rewrite_started = std::time::Instant::now();
                        self.rewrite_display_rows_with_slices_unlocked(
                            id,
                            &records,
                            meta.last_turn_id,
                            &meta.completed_turns,
                            meta.backfilled,
                            &meta.flushed_slice_keys,
                            Some((&meta.completed_prompt_ids, &meta.admitted_prompt_ids)),
                            Some((insert_at, true)),
                        )?;
                        let rewrite_ms = rewrite_started.elapsed().as_millis() as u64;
                        tracing::info!(
                            target: "jeikcode_capabilities::session::display",
                            session_id = id,
                            event_id = %event_key,
                            lifecycle = "notice_insert_rewrote",
                            fast_append_hit = false,
                            notice_anchor = inserted_out.anchor_message_id.as_deref().unwrap_or(""),
                            last_display_anchor = last_display_anchor.as_deref().unwrap_or(""),
                            insert_at,
                            total_records,
                            read_ms,
                            rewrite_ms,
                            upsert_ms = upsert_started.elapsed().as_millis() as u64,
                            "display notice missed fast append and rewrote display log"
                        );
                        return Ok(Some(inserted_out));
                    }
                    // 未在既有记录中找到因果锚点时直接回退到末尾追加，避免整表重写数十 MB。
                    tracing::info!(
                        target: "jeikcode_capabilities::session::display",
                        session_id = id,
                        event_id = %event_key,
                        lifecycle = "notice_insert_tail_fallback",
                        fast_append_hit = false,
                        notice_anchor = notice.anchor_message_id.as_deref().unwrap_or(""),
                        last_display_anchor = last_display_anchor.as_deref().unwrap_or(""),
                        total_records,
                        read_ms,
                        "display notice anchor missing; falling back to fast tail append"
                    );
                }
            }

            let next_seq = meta.last_seq.saturating_add(1);
            notice.seq = next_seq;
            let mut bytes = Vec::with_capacity(256);
            serde_json::to_writer(&mut bytes, &notice).map_err(|error| {
                SessionStoreError::Corrupt {
                    kind: "display notice record",
                    message: error.to_string(),
                }
            })?;
            bytes.push(b'\n');
            meta.last_seq = next_seq;
            Self::push_bounded_ids(
                &mut meta.flushed_record_ids,
                &event_key,
                MAX_FLUSHED_RECORD_IDS,
            );
            meta.updated_at = u64::try_from(super::now_ms()).unwrap_or(0);
            let meta_bytes = serialize_display_meta(&meta)?;
            let path = self.display_path(id)?;
            self.append_jsonl_line_at(id, &path, "display transcript", &bytes)?;
            self.write_display_meta_bytes(id, &meta_bytes)?;
            self.remove_display_index(id);
            Ok(Some(notice))
        })
    }

    /// 兼容接口：将纯文本通知转化为结构化 v5 显示通知并走唯一 upsert 入口。
    pub fn append_display_notice(
        &self,
        id: &str,
        content: impl Into<String>,
        notice_id: Option<String>,
    ) -> SessionResult<Option<DisplayRecord>> {
        let text = content.into();
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let (notice_kind, severity) = infer_legacy_notice_meta(&trimmed, notice_id.as_deref());
        let event_key = notice_id.unwrap_or_else(|| format!("notice-{}", uuid::Uuid::new_v4()));
        self.upsert_display_notice_record(
            id,
            DisplayRecord {
                v: DISPLAY_VERSION,
                session_id: id.to_string(),
                role: "assistant".to_string(),
                id: Some(event_key.clone()),
                content: trimmed,
                internal_origin: Some("turn_diagnostic".to_string()),
                created_at: Some(u64::try_from(super::now_ms()).unwrap_or(0)),
                event_id: Some(event_key.clone()),
                part_id: Some(format!("{event_key}:1:notice")),
                notice_kind: Some(notice_kind),
                revision: Some(1),
                severity: Some(severity),
                status: Some(NoticeStatus::Settled),
                ..DisplayRecord::default()
            },
        )
    }

    /// Rewrite the log in place (explicit mutation). `backfilled=false` keeps
    /// the exact `completed_turns` contract, so a normal read can trust the
    /// trimmed log without falling back to the snapshot.
    pub(crate) fn display_has_presentation_request(
        &self,
        id: &str,
        anchor_turn_id: u64,
        request_id: &str,
    ) -> bool {
        let Some((meta, records)) = self.read_display(id).ok().flatten() else {
            return false;
        };
        if !matches!(meta.v, 2 | 3 | 4 | DISPLAY_VERSION) {
            return false;
        }
        let prefix = format!("presentation-{anchor_turn_id}-{request_id}-");
        records.iter().any(|record| {
            record.internal_origin.as_deref() == Some("presentation")
                && record
                    .id
                    .as_deref()
                    .is_some_and(|id| id.starts_with(&prefix))
        })
    }

    /// Insert display-only rows at an anchor turn under the display lock. The
    /// read + splice + rewrite is one critical section so a concurrent
    /// turn-complete append cannot be overwritten by a stale read.
    pub(crate) fn insert_presentation_rows(
        &self,
        id: &str,
        anchor_turn_id: u64,
        rows: &[(String, String)],
        request_id: Option<&str>,
    ) -> SessionResult<bool> {
        if rows.is_empty() {
            return Ok(true);
        }
        self.with_display_lock(id, || {
            self.ensure_v5_display_unlocked(id)?;
            let Some((meta, mut records)) = self.read_display(id)? else {
                return Ok(false);
            };
            if meta.v != DISPLAY_VERSION {
                // v3 is migration input; never delete it here.
                return Ok(false);
            }
            if let Some(request_id) = request_id {
                let prefix = format!("presentation-{anchor_turn_id}-{request_id}-");
                if records.iter().any(|record| {
                    record.internal_origin.as_deref() == Some("presentation")
                        && record
                            .id
                            .as_deref()
                            .is_some_and(|id| id.starts_with(&prefix))
                }) {
                    return Ok(true);
                }
            }
            let insert_at = if anchor_turn_id == 0 {
                Some(0usize)
            } else {
                records
                    .iter()
                    .rposition(|record| record.turn_id == anchor_turn_id)
                    .map(|position| position + 1)
            };
            let Some(insert_at) = insert_at else {
                // The log cannot address the anchor. Drop it under the same
                // display lock so a concurrent turn-complete append cannot land
                // between this decision and invalidation.
                self.invalidate_display_unlocked(id)?;
                return Ok(false);
            };
            let next_index = records
                .iter()
                .filter(|record| record.turn_id == anchor_turn_id)
                .map(|record| record.index)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            let id_epoch = meta.last_seq.saturating_add(1);
            let new_rows: Vec<DisplayRecord> = rows
                .iter()
                .enumerate()
                .map(|(index, (role, content))| DisplayRecord {
                    v: DISPLAY_VERSION,
                    session_id: id.to_string(),
                    turn_id: anchor_turn_id,
                    index: next_index.saturating_add(u32::try_from(index).unwrap_or(u32::MAX)),
                    seq: 0,
                    role: role.clone(),
                    id: Some(match request_id {
                        Some(request_id) => {
                            format!("presentation-{anchor_turn_id}-{request_id}-{index}")
                        }
                        None => format!("presentation-{anchor_turn_id}-{id_epoch}-{index}"),
                    }),
                    content: content.clone(),
                    internal_origin: Some("presentation".into()),
                    ..DisplayRecord::default()
                })
                .collect();
            records.splice(insert_at..insert_at, new_rows);
            self.rewrite_display_rows_with_slices_unlocked(
                id,
                &records,
                meta.last_turn_id,
                &meta.completed_turns,
                meta.backfilled,
                &meta.flushed_slice_keys,
                Some((&meta.completed_prompt_ids, &meta.admitted_prompt_ids)),
                None,
            )?;
            Ok(true)
        })
    }

    pub fn rewrite_display_rows(
        &self,
        id: &str,
        records: &[DisplayRecord],
        last_turn_id: u64,
        completed_turns: &[u64],
        backfilled: bool,
    ) -> SessionResult<()> {
        self.with_display_lock(id, || {
            self.rewrite_display_rows_unlocked(
                id,
                records,
                last_turn_id,
                completed_turns,
                backfilled,
            )
        })
    }

    fn rewrite_display_rows_unlocked(
        &self,
        id: &str,
        records: &[DisplayRecord],
        last_turn_id: u64,
        completed_turns: &[u64],
        backfilled: bool,
    ) -> SessionResult<()> {
        self.rewrite_display_rows_with_slices_unlocked(
            id,
            records,
            last_turn_id,
            completed_turns,
            backfilled,
            &[],
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn rewrite_display_rows_with_slices_unlocked(
        &self,
        id: &str,
        records: &[DisplayRecord],
        last_turn_id: u64,
        completed_turns: &[u64],
        backfilled: bool,
        flushed_slice_keys: &[String],
        preserved_prompt_ids: Option<(&[String], &[String])>,
        timeline_delta_op: Option<(usize, bool)>,
    ) -> SessionResult<()> {
        if records.len() > 200 {
            super::perf_trace::record_phase_mem("disp_rewrite_start");
        }
        #[cfg(feature = "codeintel")]
        const TAIL_SPLICE_MAX_RECORDS: usize = 64;
        #[cfg(feature = "codeintel")]
        let tail_splice_plan: Option<(u64, Vec<DisplayIndexRow>)> = timeline_delta_op
            .filter(|&(target_idx, _)| {
                target_idx > 0
                    && records.len().saturating_sub(target_idx) <= TAIL_SPLICE_MAX_RECORDS
                    && records.get(target_idx).is_some_and(|r| r.id.is_some())
            })
            .and_then(|(target_idx, is_insert)| {
                let expected_old_len = if is_insert {
                    records.len().checked_sub(1)?
                } else {
                    records.len()
                };
                let (old_meta, old_index) = self.read_display_index(id).ok().flatten()?;
                if !old_meta.complete
                    || old_meta.v != DISPLAY_VERSION
                    || old_index.len() != expected_old_len
                    || target_idx >= old_index.len()
                {
                    return None;
                }
                for (i, row) in old_index[..target_idx].iter().enumerate() {
                    if row.seq != (i + 1) as u64 {
                        return None;
                    }
                }
                let splice_offset = old_index[target_idx].offset;
                if splice_offset == 0 || old_index[target_idx - 1].offset >= splice_offset {
                    return None;
                }
                Some((splice_offset, old_index[..target_idx].to_vec()))
            });
        // Drop the old index first: a crash between the log rewrite and the new
        // index must never leave a same-length stale index that still passes the
        // `last_seq` check.
        self.remove_display_index(id);
        let surviving_user_ids = display_completed_prompt_ids(records);
        let (completed_prompt_ids, admitted_prompt_ids) =
            if let Some((prev_completed, prev_admitted)) = preserved_prompt_ids {
                // 通知插槽/展示行原地重写时，只能按仍存活的用户消息 ID 对原有完成集合做交集裁剪，
                // 绝不能把刚刚入队仍在执行的 `admitted` 用户提问提前晋升成 `completed`，
                // 否则本轮 `append_display_slice` 与 `append_display_turn` 会将其助手回复静默丢弃。
                let surviving_set: std::collections::HashSet<&str> =
                    surviving_user_ids.iter().map(String::as_str).collect();
                let mut completed: Vec<String> = Vec::new();
                for pid in prev_completed {
                    if surviving_set.contains(pid.as_str()) {
                        Self::push_bounded_ids(&mut completed, pid, MAX_COMPLETED_TURNS);
                    }
                }
                let mut admitted: Vec<String> = Vec::new();
                for pid in prev_admitted {
                    if surviving_set.contains(pid.as_str()) {
                        Self::push_bounded_ids(&mut admitted, pid, MAX_COMPLETED_TURNS);
                    }
                }
                for pid in &surviving_user_ids {
                    Self::push_bounded_ids(&mut admitted, pid, MAX_COMPLETED_TURNS);
                }
                (completed, admitted)
            } else {
                (surviving_user_ids.clone(), surviving_user_ids)
            };
        let flushed_record_ids = display_record_ids_for_meta(records);
        let mut incomplete = DisplayMeta {
            complete: false,
            last_turn_id: 0,
            last_seq: 0,
            completed_turns: completed_turns.to_vec(),
            completed_prompt_ids,
            admitted_prompt_ids,
            flushed_record_ids,
            flushed_slice_keys: flushed_slice_keys.to_vec(),
            backfilled,
            updated_at: u64::try_from(super::now_ms()).unwrap_or(0),
            ..DisplayMeta::default()
        };
        self.write_display_meta(id, &incomplete)?;
        let path = self.display_path(id)?;
        #[cfg(feature = "codeintel")]
        let timeline_delta = timeline_delta_op
            .filter(|&(idx, _)| records.get(idx).is_some_and(|record| record.id.is_some()));
        #[cfg(feature = "codeintel")]
        if let (Some((splice_offset, mut prefix_index)), Some((target_idx, is_insert))) =
            (tail_splice_plan, timeline_delta)
        {
            let mut tail_bytes = Vec::with_capacity((records.len() - target_idx) * 512);
            let timeline_cap = if is_insert {
                records.len() - target_idx
            } else {
                1
            };
            let mut timeline_rows = Vec::with_capacity(timeline_cap);
            let mut next_seq = target_idx as u64;
            for (rel_idx, record) in records[target_idx..].iter().enumerate() {
                next_seq = next_seq.saturating_add(1);
                let mut record = record.clone();
                record.v = DISPLAY_VERSION;
                record.seq = next_seq;
                dehydrate_record_images(self.root(), &mut record);
                let offset = splice_offset.saturating_add(tail_bytes.len() as u64);
                serde_json::to_writer(&mut tail_bytes, &record).map_err(|error| {
                    SessionStoreError::Corrupt {
                        kind: "display record",
                        message: error.to_string(),
                    }
                })?;
                tail_bytes.push(b'\n');
                prefix_index.push(DisplayIndexRow {
                    seq: record.seq,
                    offset,
                    role: record.role.clone(),
                    turn_id: record.turn_id,
                    id: record.id.clone(),
                    synthetic: record.synthetic,
                    has_system_event: record.system_event.is_some(),
                    content: if record.role.eq_ignore_ascii_case("user") {
                        record.content.clone()
                    } else {
                        String::new()
                    },
                });
                // 插入通知时必须把后续记录一并送入 delta 索引，好让 SQLite `timeline_items.seq`
                // 识别锚点并把已落盘的尾部用户消息顺移到通知之后，保持搜索表与 `display_log` 同序。
                if (rel_idx == 0 || is_insert) && record.id.is_some() {
                    timeline_rows.push(super::sqlite_repo::TimelineIndexRow::from_display_record(
                        &record,
                    ));
                }
            }
            if self.splice_display_log_tail_with_timeline_rows(
                &path,
                splice_offset,
                &tail_bytes,
                MAX_DISPLAY_BYTES,
                timeline_rows,
            )? {
                if self.write_display_index(id, &prefix_index).is_err() {
                    self.remove_display_index(id);
                }
                incomplete.complete = true;
                incomplete.last_turn_id = last_turn_id;
                incomplete.last_seq = next_seq;
                incomplete.updated_at = u64::try_from(super::now_ms()).unwrap_or(0);
                return self.write_display_meta(id, &incomplete);
            }
        }
        let mut bytes = Vec::with_capacity(records.len() * 512);
        let mut index_rows = Vec::with_capacity(records.len());
        #[cfg(feature = "codeintel")]
        let timeline_replace_all = timeline_delta.is_none();
        #[cfg(feature = "codeintel")]
        let timeline_cap = match timeline_delta {
            None => records.len(),
            Some((idx, true)) => records.len().saturating_sub(idx),
            Some((_, false)) => 1,
        };
        #[cfg(feature = "codeintel")]
        let mut timeline_rows = Vec::with_capacity(timeline_cap);
        let mut next_seq = 0u64;
        for (record_idx, record) in records.iter().enumerate() {
            next_seq = next_seq.saturating_add(1);
            let mut record = record.clone();
            record.v = DISPLAY_VERSION;
            record.seq = next_seq;
            dehydrate_record_images(self.root(), &mut record);
            let offset = bytes.len() as u64;
            serde_json::to_writer(&mut bytes, &record).map_err(|error| {
                SessionStoreError::Corrupt {
                    kind: "display record",
                    message: error.to_string(),
                }
            })?;
            bytes.push(b'\n');
            index_rows.push(DisplayIndexRow {
                seq: record.seq,
                offset,
                role: record.role.clone(),
                turn_id: record.turn_id,
                id: record.id.clone(),
                synthetic: record.synthetic,
                has_system_event: record.system_event.is_some(),
                content: if record.role.eq_ignore_ascii_case("user") {
                    record.content.clone()
                } else {
                    String::new()
                },
            });
            #[cfg(feature = "codeintel")]
            let include_timeline = match timeline_delta {
                None => true,
                Some((idx, true)) => record_idx >= idx && record.id.is_some(),
                Some((idx, false)) => record_idx == idx,
            };
            #[cfg(feature = "codeintel")]
            if include_timeline {
                timeline_rows.push(super::sqlite_repo::TimelineIndexRow::from_display_record(
                    &record,
                ));
            }
        }
        self.write_display_log_with_timeline_rows(
            &path,
            &bytes,
            MAX_DISPLAY_BYTES,
            #[cfg(feature = "codeintel")]
            timeline_rows,
            #[cfg(feature = "codeintel")]
            timeline_replace_all,
        )?;
        if self.write_display_index(id, &index_rows).is_err() {
            self.remove_display_index(id);
        }
        incomplete.complete = true;
        incomplete.last_turn_id = last_turn_id;
        incomplete.last_seq = next_seq;
        incomplete.updated_at = u64::try_from(super::now_ms()).unwrap_or(0);
        self.write_display_meta(id, &incomplete)
    }

    fn write_display_meta_bytes(&self, id: &str, bytes: &[u8]) -> SessionResult<()> {
        let path = self.display_meta_path(id)?;
        self.write_bytes_atomic(&path, bytes, "display meta", MAX_DISPLAY_META_BYTES)
    }

    fn write_display_meta(&self, id: &str, meta: &DisplayMeta) -> SessionResult<()> {
        let bytes = serialize_display_meta(meta)?;
        self.write_display_meta_bytes(id, &bytes)
    }

    /// 读取并校验已完整落盘的展示元信息；未完成或版本不兼容时返回 `None`。
    pub fn read_complete_display_meta(&self, id: &str) -> SessionResult<Option<DisplayMeta>> {
        let Some(meta) = self.read_display_meta(id)? else {
            return Ok(None);
        };
        // An old/future display projection must be rebuilt from the canonical
        // state rather than interpreted with the current coordinate system. v3/v4
        // remain readable for migration/lazy-upgrade.
        if !meta.complete || !matches!(meta.v, 2 | 3 | 4 | DISPLAY_VERSION) {
            return Ok(None);
        }
        Ok(Some(meta))
    }

    /// 从原始 `.display.jsonl` 字节切片解析展示记录，并校验版本、`seq` 单调性与末尾残行容错。
    pub fn parse_display_records_bytes(
        meta: &DisplayMeta,
        bytes: &[u8],
    ) -> SessionResult<Option<Vec<DisplayRecord>>> {
        if !meta.complete || !matches!(meta.v, 2 | 3 | 4 | DISPLAY_VERSION) {
            return Ok(None);
        }
        let mut records = if bytes.is_empty() {
            Vec::new()
        } else {
            Vec::with_capacity((bytes.len() / 1024).clamp(16, 4096))
        };
        let mut last_seq = 0u64;
        let mut lines = bytes.split(|byte| *byte == b'\n').peekable();
        while let Some(line) = lines.next() {
            let is_last = lines.peek().is_none();
            if line.is_empty() {
                continue;
            }
            if records.len() >= MAX_DISPLAY_LINES {
                return Err(SessionStoreError::TooLarge {
                    kind: "display lines",
                    limit: MAX_DISPLAY_LINES,
                    actual: records.len() + 1,
                });
            }
            match serde_json::from_slice::<DisplayRecord>(line) {
                Ok(mut record) if matches!(record.v, 2 | 3 | 4 | DISPLAY_VERSION) => {
                    if matches!(record.v, 4 | DISPLAY_VERSION) {
                        // v4/v5 seq is the ordering contract: strictly increasing and
                        // mirrored by meta.last_seq.
                        if record.seq == 0 || record.seq <= last_seq {
                            return Ok(None);
                        }
                        last_seq = record.seq;
                    }
                    if record.v == 4 {
                        normalize_v4_record(&mut record);
                    }
                    records.push(record);
                }
                // A record from another schema cannot be mixed with current
                // coordinates; fall back to the snapshot projection.
                Ok(_) => return Ok(None),
                // A crash can leave a partial final line. Ignore ONLY that line;
                // corruption in the middle is explicit.
                Err(_) if is_last => break,
                Err(error) => {
                    return Err(SessionStoreError::Corrupt {
                        kind: "display record",
                        message: error.to_string(),
                    })
                }
            }
        }
        if matches!(meta.v, 4 | DISPLAY_VERSION) && meta.last_seq != last_seq {
            return Ok(None);
        }
        if meta.v == 4 {
            records = normalize_v4_unanchored_notices(records);
        }
        Ok(Some(records))
    }

    /// Single-pass migration helper: dehydrate inline base64 images into `blobs` while parsing
    /// `DisplayRecord`s for `timeline_items` with exact `parse_display_records_bytes` semantics,
    /// avoiding double disk reads, double JSON parses, and blob hydrate→re-decode round-trips.
    #[cfg(feature = "codeintel")]
    pub(crate) fn dehydrate_and_parse_display_bytes(
        blobs: &super::blob_store::GlobalBlobStore,
        sid: &str,
        meta: Option<&DisplayMeta>,
        bytes: &[u8],
    ) -> (Vec<u8>, bool, Option<Vec<DisplayRecord>>) {
        let mut out = Vec::with_capacity(bytes.len());
        let mut changed = false;
        let mut valid_timeline =
            meta.is_some_and(|m| m.complete && matches!(m.v, 2 | 3 | 4 | DISPLAY_VERSION));
        let mut records = if valid_timeline {
            Vec::new()
        } else {
            Vec::new()
        };
        let mut last_seq = 0u64;
        let mut lines = bytes.split(|byte| *byte == b'\n').peekable();
        while let Some(line) = lines.next() {
            let is_last = lines.peek().is_none();
            if line.is_empty() {
                continue;
            }
            match serde_json::from_slice::<DisplayRecord>(line) {
                Ok(mut record) => {
                    let has_inline = record.images.iter().any(|img| {
                        !img.data.is_empty()
                            && !img
                                .data
                                .starts_with(super::blob_store::IMAGE_BLOB_REF_PREFIX)
                    });
                    if has_inline {
                        let before: Vec<String> =
                            record.images.iter().map(|i| i.data.clone()).collect();
                        blobs.dehydrate_display_images(&mut record.images);
                        blobs.record_image_refs_from_display("session", sid, &record.images);
                        let rec_changed = record
                            .images
                            .iter()
                            .zip(before.iter())
                            .any(|(img, prev)| img.data != *prev);
                        if rec_changed {
                            changed = true;
                            if let Ok(encoded) = serde_json::to_vec(&record) {
                                out.extend_from_slice(&encoded);
                                out.push(b'\n');
                            } else {
                                out.extend_from_slice(line);
                                out.push(b'\n');
                            }
                        } else {
                            out.extend_from_slice(line);
                            out.push(b'\n');
                        }
                    } else {
                        if !record.images.is_empty() {
                            blobs.record_image_refs_from_display("session", sid, &record.images);
                        }
                        out.extend_from_slice(line);
                        out.push(b'\n');
                    }
                    if valid_timeline {
                        if records.len() >= MAX_DISPLAY_LINES
                            || !matches!(record.v, 2 | 3 | 4 | DISPLAY_VERSION)
                        {
                            valid_timeline = false;
                            records.clear();
                        } else {
                            if matches!(record.v, 4 | DISPLAY_VERSION) {
                                if record.seq == 0 || record.seq <= last_seq {
                                    valid_timeline = false;
                                    records.clear();
                                    continue;
                                }
                                last_seq = record.seq;
                            }
                            if record.v == 4 {
                                normalize_v4_record(&mut record);
                            }
                            records.push(record);
                        }
                    }
                }
                Err(_) => {
                    out.extend_from_slice(line);
                    out.push(b'\n');
                    if valid_timeline {
                        if is_last {
                            break;
                        }
                        valid_timeline = false;
                        records.clear();
                    }
                }
            }
        }
        if valid_timeline {
            if let Some(m) = meta {
                if matches!(m.v, 4 | DISPLAY_VERSION) && m.last_seq != last_seq {
                    return (out, changed, None);
                }
                if m.v == 4 {
                    records = normalize_v4_unanchored_notices(records);
                }
                return (out, changed, Some(records));
            }
        }
        (out, changed, None)
    }

    /// Read a complete display log without hydrating `blob:<sha256>` images into base64.
    /// Internal rewrite/upsert callers use this to avoid multi-megabyte base64 churn.
    pub fn read_display_raw(
        &self,
        id: &str,
    ) -> SessionResult<Option<(DisplayMeta, Vec<DisplayRecord>)>> {
        let Some(meta) = self.read_complete_display_meta(id)? else {
            return Ok(None);
        };
        let path = self.display_path(id)?;
        let bytes =
            match self.read_bytes_bounded(&path, "display transcript", MAX_DISPLAY_READ_BYTES) {
                Ok(bytes) => bytes,
                Err(SessionStoreError::NotFound { .. }) => return Ok(None),
                Err(error) => return Err(error),
            };
        let trace_phase = bytes.len() > 2 * 1024 * 1024;
        if trace_phase {
            super::perf_trace::record_phase_mem("disp_read_bytes");
        }
        let Some(records) = Self::parse_display_records_bytes(&meta, &bytes)? else {
            return Ok(None);
        };
        if trace_phase {
            super::perf_trace::record_phase_mem("disp_parse_records");
        }
        Ok(Some((meta, records)))
    }

    /// Read a complete display log. `None` means it is absent or incomplete; the
    /// caller must fall back to the snapshot projection (and may backfill).
    pub fn read_display(
        &self,
        id: &str,
    ) -> SessionResult<Option<(DisplayMeta, Vec<DisplayRecord>)>> {
        let Some((meta, mut records)) = self.read_display_raw(id)? else {
            return Ok(None);
        };
        let trace_phase = records.len() > 200;
        for record in &mut records {
            hydrate_record_images(self.root(), record);
        }
        if trace_phase {
            super::perf_trace::record_phase_mem("disp_hydrate_images");
        }
        Ok(Some((meta, records)))
    }

    /// Drop the display log + meta so the next read rebuilds from the snapshot.
    /// Compaction must NEVER call this; explicit mutations/deletes do.
    /// Rewrite a single session's `.display.jsonl` in place to replace legacy inline base64
    /// images with `blob:<sha256>` refs and rebuild `.display.idx.jsonl` byte offsets atomically.
    ///
    /// Callers must hold the session lease (or guarantee the session is idle).
    #[cfg(feature = "codeintel")]
    pub fn dehydrate_display_images_on_disk(&self, id: &str) -> SessionResult<bool> {
        super::manager::validate_session_id(id)?;
        let path = self.display_path(id)?;
        let Ok(raw) = std::fs::read(&path) else {
            return Ok(false);
        };
        if raw.len() > MAX_DISPLAY_READ_BYTES || !raw.windows(9).any(|w| w == b"\"images\":") {
            return Ok(false);
        }
        self.with_display_lock(id, || {
            let Ok(bytes) = self.read_bytes_bounded(&path, "display log", MAX_DISPLAY_READ_BYTES)
            else {
                return Ok(false);
            };
            let mut records = if bytes.is_empty() {
                Vec::new()
            } else {
                Vec::with_capacity((bytes.len() / 1024).clamp(16, 4096))
            };
            let mut changed = false;
            for line in bytes.split(|byte| *byte == b'\n') {
                if line.is_empty() {
                    continue;
                }
                let Ok(mut record) = serde_json::from_slice::<DisplayRecord>(line) else {
                    // Leave logs with torn/corrupt lines untouched so normal recovery handles them.
                    return Ok(false);
                };
                let needs_dehydrate = record.images.iter().any(|img| {
                    !img.missing && !img.data.is_empty() && !img.data.starts_with("blob:")
                });
                if needs_dehydrate {
                    dehydrate_record_images(self.root(), &mut record);
                    changed = true;
                }
                records.push(record);
            }
            if !changed {
                return Ok(false);
            }
            let mut out = Vec::with_capacity(bytes.len().min(1024 * 1024));
            for record in &records {
                serde_json::to_writer(&mut out, record).map_err(|error| {
                    SessionStoreError::Corrupt {
                        kind: "display record",
                        message: error.to_string(),
                    }
                })?;
                out.push(b'\n');
            }
            self.write_bytes_atomic(&path, &out, "display log", MAX_DISPLAY_BYTES)?;
            let idx_rows = index_rows_for_bytes(&out);
            self.write_display_index(id, &idx_rows)?;
            Ok(true)
        })
    }

    pub fn invalidate_display(&self, id: &str) -> SessionResult<()> {
        self.with_display_lock(id, || self.invalidate_display_unlocked(id))
    }

    /// Synchronize `dest_id`'s `display.jsonl` with a truncated/forked
    /// `target_snapshot` relative to `source_snapshot`, keeping compacted history.
    pub fn sync_display_to_snapshot(
        &self,
        source_id: &str,
        dest_id: &str,
        source_snapshot: &jeikcode_kernel::message::SessionSnapshot,
        target_snapshot: &jeikcode_kernel::message::SessionSnapshot,
    ) -> SessionResult<()> {
        self.sync_display_to_snapshot_into(
            self,
            source_id,
            dest_id,
            source_snapshot,
            target_snapshot,
        )
    }

    /// 跨项目桶克隆并同步裁剪 `display.jsonl` 到目标 `NativeSessionManager`。
    pub fn sync_display_to_snapshot_into(
        &self,
        dest_manager: &Self,
        source_id: &str,
        dest_id: &str,
        source_snapshot: &jeikcode_kernel::message::SessionSnapshot,
        target_snapshot: &jeikcode_kernel::message::SessionSnapshot,
    ) -> SessionResult<()> {
        let _ = self.copy_display_cut_into(
            dest_manager,
            source_id,
            dest_id,
            DisplayForkCut::BySnapshot { source_snapshot },
            target_snapshot,
        )?;
        Ok(())
    }

    /// 跨项目桶按确定性截断点克隆并同步裁剪 `.display.jsonl`，返回裁剪后的 `last_turn_id`
    /// （若源会话无展示日志则返 `None`）。
    pub fn copy_display_cut_into(
        &self,
        dest_manager: &Self,
        source_id: &str,
        dest_id: &str,
        cut: DisplayForkCut<'_>,
        target_snapshot: &jeikcode_kernel::message::SessionSnapshot,
    ) -> SessionResult<Option<u64>> {
        let Some((meta, records)) = self.read_display(source_id)? else {
            return Ok(None);
        };
        let same_bucket = std::ptr::eq(self, dest_manager) || self.root() == dest_manager.root();
        if same_bucket && source_id == dest_id {
            if let DisplayForkCut::BySnapshot { source_snapshot } = cut {
                if target_snapshot.messages.len() == source_snapshot.messages.len() {
                    return Ok(Some(meta.last_turn_id));
                }
            }
        }
        if target_snapshot.messages.is_empty() {
            dest_manager.rewrite_display_rows(dest_id, &[], 0, &[], false)?;
            return Ok(Some(0));
        }

        let live_snapshot_ids: std::collections::HashSet<&str> = target_snapshot
            .messages
            .iter()
            .filter_map(|message| message.id.as_deref())
            .collect();

        let finalize_kept = |mut kept: Vec<DisplayRecord>,
                             records: &[DisplayRecord],
                             tail_start: usize|
         -> SessionResult<Option<u64>> {
            for record in &mut kept {
                record.session_id = dest_id.to_string();
                // 压缩前消息若已被重建为新分支快照的活消息，必须剥离原分支的 `transcript_archive` 标记。
                if record.internal_origin.as_deref() == Some("transcript_archive")
                    && record
                        .id
                        .as_deref()
                        .is_some_and(|rid| live_snapshot_ids.contains(rid))
                {
                    record.internal_origin = None;
                }
            }
            let last_turn_id = kept.iter().map(|r| r.turn_id).max().unwrap_or(0);
            let incomplete_dropped_turns: std::collections::HashSet<u64> = records
                .get(tail_start..)
                .unwrap_or(&[])
                .iter()
                .filter(|r| {
                    r.turn_id > 0
                        && r.internal_origin.as_deref() != Some("presentation")
                        && r.internal_origin.as_deref() != Some("turn_diagnostic")
                        && r.internal_origin.as_deref() != Some("verify_cadence")
                })
                .map(|r| r.turn_id)
                .collect();
            let completed_turns: Vec<u64> = meta
                .completed_turns
                .iter()
                .copied()
                .filter(|turn_id| {
                    !incomplete_dropped_turns.contains(turn_id)
                        && kept.iter().any(|r| r.turn_id == *turn_id)
                })
                .collect();
            dest_manager.rewrite_display_rows(
                dest_id,
                &kept,
                last_turn_id,
                &completed_turns,
                meta.backfilled,
            )?;
            Ok(Some(last_turn_id))
        };

        // 1) 显式按 `target_id` 确定性裁切。
        if let DisplayForkCut::ByMessageId {
            target_id,
            inclusive,
        } = cut
        {
            if let Some(idx) = records
                .iter()
                .rposition(|r| r.id.as_deref() == Some(target_id))
            {
                let mut keep = if inclusive { idx + 1 } else { idx };
                if inclusive {
                    let target_turn = records[idx].turn_id;
                    while let Some(next) = records.get(keep) {
                        let same_turn_presentation = next.turn_id == target_turn
                            && next.internal_origin.as_deref() == Some("presentation");
                        let anchored_notice = (next.internal_origin.as_deref()
                            == Some("turn_diagnostic")
                            || next.internal_origin.as_deref() == Some("verify_cadence"))
                            && next.anchor_message_id.as_deref() == Some(target_id);
                        if same_turn_presentation || anchored_notice {
                            keep += 1;
                        } else {
                            break;
                        }
                    }
                }
                let kept = records[..keep].to_vec();
                return finalize_kept(kept, &records, keep);
            }
        }

        // 2) `BySnapshot` 或目标 ID 不在展示日志中时：优先按 `target_snapshot` 末尾真实消息 ID 精切。
        let non_sys_msgs: Vec<&jeikcode_kernel::message::Message> = target_snapshot
            .messages
            .iter()
            .filter(|m| !m.synthetic && m.role != Role::System)
            .collect();
        if let Some(&last_msg) = non_sys_msgs.last() {
            // 若最后一条是尚未写入源展示日志的用户提问（侧栏运行中分叉常见），退一步看前一条非系统消息。
            let anchor_pos = last_msg
                .id
                .as_deref()
                .and_then(|id| records.iter().rposition(|r| r.id.as_deref() == Some(id)))
                .map(|pos| (pos, last_msg))
                .or_else(|| {
                    if last_msg.role == Role::User && non_sys_msgs.len() >= 2 {
                        let prev = non_sys_msgs[non_sys_msgs.len() - 2];
                        prev.id.as_deref().and_then(|id| {
                            records
                                .iter()
                                .rposition(|r| r.id.as_deref() == Some(id))
                                .map(|pos| (pos, prev))
                        })
                    } else {
                        None
                    }
                });
            if let Some((pos, anchor_msg)) = anchor_pos {
                let mut keep = pos + 1;
                let anchor_turn = records[pos].turn_id;
                let anchor_id = anchor_msg.id.as_deref();
                while let Some(next) = records.get(keep) {
                    let is_notice = next.internal_origin.as_deref() == Some("turn_diagnostic")
                        || next.internal_origin.as_deref() == Some("verify_cadence");
                    let same_turn_presentation = anchor_msg.role != Role::User
                        && next.turn_id == anchor_turn
                        && next.internal_origin.as_deref() == Some("presentation");
                    let attached_notice = is_notice
                        && (next.anchor_message_id.as_deref() == anchor_id
                            || (anchor_msg.role != Role::User
                                && next.anchor_message_id.is_none()
                                && next.turn_id == anchor_turn));
                    if same_turn_presentation || attached_notice {
                        keep += 1;
                    } else {
                        break;
                    }
                }
                let mut kept = records[..keep].to_vec();
                // 补写尚未落盘的末尾用户提问（如回复进行中侧栏分叉）
                if last_msg.role == Role::User
                    && !crate::reminder::is_system_reminder(&last_msg.text)
                {
                    let already_in_kept = last_msg
                        .id
                        .as_deref()
                        .is_some_and(|tid| kept.iter().any(|r| r.id.as_deref() == Some(tid)));
                    if !already_in_kept {
                        let next_turn = kept.iter().map(|r| r.turn_id).max().unwrap_or(0) + 1;
                        let next_seq = kept.iter().map(|r| r.seq).max().unwrap_or(0) + 1;
                        kept.push(DisplayRecord {
                            session_id: dest_id.to_string(),
                            turn_id: next_turn,
                            index: 0,
                            seq: next_seq,
                            role: "user".to_string(),
                            id: last_msg.id.clone(),
                            content: super::user_text_for_display(
                                std::path::Path::new(""),
                                &last_msg.text,
                            ),
                            images: last_msg
                                .images
                                .iter()
                                .map(|img| DisplayImage {
                                    media_type: img.media_type.clone(),
                                    data: img.data.clone(),
                                    missing: false,
                                })
                                .collect(),
                            created_at: (last_msg.created_at_ms > 0)
                                .then_some(last_msg.created_at_ms),
                            ..DisplayRecord::default()
                        });
                    }
                }
                return finalize_kept(kept, &records, keep);
            }
        }

        // 3) 兼容无 ID 旧快照回退扫描（保留既有语义并修复 `surviving_max_turn == 0` 提前 break 缺陷）。
        let source_snapshot = match cut {
            DisplayForkCut::BySnapshot { source_snapshot } => Some(source_snapshot),
            DisplayForkCut::ByMessageId { .. } => None,
        };
        let keep_ids = &live_snapshot_ids;
        let dropped: &[jeikcode_kernel::message::Message] = match source_snapshot {
            Some(src) => {
                let keep_len = target_snapshot.messages.len().min(src.messages.len());
                &src.messages[keep_len..]
            }
            None => &[],
        };
        let dropped_ids: std::collections::HashSet<&str> = dropped
            .iter()
            .filter_map(|message| message.id.as_deref())
            .collect();
        let surviving_max_turn = target_snapshot
            .messages
            .iter()
            .filter_map(|message| message.meta.as_ref().map(|m| m.turn_id))
            .filter(|&turn_id| turn_id > 0)
            .max()
            .unwrap_or(0);
        let min_dropped_turn = dropped
            .iter()
            .filter_map(|message| message.meta.as_ref().map(|m| m.turn_id))
            .filter(|&turn_id| turn_id > 0)
            .min();
        let dropped_turns: std::collections::HashSet<u64> = dropped
            .iter()
            .filter_map(|message| message.meta.as_ref().map(|m| m.turn_id))
            .filter(|&turn_id| turn_id > 0)
            .collect();

        let last_kept = target_snapshot.messages.last();
        let last_kept_turn = last_kept
            .and_then(|msg| msg.meta.as_ref().map(|m| m.turn_id))
            .filter(|&turn_id| turn_id > 0);
        let expected_last_turn_matches = match (last_kept, last_kept_turn) {
            (Some(msg), Some(turn_id))
                if !dropped.is_empty()
                    && msg.id.is_none()
                    && (msg.role == Role::User || dropped_turns.contains(&turn_id)) =>
            {
                let role_str = match msg.role {
                    Role::User => "user",
                    Role::Assistant => "assistant",
                    Role::System => "system",
                    Role::Tool => "tool",
                };
                let count = target_snapshot
                    .messages
                    .iter()
                    .filter(|m| {
                        m.meta.as_ref().map(|mm| mm.turn_id) == Some(turn_id)
                            && !m.synthetic
                            && match m.role {
                                Role::User => role_str == "user",
                                Role::Assistant => role_str == "assistant",
                                Role::System => role_str == "system",
                                Role::Tool => role_str == "tool",
                            }
                    })
                    .count();
                Some((turn_id, role_str, count))
            }
            _ => None,
        };
        let mut seen_last_turn_matches = 0usize;

        let mut kept = Vec::with_capacity(records.len());
        let mut stopped_at = records.len();
        for (rec_idx, record) in records.iter().enumerate() {
            let record_is_kept = record
                .id
                .as_deref()
                .is_some_and(|rid| keep_ids.contains(rid));
            let is_notice = record.internal_origin.as_deref() == Some("turn_diagnostic")
                || record.internal_origin.as_deref() == Some("verify_cadence");
            if record
                .id
                .as_deref()
                .is_some_and(|rid| dropped_ids.contains(rid))
            {
                stopped_at = rec_idx;
                break;
            }
            if !record_is_kept && surviving_max_turn > 0 && record.turn_id > surviving_max_turn {
                stopped_at = rec_idx;
                break;
            }
            if !record_is_kept
                && !is_notice
                && surviving_max_turn == 0
                && min_dropped_turn.is_some_and(|dt| record.turn_id >= dt)
            {
                stopped_at = rec_idx;
                break;
            }
            if record
                .anchor_message_id
                .as_deref()
                .is_some_and(|aid| dropped_ids.contains(aid))
            {
                continue;
            }
            let cuts_at_this_record = if dropped.is_empty() {
                false
            } else if let Some(last_msg) = last_kept {
                let stop_immediately =
                    last_msg.role == Role::User || dropped_turns.contains(&record.turn_id);
                if stop_immediately {
                    if let Some(last_id) = last_msg.id.as_deref() {
                        record.id.as_deref() == Some(last_id)
                    } else if let Some((lt, role_str, expected_count)) = expected_last_turn_matches
                    {
                        if record.turn_id == lt && !record.synthetic && record.role == role_str {
                            seen_last_turn_matches += 1;
                            seen_last_turn_matches >= expected_count
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };
            kept.push(record.clone());
            if cuts_at_this_record {
                stopped_at = rec_idx + 1;
                break;
            }
        }

        if let Some(tail) = target_snapshot.messages.last() {
            if tail.role == Role::User
                && !tail.synthetic
                && !crate::reminder::is_system_reminder(&tail.text)
            {
                let already_in_kept = tail
                    .id
                    .as_deref()
                    .is_some_and(|tid| kept.iter().any(|r| r.id.as_deref() == Some(tid)))
                    || kept.last().is_some_and(|last| {
                        last.role == "user" && (!tail.text.is_empty() || !last.images.is_empty())
                    });
                if !already_in_kept {
                    let next_turn = kept.iter().map(|r| r.turn_id).max().unwrap_or(0) + 1;
                    let next_seq = kept.iter().map(|r| r.seq).max().unwrap_or(0) + 1;
                    kept.push(DisplayRecord {
                        session_id: dest_id.to_string(),
                        turn_id: next_turn,
                        index: 0,
                        seq: next_seq,
                        role: "user".to_string(),
                        id: tail.id.clone(),
                        content: super::user_text_for_display(std::path::Path::new(""), &tail.text),
                        images: tail
                            .images
                            .iter()
                            .map(|img| DisplayImage {
                                media_type: img.media_type.clone(),
                                data: img.data.clone(),
                                missing: false,
                            })
                            .collect(),
                        created_at: (tail.created_at_ms > 0).then_some(tail.created_at_ms),
                        ..DisplayRecord::default()
                    });
                }
            }
        }

        finalize_kept(kept, &records, stopped_at)
    }

    fn invalidate_display_unlocked(&self, id: &str) -> SessionResult<()> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _bucket)) =
            super::sqlite_engine::sqlite_context_for_bucket(self.root())
        {
            let store =
                super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir).map_err(|e| {
                    super::manager::SessionStoreError::Io {
                        path: data_dir.clone(),
                        source: e,
                    }
                })?;
            for kind in ["display_meta", "display_log", "display_index"] {
                store.delete_session_doc(id, kind).map_err(|e| {
                    super::manager::SessionStoreError::Io {
                        path: data_dir.clone(),
                        source: e,
                    }
                })?;
            }
            store.delete_timeline_items_for_session(id).map_err(|e| {
                super::manager::SessionStoreError::Io {
                    path: data_dir.clone(),
                    source: e,
                }
            })?;
            return Ok(());
        }
        for path in [
            self.display_meta_path(id)?,
            self.display_path(id)?,
            self.display_index_path(id)?,
        ] {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => return Err(SessionStoreError::Io { path, source }),
            }
        }
        Ok(())
    }
}

fn infer_legacy_notice_meta(text: &str, id: Option<&str>) -> (NoticeKind, NoticeSeverity) {
    let id_str = id.unwrap_or("");
    if id_str.starts_with("compact:")
        || [
            "已压缩",
            "已壓縮",
            "无需压缩",
            "無需壓縮",
            "Compacted",
            "Nothing to compact",
            "Đã thu gọn",
        ]
        .iter()
        .any(|marker| text.contains(marker))
    {
        return (NoticeKind::Compaction, NoticeSeverity::Info);
    }
    if id_str.ends_with(":retry") || text.contains("重试") || text.contains("retry") {
        return (NoticeKind::Retry, NoticeSeverity::Warning);
    }
    if text.contains("速率限制") || text.contains("rate limit") || text.contains("429") {
        return (NoticeKind::RateLimit, NoticeSeverity::Warning);
    }
    if text.contains("超时") || text.contains("timeout") {
        return (NoticeKind::Timeout, NoticeSeverity::Warning);
    }
    if text.contains("错误")
        || text.contains("失败")
        || text.contains("Error")
        || text.contains("failed")
    {
        return (NoticeKind::Error, NoticeSeverity::Error);
    }
    (NoticeKind::Warning, NoticeSeverity::Warning)
}

fn normalize_v4_record(record: &mut DisplayRecord) {
    if record.internal_origin.as_deref() == Some("turn_diagnostic") {
        let key = record
            .event_id
            .clone()
            .or_else(|| record.id.clone())
            .unwrap_or_else(|| format!("notice-{}-{}", record.turn_id, record.seq));
        if record.event_id.is_none() {
            record.event_id = Some(key.clone());
        }
        if record.part_id.is_none() {
            record.part_id = Some(format!("{key}:1:notice"));
        }
        let (kind, sev) = infer_legacy_notice_meta(&record.content, record.id.as_deref());
        if record.notice_kind.is_none() {
            record.notice_kind = Some(kind);
        }
        if record.severity.is_none() {
            record.severity = Some(sev);
        }
        if record.status.is_none() {
            record.status = Some(NoticeStatus::Settled);
        }
        if record.revision.is_none() {
            record.revision = Some(1);
        }
    }
    record.v = DISPLAY_VERSION;
}

/// 将 v4 遗留日志中未带 `anchor_message_id` 的 `turn_diagnostic` 顺延挂到其所属
/// `turn_id` 末尾，修复旧版本因中途插入导致的通知倒悬在问题之前。
fn normalize_v4_unanchored_notices(records: Vec<DisplayRecord>) -> Vec<DisplayRecord> {
    let mut out = Vec::with_capacity(records.len());
    let mut pending_by_turn: std::collections::BTreeMap<u64, Vec<DisplayRecord>> =
        std::collections::BTreeMap::new();
    let mut current_turn: Option<u64> = None;

    for record in records {
        let is_unanchored_diag = record.internal_origin.as_deref() == Some("turn_diagnostic")
            && record.anchor_message_id.is_none();
        if let Some(prev_turn) = current_turn {
            if record.turn_id != prev_turn {
                if let Some(buffered) = pending_by_turn.remove(&prev_turn) {
                    out.extend(buffered);
                }
            }
        }
        if !is_unanchored_diag {
            current_turn = Some(record.turn_id);
            out.push(record);
        } else {
            current_turn.get_or_insert(record.turn_id);
            pending_by_turn
                .entry(record.turn_id)
                .or_default()
                .push(record);
        }
    }
    for (_, buffered) in pending_by_turn {
        out.extend(buffered);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(turn_id: u64, index: u32, text: &str) -> DisplayRecord {
        DisplayRecord {
            v: DISPLAY_VERSION,
            session_id: "s1".into(),
            turn_id,
            index,
            seq: 0,
            role: "user".into(),
            id: Some(format!("m-{turn_id}-{index}")),
            content: text.into(),
            created_at: Some(1_000 + i64::from(index) as u64),
            ..DisplayRecord::default()
        }
    }

    #[test]
    fn display_log_is_append_only_and_idempotent_per_turn() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.append_display_turn("s1", 1, &[record(1, 0, "Q1"), record(1, 1, "A1")])
            .unwrap();
        let (meta, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert!(meta.complete);
        assert_eq!(meta.last_turn_id, 1);
        assert_eq!(rows.len(), 2);

        mgr.append_display_turn("s1", 2, &[record(2, 0, "Q2")])
            .unwrap();
        // A retried terminal for turn 2 must not duplicate rows.
        mgr.append_display_turn("s1", 2, &[record(2, 0, "Q2")])
            .unwrap();
        let (meta, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(meta.last_turn_id, 2);
        assert_eq!(rows.len(), 3);

        // Turn ids may have gaps (cancelled/rejected turns never wrote a log).
        // Once a complete log exists, appending the next settled turn is fine.
        mgr.append_display_turn("s1", 5, &[record(5, 0, "late")])
            .unwrap();
        let (_, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(rows.len(), 4);
    }

    #[test]
    fn reused_turn_id_appends_a_new_prompt_but_skips_the_same_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut q1 = record(1, 0, "Q1");
        q1.role = "user".into();
        let mut a1 = record(1, 1, "A1");
        a1.role = "assistant".into();
        mgr.append_display_turn("s1", 1, &[q1.clone(), a1.clone()])
            .unwrap();
        let (meta, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(meta.completed_prompt_ids, vec!["m-1-0"]);
        assert_eq!(rows.len(), 2);

        // A retried terminal for the SAME prompt is idempotent.
        mgr.append_display_turn("s1", 1, &[q1, a1]).unwrap();
        let (_, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(rows.len(), 2);

        // A NEW prompt that reused turn id 1 (rewind restored the counter) must
        // append: the prompt id, not the turn id, is the idempotency key.
        mgr.append_display_turn("s1", 1, &[record(1, 2, "Q2")])
            .unwrap();
        let (meta, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(rows.len(), 3);
        assert!(meta.completed_prompt_ids.contains(&"m-1-0".to_string()));
        assert!(meta.completed_prompt_ids.contains(&"m-1-2".to_string()));
    }

    #[test]
    fn admission_prompt_is_not_duplicated_at_turn_complete() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let open = record(1, 0, "Q1");
        mgr.append_display_user("s1", "m-1-0", "Q1", &[], Some(1_000))
            .unwrap();

        let mut assistant = record(1, 1, "A1");
        assistant.role = "assistant".into();
        mgr.append_display_turn("s1", 1, &[open, assistant])
            .unwrap();

        let (_, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.iter().filter(|row| row.role == "user").count(), 1);
        assert_eq!(rows.iter().filter(|row| row.role == "assistant").count(), 1);
    }

    #[test]
    fn display_log_is_not_created_from_a_later_turn_without_a_backfill() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.append_display_turn("s1", 5, &[record(5, 0, "late")])
            .unwrap();
        assert!(mgr.read_display("s1").unwrap().is_none());
    }

    #[test]
    fn display_backfill_then_append_keeps_old_and_new_turns() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.write_display_backfill("s1", &[record(0, 0, "old Q"), record(0, 1, "old A")], 7)
            .unwrap();
        let (meta, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert!(meta.backfilled);
        assert_eq!(meta.last_turn_id, 7);
        assert_eq!(meta.last_seq, 2);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].seq, 1);
        assert_eq!(rows[1].seq, 2);

        mgr.append_display_turn("s1", 8, &[record(8, 0, "new Q")])
            .unwrap();
        let (meta, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(meta.last_turn_id, 8);
        assert_eq!(meta.last_seq, 3);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2].content, "new Q");
        assert_eq!(rows[2].seq, 3);
    }

    #[test]
    fn display_reader_ignores_a_partial_final_line() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.append_display_turn("s1", 1, &[record(1, 0, "Q1")])
            .unwrap();
        let path = mgr.display_path("s1").unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend_from_slice(b"{\"v\":1,\"session_id\":\"s1\",\"turn_id\":2");
        std::fs::write(&path, bytes).unwrap();
        let (_, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(rows.len(), 1);
    }

    #[tokio::test]
    async fn display_hook_reanchors_on_the_prompt_after_prefix_compaction() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = std::sync::Arc::new(SessionManager::with_root(dir.path()));
        let hook = DisplayHook::new(mgr.clone(), "s1", dir.path());
        let mut convo = Conversation::new();
        convo.push(Message::system("system prompt"));
        convo.push(Message::user_with_images(
            "Q1",
            vec![jeikcode_kernel::message::ImageContent {
                media_type: "image/png".into(),
                data: "AAAA".into(),
                origin: None,
            }],
        ));
        hook.turn_start(&mut convo).await;

        // Mid-turn compaction drains the prefix; the recorded start index is now
        // stale. The hook must re-anchor on Q1 by identity, not on the old index.
        convo.messages.remove(0);
        convo.push(Message::assistant("A1", Vec::new()));
        let ctx = TurnCtx {
            turn_id: 1,
            ..Default::default()
        };
        hook.turn_complete(&convo, &StopReason::Stopped, &ctx).await;

        let (meta, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert!(meta.complete);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].content, "Q1");
        assert_eq!(rows[0].images[0].data, "AAAA");
        assert_eq!(rows[1].content, "A1");
    }

    /// CANCEL = UNDO 会把模型上下文回滚到提问之前；但展示转录必须留下提问，
    /// 否则刷新/异地打开时提问就像从未存在过。
    #[tokio::test]
    async fn cancelled_turn_keeps_the_user_question() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = std::sync::Arc::new(SessionManager::with_root(dir.path()));
        let hook = DisplayHook::new(mgr.clone(), "s1", dir.path());
        let mut convo = Conversation::new();
        convo.push(Message::system("system prompt"));
        convo.push(Message::user("请帮我修这个问题"));
        hook.turn_start(&mut convo).await;
        let prompt_id = convo.messages[1].id.clone();

        // 默认取消路径：内核在 turn_complete 之前已经把提问回滚掉。
        convo.messages.truncate(1);
        let ctx = TurnCtx {
            turn_id: 1,
            ..Default::default()
        };
        hook.turn_complete(&convo, &StopReason::Cancelled, &ctx)
            .await;

        let (meta, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert!(meta.complete);
        assert_eq!(
            rows.len(),
            1,
            "cancelled turn must keep exactly the question"
        );
        assert_eq!(rows[0].role, "user");
        assert_eq!(rows[0].content, "请帮我修这个问题");
        assert_eq!(
            rows[0].id, prompt_id,
            "the stored id must survive the rollback"
        );
        assert_eq!(rows[0].turn_id, 1);
    }

    #[tokio::test]
    async fn cancelled_turn_keeps_folded_steers_when_context_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = std::sync::Arc::new(SessionManager::with_root(dir.path()));
        let hook = DisplayHook::new(mgr.clone(), "s1", dir.path());
        let mut convo = Conversation::new();
        convo.push(Message::system("system prompt"));
        convo.push(Message::user("主提问"));
        hook.turn_start(&mut convo).await;
        let prompt_id = convo.messages[1].id.clone();

        // The user steered before the turn was stopped. PRESERVE mode keeps
        // both user rows + the partial assistant; the transcript must too.
        convo.push(Message::assistant("partial answer", Vec::new()));
        let mut steer = Message::user("中途转向");
        steer.id = Some("steer-1".into());
        convo.push(steer);
        convo.push(Message::assistant("steer partial", Vec::new()));
        let ctx = TurnCtx {
            turn_id: 1,
            ..Default::default()
        };
        hook.turn_complete(&convo, &StopReason::Cancelled, &ctx)
            .await;

        let (_, rows) = mgr.read_display("s1").unwrap().unwrap();
        let users: Vec<_> = rows.iter().filter(|row| row.role == "user").collect();
        assert_eq!(
            users.len(),
            2,
            "the prompt and the folded steer are both durable"
        );
        assert_eq!(users[0].id, prompt_id);
        assert_eq!(users[1].id.as_deref(), Some("steer-1"));
        assert!(
            rows.iter()
                .any(|row| row.role == "assistant" && row.content == "partial answer"),
            "partial assistant work must survive the interruption"
        );
    }

    #[tokio::test]
    async fn rejected_prompt_is_not_persisted() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = std::sync::Arc::new(SessionManager::with_root(dir.path()));
        let hook = DisplayHook::new(mgr.clone(), "s1", dir.path());
        let mut convo = Conversation::new();
        convo.push(Message::user("rejected"));
        hook.turn_start(&mut convo).await;
        let ctx = TurnCtx {
            turn_id: 1,
            ..Default::default()
        };
        hook.turn_complete(&convo, &StopReason::PromptRejected, &ctx)
            .await;
        assert!(mgr.read_display("s1").unwrap().is_none());
    }

    #[test]
    fn v3_log_is_readable_as_migration_input_and_v4_backfill_assigns_seq() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.write_display_meta(
            "s1",
            &DisplayMeta {
                v: 3,
                complete: true,
                last_turn_id: 1,
                ..DisplayMeta::default()
            },
        )
        .unwrap();
        let mut legacy = record(1, 0, "legacy Q");
        legacy.v = 3;
        let mut line = serde_json::to_vec(&legacy).unwrap();
        line.push(b'\n');
        mgr.append_jsonl_line_at(
            "s1",
            &mgr.display_path("s1").unwrap(),
            "display transcript",
            &line,
        )
        .unwrap();
        let (meta, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(
            meta.v, 3,
            "the normal read path filters v3; migration can read it"
        );
        assert_eq!(rows.len(), 1);

        mgr.write_display_backfill("s1", &rows, 1).unwrap();
        let (meta, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(meta.v, DISPLAY_VERSION);
        assert_eq!(meta.last_seq, 1);
        assert_eq!(rows[0].seq, 1);
    }

    #[test]
    fn display_index_offsets_match_the_log_and_rebuild_after_append() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.write_display_backfill(
            "s1",
            &[record(1, 0, "Q1"), record(1, 1, "A1"), record(2, 0, "Q2")],
            2,
        )
        .unwrap();
        let (meta, index) = mgr.ensure_display_index("s1").unwrap().unwrap();
        assert_eq!(meta.last_seq, 3);
        assert_eq!(index.len(), 3);
        assert_eq!(index.last().unwrap().seq, 3);
        let bytes = std::fs::read(mgr.display_path("s1").unwrap()).unwrap();
        for row in &index {
            let start = row.offset as usize;
            let end = bytes[start..]
                .iter()
                .position(|byte| *byte == b'\n')
                .map(|len| start + len)
                .unwrap();
            let parsed: DisplayRecord = serde_json::from_slice(&bytes[start..end]).unwrap();
            assert_eq!(parsed.seq, row.seq);
            assert_eq!(parsed.role, row.role);
        }

        mgr.append_display_turn("s1", 3, &[record(3, 0, "Q3")])
            .unwrap();
        assert!(
            mgr.read_display_index("s1").unwrap().is_none(),
            "append invalidates the stale index"
        );
        let (_, rebuilt) = mgr.ensure_display_index("s1").unwrap().unwrap();
        assert_eq!(rebuilt.len(), 4);
        assert_eq!(rebuilt.last().unwrap().seq, 4);
    }

    #[test]
    fn v4_seq_meta_mismatch_is_rejected_for_rebuild() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.write_display_backfill("s1", &[record(1, 0, "Q")], 1)
            .unwrap();
        let (mut meta, _) = mgr.read_display("s1").unwrap().unwrap();
        meta.last_seq = 0;
        mgr.write_display_meta("s1", &meta).unwrap();
        assert!(
            mgr.read_display("s1").unwrap().is_none(),
            "a torn append/meta pair must fall back to the canonical rebuild"
        );
    }

    #[test]
    fn incompatible_display_schema_falls_back_for_backfill() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.write_display_meta(
            "s1",
            &DisplayMeta {
                v: DISPLAY_VERSION + 1,
                complete: true,
                ..DisplayMeta::default()
            },
        )
        .unwrap();
        assert!(mgr.read_display("s1").unwrap().is_none());
        // A terminal must not append into an incompatible log either.
        mgr.append_display_turn("s1", 1, &[record(1, 0, "Q1")])
            .unwrap();
        assert!(mgr.read_display("s1").unwrap().is_none());
    }

    #[test]
    fn invalidate_display_forces_the_fallback_path() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.append_display_turn("s1", 1, &[record(1, 0, "Q1")])
            .unwrap();
        assert!(mgr.read_display("s1").unwrap().is_some());
        mgr.invalidate_display("s1").unwrap();
        assert!(mgr.read_display("s1").unwrap().is_none());
    }

    #[test]
    fn display_notice_upserts_in_place_by_event_id_without_polluting_seq() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.write_display_backfill("s1", &[record(1, 0, "Q")], 1)
            .unwrap();
        let text1 = "网络连接中断，已保留当前输出，重试 1/9 次";
        let first = mgr
            .upsert_display_notice_record(
                "s1",
                DisplayRecord {
                    turn_id: 1,
                    id: Some("m-a:retry".into()),
                    event_id: Some("m-a:retry".into()),
                    part_id: Some("m-a:retry:1:notice".into()),
                    content: text1.into(),
                    notice_kind: Some(NoticeKind::Retry),
                    revision: Some(1),
                    severity: Some(NoticeSeverity::Warning),
                    status: Some(NoticeStatus::Active),
                    ..DisplayRecord::default()
                },
            )
            .unwrap()
            .unwrap();
        // 幂等重复（同 event_id, 同 revision/content）：不新增记录。
        let second = mgr
            .append_display_notice("s1", text1, Some("m-a:retry".into()))
            .unwrap()
            .unwrap();
        assert_eq!(second.id, first.id);

        // 同一 event_id、更高 revision 的更新或终态收敛：原地更新为唯一记录，不再追加 9 条！
        let third = mgr
            .upsert_display_notice_record(
                "s1",
                DisplayRecord {
                    turn_id: 1,
                    id: Some("m-a:retry".into()),
                    event_id: Some("m-a:retry".into()),
                    part_id: Some("m-a:retry:1:notice".into()),
                    content: "自动重连失败，已终止".into(),
                    notice_kind: Some(NoticeKind::Error),
                    revision: Some(2),
                    severity: Some(NoticeSeverity::Error),
                    status: Some(NoticeStatus::Settled),
                    ..DisplayRecord::default()
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(third.seq, first.seq, "原地更新应保留原有因果 seq 位置");
        assert_eq!(third.status, Some(NoticeStatus::Settled));

        // 已 settled 后即使收到滞后 active 帧也不得降级。
        let stale = mgr
            .upsert_display_notice_record(
                "s1",
                DisplayRecord {
                    turn_id: 1,
                    id: Some("m-a:retry".into()),
                    event_id: Some("m-a:retry".into()),
                    content: "滞后重试 1/9".into(),
                    notice_kind: Some(NoticeKind::Retry),
                    revision: Some(99),
                    severity: Some(NoticeSeverity::Warning),
                    status: Some(NoticeStatus::Active),
                    ..DisplayRecord::default()
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(stale.status, Some(NoticeStatus::Settled));
        assert_eq!(stale.content, "自动重连失败，已终止");

        let (_, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(
            rows.iter()
                .filter(|row| row.id.as_deref() == Some("m-a:retry"))
                .count(),
            1,
            "v5 同 event_id 在账本里只保留单一权威记录"
        );
    }

    #[test]
    fn display_notice_initializes_missing_meta_when_turn_id_gt_one() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.write_meta(&crate::session::SessionMeta::new("s-turn2", "/tmp", 1))
            .unwrap();
        // Deliberately do NOT write `.display.meta.json` yet, and upsert with turn_id = 2.
        let inserted = mgr
            .upsert_display_notice_record(
                "s-turn2",
                DisplayRecord {
                    turn_id: 2,
                    id: Some("warn-max-rounds:2".into()),
                    event_id: Some("warn-max-rounds:2".into()),
                    content: "Round limit reached".into(),
                    notice_kind: Some(NoticeKind::Warning),
                    severity: Some(NoticeSeverity::Warning),
                    status: Some(NoticeStatus::Settled),
                    ..DisplayRecord::default()
                },
            )
            .unwrap();
        let inserted = inserted
            .expect("missing display meta on turn_id > 1 must initialize and persist notice");
        assert_eq!(inserted.id.as_deref(), Some("warn-max-rounds:2"));
        assert_eq!(inserted.turn_id, 2);
        let (_, rows) = mgr.read_display("s-turn2").unwrap().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].severity, Some(NoticeSeverity::Warning));
    }

    #[test]
    fn append_display_slice_checkpoint_flushes_early_without_blocking_turn_complete() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let q1 = record(1, 0, "Q1");
        let mut a1 = record(1, 1, "A1");
        a1.role = "assistant".into();
        let mut a2 = record(1, 2, "A2");
        a2.role = "assistant".into();

        // 第一轮检查点提前写 [Q1, A1]。
        assert!(mgr
            .append_display_slice("s1", 1, "t1:c1", &[q1.clone(), a1.clone()])
            .unwrap());
        let (meta1, rows1) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(rows1.len(), 2);
        assert!(
            !meta1.completed_prompt_ids.contains(&"m-1-0".to_string()),
            "切片检查点绝不得提前标为 completed_prompt_ids"
        );

        // 相同 slice_key 幂等跳过。
        assert!(mgr
            .append_display_slice("s1", 1, "t1:c1", &[q1.clone(), a1.clone()])
            .unwrap());
        assert_eq!(mgr.read_display("s1").unwrap().unwrap().1.len(), 2);

        // turn_complete 只补写剩余 A2 并把 m-1-0 标记为 completed。
        mgr.append_display_turn("s1", 1, &[q1, a1, a2]).unwrap();
        let (meta2, rows2) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(rows2.len(), 3);
        assert_eq!(
            rows2.iter().map(|r| r.content.as_str()).collect::<Vec<_>>(),
            vec!["Q1", "A1", "A2"]
        );
        assert!(meta2.completed_prompt_ids.contains(&"m-1-0".to_string()));
    }

    #[tokio::test]
    async fn display_hook_flushes_before_midturn_compaction_and_anchors_notices() {
        use jeikcode_kernel::message::CompactReport;

        let dir = tempfile::tempdir().unwrap();
        let mgr = std::sync::Arc::new(SessionManager::with_root(dir.path()));
        let hook = DisplayHook::new(mgr.clone(), "s1", dir.path());

        let mut convo = Conversation::new();
        let mut q = Message::user("长任务");
        q.id = Some("u-1".into());
        convo.push(q);
        hook.turn_start(&mut convo).await;

        let mut a1 = Message::assistant("第一轮输出", Vec::new());
        a1.id = Some("a-1".into());
        convo.push(a1);
        let ctx = TurnCtx {
            turn_id: 1,
            ..Default::default()
        };
        hook.on_turn_checkpoint(&convo, &ctx).await;

        // 发出绑定在 a-1 上的重试通知，然后恢复收口。
        let n1 = SystemNotice {
            event_id: "retry-1".into(),
            part_id: "retry-1:1:notice".into(),
            kind: NoticeKind::Retry,
            severity: NoticeSeverity::Warning,
            status: NoticeStatus::Active,
            revision: 1,
            text: "流空闲超时，重试 1/9 次".into(),
            anchor_message_id: Some("a-1".into()),
            anchor_part_id: None,
            turn_id: Some(1),
            persist: true,
        };
        hook.on_system_notice(&n1, &convo, &ctx).await;

        // 回合中发生自动压缩：先 pre_compaction 落盘，随后裁剪内存 convo，再写入压缩边界。
        hook.pre_compaction(
            &convo,
            &CompactTrigger::Auto { utilization: 0.9 },
            Some(&ctx),
        )
        .await;
        convo.messages.drain(..1); // 裁掉前面消息（a-1 也在日志里安全保留了）
        let compact_report = CompactReport {
            epoch_before: 0,
            epoch_after: 1,
            removed: 1,
            bytes_before: 4000,
            bytes_after: 800,
            committed: true,
        };
        let compact_notice = SystemNotice {
            event_id: "compact:epoch:1".into(),
            part_id: "compact:epoch:1:1:notice".into(),
            kind: NoticeKind::Compaction,
            severity: NoticeSeverity::Info,
            status: NoticeStatus::Settled,
            revision: 1,
            text: "已压缩 · 摘要 1 条".into(),
            anchor_message_id: Some("a-1".into()),
            anchor_part_id: None,
            turn_id: Some(1),
            persist: true,
        };
        hook.post_compaction(&compact_report, &compact_notice, None, Some(&ctx))
            .await;

        let mut a2 = Message::assistant("最终回复", Vec::new());
        a2.id = Some("a-2".into());
        convo.push(a2);
        hook.turn_complete(&convo, &StopReason::Stopped, &ctx).await;

        let (_, rows) = mgr.read_display("s1").unwrap().unwrap();
        let contents: Vec<&str> = rows.iter().map(|r| r.content.as_str()).collect();
        // u-1, a-1, retry-1 (settled on turn_complete), compact:epoch:1, a-2
        assert_eq!(
            contents,
            vec![
                "长任务",
                "第一轮输出",
                "流空闲超时，重试 1/9 次",
                "已压缩 · 摘要 1 条",
                "最终回复"
            ]
        );
        let retry_row = rows
            .iter()
            .find(|r| r.event_id.as_deref() == Some("retry-1"))
            .unwrap();
        assert_eq!(retry_row.status, Some(NoticeStatus::Settled));
    }

    #[test]
    fn v4_unanchored_notices_migrate_to_turn_tail_lazily() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        // 构造一个带错位 v4 通知的老日志：turn=1 里 user(seq=1) -> notice(seq=2) -> assistant(seq=3)
        let u1 = DisplayRecord {
            v: 4,
            session_id: "s1".into(),
            turn_id: 1,
            index: 0,
            seq: 1,
            role: "user".into(),
            id: Some("u-1".into()),
            content: "提问".into(),
            ..DisplayRecord::default()
        };
        let old_notice = DisplayRecord {
            v: 4,
            session_id: "s1".into(),
            turn_id: 1,
            index: 0,
            seq: 2,
            role: "assistant".into(),
            id: Some("notice-old".into()),
            content: "已压缩 · 摘要 3 条".into(),
            internal_origin: Some("turn_diagnostic".into()),
            ..DisplayRecord::default()
        };
        let a1 = DisplayRecord {
            v: 4,
            session_id: "s1".into(),
            turn_id: 1,
            index: 1,
            seq: 3,
            role: "assistant".into(),
            id: Some("a-1".into()),
            content: "回答".into(),
            ..DisplayRecord::default()
        };
        let mut bytes = Vec::new();
        for r in [&u1, &old_notice, &a1] {
            serde_json::to_writer(&mut bytes, r).unwrap();
            bytes.push(b'\n');
        }
        std::fs::write(mgr.display_path("s1").unwrap(), &bytes).unwrap();
        mgr.write_display_meta(
            "s1",
            &DisplayMeta {
                v: 4,
                complete: true,
                last_turn_id: 1,
                last_seq: 3,
                completed_turns: vec![1],
                completed_prompt_ids: vec!["u-1".into()],
                admitted_prompt_ids: vec!["u-1".into()],
                ..DisplayMeta::default()
            },
        )
        .unwrap();

        let (meta, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(meta.v, 4);
        assert_eq!(
            rows.iter()
                .map(|r| r.id.as_deref().unwrap())
                .collect::<Vec<_>>(),
            vec!["u-1", "a-1", "notice-old"],
            "未带锚点的 v4 旧通知在读取时应顺延至所属 turn 末尾"
        );
        let migrated_notice = &rows[2];
        assert_eq!(migrated_notice.notice_kind, Some(NoticeKind::Compaction));
        assert_eq!(migrated_notice.status, Some(NoticeStatus::Settled));
    }

    #[test]
    fn large_display_meta_past_64kib_does_not_tear_log_and_prunes_settled_slice_keys() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());

        let mut records = Vec::with_capacity(2200);
        for i in 0..2200u32 {
            let mut rec = DisplayRecord {
                v: DISPLAY_VERSION,
                session_id: "s-large".into(),
                turn_id: 1,
                index: i,
                seq: 0,
                role: if i == 0 {
                    "user".into()
                } else {
                    "assistant".into()
                },
                id: Some(format!("m-0000000000000000000000000000{i:04}")),
                content: format!("row-{i}"),
                ..DisplayRecord::default()
            };
            if i > 0 && i % 50 == 0 {
                rec.role = "tool".into();
                rec.tool_call_id = Some(format!("call-{i}"));
            }
            records.push(rec);
        }

        // 先通过检查点写入超过 64 KiB 阈值的记录并落盘。
        for chunk_idx in 0..10u32 {
            let end = ((chunk_idx + 1) * 220) as usize;
            let key = format!("t1:c{}", chunk_idx + 1);
            assert!(mgr
                .append_display_slice("s-large", 1, &key, &records[..end])
                .unwrap());
        }
        let meta_path = mgr.display_meta_path("s-large").unwrap();
        assert!(
            std::fs::metadata(&meta_path).unwrap().len() > 64 * 1024,
            "metadata should grow past old 64 KiB cap without failing"
        );

        // 回合收口后：瞬态切片键应被清理，且日志与 meta 的 last_seq 保持一致可读。
        mgr.append_display_turn("s-large", 1, &records).unwrap();
        let (meta, read_rows) = mgr.read_display("s-large").unwrap().unwrap();
        assert_eq!(read_rows.len(), 2200);
        assert_eq!(meta.last_seq, 2200);
        assert!(
            meta.flushed_slice_keys
                .iter()
                .all(|key| !key.starts_with("t1:")),
            "settled turn slice keys must be pruned"
        );
    }

    #[test]
    fn legacy_v2_log_upgrades_lazily_to_v5_without_dropping_notices() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.write_display_meta(
            "s-v2",
            &DisplayMeta {
                v: 2,
                complete: true,
                last_turn_id: 1,
                ..DisplayMeta::default()
            },
        )
        .unwrap();
        let mut r1 = record(1, 0, "legacy Q1");
        r1.v = 2;
        let mut r2 = record(1, 1, "legacy A1");
        r2.v = 2;
        r2.role = "assistant".into();
        let mut bytes = Vec::new();
        for row in [&r1, &r2] {
            serde_json::to_writer(&mut bytes, row).unwrap();
            bytes.push(b'\n');
        }
        mgr.append_jsonl_line_at(
            "s-v2",
            &mgr.display_path("s-v2").unwrap(),
            "display transcript",
            &bytes,
        )
        .unwrap();

        let (meta, rows) = mgr.read_display("s-v2").unwrap().unwrap();
        assert_eq!(meta.v, 2);
        assert_eq!(rows.len(), 2);

        let notice = SystemNotice {
            event_id: "compact-1".into(),
            part_id: "compact-1:1:notice".into(),
            kind: NoticeKind::Compaction,
            severity: NoticeSeverity::Info,
            status: NoticeStatus::Settled,
            revision: 1,
            text: "context compacted".into(),
            anchor_message_id: None,
            anchor_part_id: None,
            turn_id: Some(1),
            persist: true,
        };
        let written = mgr
            .upsert_display_notice_record(
                "s-v2",
                DisplayRecord::from_system_notice("s-v2", 1, &notice),
            )
            .unwrap();
        assert!(written.is_some(), "v2 日志原地升版后不能静默丢弃通知");

        let (upgraded_meta, upgraded_rows) = mgr.read_display("s-v2").unwrap().unwrap();
        assert_eq!(upgraded_meta.v, DISPLAY_VERSION);
        assert_eq!(upgraded_rows.len(), 3);
        assert_eq!(upgraded_meta.last_seq, 3);
        assert_eq!(upgraded_rows[2].content, "context compacted");
    }

    #[test]
    fn sync_display_to_snapshot_clones_and_truncates_preserving_display_text() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut q1 = Message::user("WRAP(first question)");
        q1.id = Some("m-q1".into());
        q1.display_text = Some("first question".into());
        q1.meta = Some(jeikcode_kernel::message::MessageMeta {
            turn_id: 1,
            request_id: 1,
            ..Default::default()
        });
        let mut a1 = Message::assistant("first answer", vec![]);
        a1.id = Some("m-a1".into());
        a1.meta = Some(jeikcode_kernel::message::MessageMeta {
            turn_id: 1,
            request_id: 1,
            ..Default::default()
        });
        let mut q2 = Message::user("WRAP(second question)");
        q2.id = Some("m-q2".into());
        q2.display_text = Some("second question".into());
        q2.meta = Some(jeikcode_kernel::message::MessageMeta {
            turn_id: 2,
            request_id: 2,
            ..Default::default()
        });
        let full_snap = jeikcode_kernel::message::SessionSnapshot::new(vec![
            q1.clone(),
            a1.clone(),
            q2.clone(),
        ]);
        let rows: Vec<DisplayRecord> = full_snap
            .messages
            .iter()
            .enumerate()
            .map(|(idx, m)| {
                let tid = m.meta.as_ref().map(|mm| mm.turn_id).unwrap_or(1);
                DisplayRecord::from_message("src", dir.path(), tid, idx as u32, m)
            })
            .collect();
        mgr.append_display_turn("src", 1, &rows[..2]).unwrap();
        mgr.append_display_turn("src", 2, &rows[2..]).unwrap();

        let truncated_snap = jeikcode_kernel::message::SessionSnapshot::new(vec![q1, a1]);
        mgr.sync_display_to_snapshot("src", "dst", &full_snap, &truncated_snap)
            .unwrap();

        let (_meta, dst_rows) = mgr.read_display("dst").unwrap().unwrap();
        assert_eq!(dst_rows.len(), 2);
        assert_eq!(dst_rows[0].session_id, "dst");
        assert_eq!(dst_rows[0].content, "first question");
        assert_eq!(dst_rows[1].content, "first answer");
    }

    #[test]
    fn sync_display_to_snapshot_cuts_at_user_bubble_without_keeping_same_turn_reply() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let turn_meta = |turn_id: u64, request_id: u64| {
            Some(jeikcode_kernel::message::MessageMeta {
                turn_id,
                request_id,
                ..Default::default()
            })
        };
        let mut q1 = Message::user("q1");
        q1.id = Some("m-q1".into());
        q1.meta = turn_meta(1, 1);
        let mut r1 = Message::assistant("r1", vec![]);
        r1.id = Some("m-r1".into());
        r1.meta = turn_meta(1, 1);
        let mut q2 = Message::user("q2");
        q2.id = Some("m-q2".into());
        q2.meta = turn_meta(2, 2);
        let mut r2_step = Message::assistant("thinking/tool step", vec![]);
        r2_step.meta = turn_meta(2, 2);
        let mut r2 = Message::assistant("r2", vec![]);
        r2.id = Some("m-r2".into());
        r2.meta = turn_meta(2, 2);

        let full_snap = jeikcode_kernel::message::SessionSnapshot::new(vec![
            q1.clone(),
            r1.clone(),
            q2.clone(),
            r2_step,
            r2,
        ]);
        let mut rows: Vec<DisplayRecord> = full_snap
            .messages
            .iter()
            .enumerate()
            .map(|(idx, m)| {
                let tid = m.meta.as_ref().map(|mm| mm.turn_id).unwrap_or(1);
                DisplayRecord::from_message("src", dir.path(), tid, idx as u32, m)
            })
            .collect();
        // 模拟运行期写盘的中途诊断/工具记录（无 snapshot message id，同属于 turn 2）
        rows[3].id = None;
        mgr.append_display_turn("src", 1, &rows[..2]).unwrap();
        mgr.append_display_turn("src", 2, &rows[2..]).unwrap();

        let forked_snap = jeikcode_kernel::message::SessionSnapshot::new(vec![q1, r1, q2]);
        mgr.sync_display_to_snapshot("src", "dst", &full_snap, &forked_snap)
            .unwrap();

        let (meta, dst_rows) = mgr.read_display("dst").unwrap().unwrap();
        assert_eq!(dst_rows.len(), 3);
        assert_eq!(dst_rows[0].content, "q1");
        assert_eq!(dst_rows[1].content, "r1");
        assert_eq!(dst_rows[2].content, "q2");
        assert!(!meta.completed_turns.contains(&2));
    }

    #[tokio::test]
    async fn synthetic_image_messages_are_excluded_from_display_slices() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = std::sync::Arc::new(SessionManager::with_root(dir.path()));
        let hook = DisplayHook::new(mgr.clone(), "s-img", dir.path());
        let mut convo = Conversation::new();
        let mut user = Message::user_with_images(
            "check screenshot",
            vec![jeikcode_kernel::message::ImageContent {
                media_type: "image/png".into(),
                data: "USERIMG".into(),
                origin: None,
            }],
        );
        user.id = Some("u-1".into());
        convo.push(user);
        hook.turn_start(&mut convo).await;

        let mut assistant = Message::assistant("calling tool", Vec::new());
        assistant.id = Some("a-1".into());
        convo.push(assistant);
        convo.push(Message::tool_result("call-1", "ok", false));
        convo.push(Message::synthetic_user_with_images(
            "[Images returned by the tool calls above are attached for you to view.]",
            vec![jeikcode_kernel::message::ImageContent {
                media_type: "image/png".into(),
                data: "SYNTHIMG".into(),
                origin: None,
            }],
        ));

        let ctx = TurnCtx {
            turn_id: 1,
            ..Default::default()
        };
        // First checkpoint runs with prompt_flushed_to_ledger == false; the synthetic
        // image note must still stay out of display.jsonl while the real user image remains.
        hook.on_turn_checkpoint(&convo, &ctx).await;

        let (_, rows) = mgr.read_display("s-img").unwrap().unwrap();
        assert!(rows
            .iter()
            .any(|row| row.role == "user" && !row.synthetic && row.images.len() == 1));
        assert!(
            !rows
                .iter()
                .any(|row| row.synthetic && !row.images.is_empty()),
            "synthetic_user_with_images must never be written into display.jsonl"
        );
    }

    #[test]
    fn from_message_preserves_is_steer_when_display_text_unwraps_envelope() {
        let mut msg = Message::user("[jeikcode-steer]\n请改用严格模式");
        msg.is_steer = true;
        let rec = DisplayRecord::from_message("s-steer", std::path::Path::new("."), 3, 1, &msg);
        assert!(rec.is_steer);
        assert!(!rec.content.contains("[jeikcode-steer]"));
        let json = serde_json::to_string(&rec).unwrap();
        assert!(json.contains("\"is_steer\":true"));
        let parsed: DisplayRecord = serde_json::from_str(&json).unwrap();
        assert!(parsed.is_steer);
    }

    #[test]
    fn notice_rewrite_after_admitted_user_preserves_incomplete_turn_and_lands_reply() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let id = "s-b1-notice-preserve";

        let mut u1 = DisplayRecord::default();
        u1.session_id = id.into();
        u1.turn_id = 1;
        u1.role = "user".into();
        u1.id = Some("u1".into());
        u1.content = "first".into();
        let mut a1 = DisplayRecord::default();
        a1.session_id = id.into();
        a1.turn_id = 1;
        a1.index = 1;
        a1.role = "assistant".into();
        a1.id = Some("a1".into());
        a1.content = "first reply".into();
        mgr.append_display_turn(id, 1, &[u1, a1]).unwrap();

        // 回合 2 提问刚入队写盘（仅进入 admitted_prompt_ids，尚未进入 completed_prompt_ids）。
        mgr.append_display_user(id, "u2", "second", &[], Some(200))
            .unwrap()
            .unwrap();

        // 回合边界压缩通知以上一轮 a1 为锚点插入，触发 can_fast_append == false 与全表重写；
        // 重写绝不能把仍在执行的 u2 提前晋升为 completed_prompt_ids。
        mgr.upsert_display_notice_record(
            id,
            DisplayRecord {
                turn_id: 1,
                id: Some("compact-1".into()),
                event_id: Some("compact-1".into()),
                anchor_message_id: Some("a1".into()),
                content: "compacted".into(),
                ..DisplayRecord::default()
            },
        )
        .unwrap()
        .unwrap();

        let (meta_mid, _) = mgr.read_display(id).unwrap().unwrap();
        assert!(meta_mid.admitted_prompt_ids.iter().any(|k| k == "u2"));
        assert!(!meta_mid.completed_prompt_ids.iter().any(|k| k == "u2"));

        // 本轮结束落盘 u2 + a2：a2 必须成功写入，绝不能被误判重复而静默丢弃。
        let mut u2 = DisplayRecord::default();
        u2.session_id = id.into();
        u2.turn_id = 2;
        u2.role = "user".into();
        u2.id = Some("u2".into());
        u2.content = "second".into();
        let mut a2 = DisplayRecord::default();
        a2.session_id = id.into();
        a2.turn_id = 2;
        a2.index = 1;
        a2.role = "assistant".into();
        a2.id = Some("a2".into());
        a2.content = "second reply".into();
        mgr.append_display_turn(id, 2, &[u2, a2]).unwrap();

        let (meta_done, rows_done) = mgr.read_display(id).unwrap().unwrap();
        assert!(meta_done.completed_prompt_ids.iter().any(|k| k == "u2"));
        assert!(rows_done.iter().any(|r| r.id.as_deref() == Some("a2")));
    }

    #[test]
    fn read_last_non_diagnostic_anchor_id_scans_past_64kb_tool_output() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let id = "s-b1-64kb";

        let mut u1 = DisplayRecord::default();
        u1.session_id = id.into();
        u1.turn_id = 1;
        u1.role = "user".into();
        u1.id = Some("u1".into());
        u1.content = "run big".into();
        let mut a1 = DisplayRecord::default();
        a1.session_id = id.into();
        a1.turn_id = 1;
        a1.index = 1;
        a1.role = "assistant".into();
        a1.id = Some("a1".into());
        a1.content = "calling tool".into();
        let mut tool = DisplayRecord::default();
        tool.session_id = id.into();
        tool.turn_id = 1;
        tool.index = 2;
        tool.role = "tool".into();
        tool.id = Some("t1".into());
        tool.tool_call_id = Some("call_1".into());
        tool.content = "x".repeat(80 * 1024);

        mgr.rewrite_display_rows(id, &[u1, a1, tool], 1, &[1], false)
            .unwrap();

        assert_eq!(
            mgr.read_last_non_diagnostic_anchor_id(id).as_deref(),
            Some("a1")
        );
    }

    #[test]
    fn missing_display_meta_rejects_partial_log_when_prior_turns_exist() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let id = "s-b1-prior-turns";

        let mut meta = super::super::SessionMeta::new(id, dir.path().to_string_lossy(), 100);
        meta.turn_count = 3;
        mgr.write_meta(&meta).unwrap();

        let user_res = mgr
            .append_display_user(id, "u4", "turn 4", &[], Some(400))
            .unwrap();
        assert!(user_res.is_none());

        let notice_res = mgr
            .upsert_display_notice_record(
                id,
                DisplayRecord {
                    turn_id: 4,
                    id: Some("n4".into()),
                    event_id: Some("n4".into()),
                    content: "notice".into(),
                    ..DisplayRecord::default()
                },
            )
            .unwrap();
        assert!(notice_res.is_none());
        assert!(mgr.read_display(id).unwrap().is_none());
    }

    #[test]
    fn copy_display_cut_into_handles_by_message_id_and_unpersisted_tail() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let src = "s-c1-src";

        let rec = |turn_id: u64, role: &str, id: &str, origin: Option<&str>| DisplayRecord {
            v: DISPLAY_VERSION,
            session_id: src.into(),
            turn_id,
            role: role.into(),
            id: Some(id.into()),
            content: format!("{role}-{id}"),
            internal_origin: origin.map(str::to_string),
            ..DisplayRecord::default()
        };
        let mut notice = rec(1, "assistant", "n1", Some("turn_diagnostic"));
        notice.anchor_message_id = Some("a1".into());
        let rows = vec![
            rec(1, "user", "u1", Some("transcript_archive")),
            rec(1, "assistant", "a1", Some("transcript_archive")),
            notice,
            rec(2, "user", "u2", None),
            rec(2, "assistant", "a2_partial", None),
        ];
        mgr.rewrite_display_rows(src, &rows, 2, &[1], false)
            .unwrap();

        let mut mu1 = Message::user("user-u1");
        mu1.id = Some("u1".into());
        let mut ma1 = Message::assistant("assistant-a1", vec![]);
        ma1.id = Some("a1".into());
        let reconstructed = jeikcode_kernel::message::SessionSnapshot::new(vec![mu1, ma1]);

        let dst_id_cut = "s-c1-dst-id";
        let last_turn = mgr
            .copy_display_cut_into(
                &mgr,
                src,
                dst_id_cut,
                DisplayForkCut::ByMessageId {
                    target_id: "a1",
                    inclusive: true,
                },
                &reconstructed,
            )
            .unwrap()
            .unwrap();
        assert_eq!(last_turn, 1);
        let (dst_meta, dst_rows) = mgr.read_display(dst_id_cut).unwrap().unwrap();
        assert_eq!(dst_rows.len(), 3);
        assert!(dst_rows[0].internal_origin.is_none());
        assert!(dst_rows[1].internal_origin.is_none());
        assert_eq!(dst_rows[2].id.as_deref(), Some("n1"));
        assert_eq!(dst_meta.completed_turns, vec![1]);

        // 目标快照比源快照更长且末尾有尚未写入源展示日志的 u3，且包含部分流式 a2_partial：
        // BySnapshot 必须截掉 a2_partial 并补上 u3。
        let source_snap = jeikcode_kernel::message::SessionSnapshot::new(vec![
            Message::user("user-u1"),
            Message::assistant("assistant-a1", vec![]),
        ]);
        let mut mu2 = Message::user("user-u2");
        mu2.id = Some("u2".into());
        let mut mu3 = Message::user("user-u3");
        mu3.id = Some("u3".into());
        let sidebar_target = jeikcode_kernel::message::SessionSnapshot::new(vec![
            reconstructed.messages[0].clone(),
            reconstructed.messages[1].clone(),
            mu2,
            mu3,
        ]);
        let dst_snap_cut = "s-c1-dst-snap";
        let _ = mgr
            .copy_display_cut_into(
                &mgr,
                src,
                dst_snap_cut,
                DisplayForkCut::BySnapshot {
                    source_snapshot: &source_snap,
                },
                &sidebar_target,
            )
            .unwrap()
            .unwrap();
        let (_, snap_rows) = mgr.read_display(dst_snap_cut).unwrap().unwrap();
        assert!(snap_rows
            .iter()
            .all(|r| r.id.as_deref() != Some("a2_partial")));
        assert_eq!(snap_rows.last().unwrap().id.as_deref(), Some("u3"));
    }

    #[tokio::test]
    async fn display_hook_anchors_block1_block2_and_pure_system_event_wakeups() {
        use jeikcode_kernel::hook::TurnCtx;
        use jeikcode_kernel::task_coordinator::{
            SystemEventKind, SystemEventMeta, SystemEventTaskRef,
        };
        use jeikcode_kernel::tool::TaskKind;

        let dir = tempfile::tempdir().unwrap();
        let mgr = std::sync::Arc::new(SessionManager::with_root(dir.path()));
        let sid = "s-display-phase2-bp1234";
        let hook = DisplayHook::new(std::sync::Arc::clone(&mgr), sid, dir.path());
        let meta = SystemEventMeta {
            kind: SystemEventKind::TaskCompleted,
            tasks: vec![SystemEventTaskRef {
                task_id: "job_bp".into(),
                kind: TaskKind::PromotedForeground,
                pty: false,
                command: "cargo test".into(),
                exit_code: Some(0),
                duration_secs: 22,
                log_path: Some("/tmp/job_bp.log".into()),
                error_snippet: None,
                progress_summary: None,
                owner: Some("agent".into()),
                reason_code: None,
                reason_detail: None,
            }],
        };

        // 先完成第 1 轮真实提问落盘，使 display.jsonl 从 turn_id=1 起建立有效账本
        let mut convo = Conversation::default();
        let mut u1 = Message::user("first real ask");
        u1.id = Some("u-1".into());
        convo.push(u1);
        hook.turn_start(&mut convo).await;
        convo.push(Message::assistant("reply 1", vec![]));
        let ctx1 = TurnCtx {
            turn_id: 1,
            ..TurnCtx::default()
        };
        hook.turn_complete(&convo, &jeikcode_kernel::event::StopReason::Stopped, &ctx1)
            .await;

        // 断点 1 + 3：纯系统事件唤醒轮（preceded by turn 1 real user + assistant）
        let mut ev1 = Message::visible_system_event(
            "<system-event>done 1</system-event>",
            meta.clone(),
            Some("u-1".into()),
        );
        ev1.id = Some("ev-1".into());
        convo.push(ev1);

        hook.turn_start(&mut convo).await;
        convo.push(Message::assistant("ack wakeup", vec![]));
        let ctx2 = TurnCtx {
            turn_id: 2,
            ..TurnCtx::default()
        };
        hook.on_turn_checkpoint(&convo, &ctx2).await;

        // 断点 2：在 prompt_flushed_to_ledger == true 后新写入的中轮系统事件卡也必须留存
        let mut mid_ev = Message::visible_system_event(
            "<system-event>pulse</system-event>",
            meta.clone(),
            Some("u-1".into()),
        );
        mid_ev.id = Some("ev-mid".into());
        convo.push(mid_ev);
        convo.push(Message::assistant("after mid pulse", vec![]));
        hook.turn_complete(&convo, &jeikcode_kernel::event::StopReason::Stopped, &ctx2)
            .await;

        let (disp_meta, rows) = mgr.read_display(sid).unwrap().unwrap();
        let turn2_rows: Vec<_> = rows.iter().filter(|r| r.turn_id == 2).collect();
        assert!(turn2_rows.iter().any(|r| r.id.as_deref() == Some("ev-1")));
        assert!(turn2_rows.iter().any(|r| r.id.as_deref() == Some("ev-mid")));
        assert!(
            turn2_rows.iter().all(|r| r.id.as_deref() != Some("u-1")),
            "pure system_event wakeup must not drag prior turn u-1 into turn 2 slice: {turn2_rows:?}"
        );
        assert!(
            disp_meta.admitted_prompt_ids.contains(&"u-1".to_string())
                && disp_meta.admitted_prompt_ids.contains(&"ev-1".to_string())
                && disp_meta
                    .admitted_prompt_ids
                    .contains(&"ev-mid".to_string()),
            "admitted_prompt_ids={:?}",
            disp_meta.admitted_prompt_ids
        );

        // 断点 3 回归：紧接第二轮纯系统事件唤醒 ev-2（与 turn 2 共用同一个 u-1 历史前置），不得被误跳
        let mut ev2 = Message::visible_system_event(
            "<system-event>done 2</system-event>",
            meta.clone(),
            Some("u-1".into()),
        );
        ev2.id = Some("ev-2".into());
        convo.push(ev2);
        hook.turn_start(&mut convo).await;
        convo.push(Message::assistant("ack wakeup 2", vec![]));
        let ctx2b = TurnCtx {
            turn_id: 3,
            ..TurnCtx::default()
        };
        hook.turn_complete(&convo, &jeikcode_kernel::event::StopReason::Stopped, &ctx2b)
            .await;
        let (_, rows_after_ev2) = mgr.read_display(sid).unwrap().unwrap();
        assert!(
            rows_after_ev2
                .iter()
                .any(|r| r.id.as_deref() == Some("ev-2")),
            "second pure system_event wakeup must not be skipped"
        );

        // 断点 4：前置 Block 1 + 用户 Block 2 在 Cancel 后，Block 1 原样落盘而 Block 2 落为 transcript_archive
        let mut block1 = Message::visible_system_event(
            "<system-event>stopped task</system-event>",
            meta,
            Some("u-1".into()),
        );
        block1.id = Some("ev-block1".into());
        convo.push(block1);
        let rollback_len = convo.messages.len();
        let mut block2 = Message::user("cancelled ask");
        block2.id = Some("u-cancel".into());
        convo.push(block2);

        hook.turn_start(&mut convo).await;
        convo.messages.truncate(rollback_len); // 模拟 kernel finish_cancelled 只回滚 Block 2
        let ctx3 = TurnCtx {
            turn_id: 4,
            ..TurnCtx::default()
        };
        hook.turn_complete(
            &convo,
            &jeikcode_kernel::event::StopReason::Cancelled,
            &ctx3,
        )
        .await;

        let (_, rows_after) = mgr.read_display(sid).unwrap().unwrap();
        let b1 = rows_after
            .iter()
            .find(|r| r.id.as_deref() == Some("ev-block1"))
            .expect("consumed Block 1 must remain in display.jsonl after Cancel");
        assert!(b1.system_event.is_some());
        assert!(b1.internal_origin.is_none());
        let b2 = rows_after
            .iter()
            .find(|r| r.id.as_deref() == Some("u-cancel"))
            .expect("cancelled Block 2 must remain in display.jsonl as transcript_archive");
        assert_eq!(b2.internal_origin.as_deref(), Some("transcript_archive"));

        // 断点 5：连续双卡批次系统事件唤醒（异类事件同回合下发）两卡均完整落盘
        let mut batch_1 = Message::visible_system_event(
            "<system-event>failed task</system-event>",
            SystemEventMeta {
                kind: SystemEventKind::TaskFailed,
                tasks: Vec::new(),
            },
            Some("u-1".into()),
        );
        batch_1.id = Some("ev-batch-1".into());
        let mut batch_2 = Message::visible_system_event(
            "<system-event>done task</system-event>",
            SystemEventMeta {
                kind: SystemEventKind::TaskCompleted,
                tasks: Vec::new(),
            },
            Some("u-1".into()),
        );
        batch_2.id = Some("ev-batch-2".into());
        convo.push(batch_1);
        convo.push(batch_2);
        hook.turn_start(&mut convo).await;
        convo.push(Message::assistant("ack batch", vec![]));
        let ctx4 = TurnCtx {
            turn_id: 5,
            ..TurnCtx::default()
        };
        hook.turn_complete(&convo, &jeikcode_kernel::event::StopReason::Stopped, &ctx4)
            .await;

        let (_, rows_batch) = mgr.read_display(sid).unwrap().unwrap();
        assert!(
            rows_batch
                .iter()
                .any(|r| r.id.as_deref() == Some("ev-batch-1")),
            "first system_event of a batched wakeup must persist to display.jsonl"
        );
        assert!(
            rows_batch
                .iter()
                .any(|r| r.id.as_deref() == Some("ev-batch-2")),
            "second system_event of a batched wakeup must persist to display.jsonl"
        );
    }
}
