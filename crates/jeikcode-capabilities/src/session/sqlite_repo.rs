//! Stage 5A sharded SQLite session repository enforcing all six concurrency invariants:
//!
//! 1. Zero cross-session leakage (`session_id` key prefix + `generation` fencing epoch).
//! 2. Strict monotonic ordering (`next_seq` assigned inside `BEGIN IMMEDIATE`, zero clock sorting).
//! 3. Idempotent appends (`UNIQUE(session_id, client_input_id)` deduplication before seq alloc).
//! 4. Write-ahead blob refs (blob bytes + `blob_refs` committed before referencing `blob:<sha>`).
//! 5. Keyset cursor pagination + external-content FTS5 `trigram` (`<3` char `LIKE` fallback).
//! 6. Group-committed streaming checkpoints (8 ms window) with strong-ACK commits for messages.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use jeikcode_kernel::message::SessionSnapshot;
use rusqlite::{params, OptionalExtension as _};
use serde::{Deserialize, Serialize};

use super::blob_store::{
    compress_zstd_bytes, decompress_zstd_bytes, BlobKind, GlobalBlobStore, IMAGE_BLOB_REF_PREFIX,
};
use super::now_ms;
use super::sqlite_engine::ShardedSqliteEngine;

pub(crate) const MAX_FTS_TOOL_OUTPUT_BYTES: usize = 16 * 1024;
const CONTEXT_SNAPSHOT_CACHE_TTL: Duration = Duration::from_secs(10);
const CONTEXT_SNAPSHOT_CACHE_MAX_ENTRIES: usize = 2;
const CONTEXT_SNAPSHOT_CACHE_MAX_BLOB_BYTES: usize = 8 * 1024 * 1024;

type SnapshotHeadStamp = (i64, i64, i64, i64);

struct CachedContextSnapshot {
    stamp: SnapshotHeadStamp,
    snapshot: SessionSnapshot,
    approx_json_bytes: usize,
    cached_at: Instant,
}

fn context_snapshot_cache_epoch() -> &'static AtomicU64 {
    static EPOCH: OnceLock<AtomicU64> = OnceLock::new();
    EPOCH.get_or_init(|| AtomicU64::new(0))
}

fn context_snapshot_cache() -> &'static Mutex<HashMap<(PathBuf, String), CachedContextSnapshot>> {
    static CACHE: OnceLock<Mutex<HashMap<(PathBuf, String), CachedContextSnapshot>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Non-blocking summary of the bounded in-memory context snapshot cache.
pub fn context_snapshot_cache_stats() -> serde_json::Value {
    let Ok(guard) = context_snapshot_cache().try_lock() else {
        return serde_json::json!({ "contended": true });
    };
    let total_messages: usize = guard.values().map(|v| v.snapshot.messages.len()).sum();
    let approx_bytes: u64 = guard.values().map(|v| v.approx_json_bytes as u64).sum();
    serde_json::json!({
        "entries": guard.len(),
        "total_messages": total_messages,
        "approx_json_bytes": approx_bytes,
    })
}

fn invalidate_context_snapshot_cache(data_dir: &std::path::Path, session_id: &str) {
    context_snapshot_cache_epoch().fetch_add(1, Ordering::Release);
    let mut cache = context_snapshot_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = Instant::now();
    cache.retain(|k, v| {
        now.duration_since(v.cached_at) < CONTEXT_SNAPSHOT_CACHE_TTL
            && !(k.0 == data_dir && k.1 == session_id)
    });
}

/// Evict expired context snapshots and reclaim spare map capacity when idle.
pub fn sweep_idle_context_snapshot_cache(ttl: Duration) -> usize {
    let Ok(mut cache) = context_snapshot_cache().try_lock() else {
        return 0;
    };
    let now = Instant::now();
    let before = cache.len();
    cache.retain(|_, v| now.duration_since(v.cached_at) < ttl);
    let evicted = before.saturating_sub(cache.len());
    if cache.is_empty() && cache.capacity() > 0 {
        cache.shrink_to_fit();
    }
    evicted
}

static SQLITE_CATALOG_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[inline]
fn bump_sqlite_catalog_epoch() {
    SQLITE_CATALOG_EPOCH.fetch_add(1, Ordering::Release);
}

#[inline]
fn doc_kind_uses_chunks(doc_kind: &str) -> bool {
    matches!(doc_kind, "display_log" | "transcript")
}

struct PreparedSnapshotBlob {
    cache_epoch: i64,
    turn_counter: i64,
    request_counter: i64,
    payload_blob: Vec<u8>,
}

/// Outcome returned by [`SqliteSessionStore::update_session_doc_atomic`].
#[derive(Clone, Debug)]
pub enum SessionDocMutation {
    Keep,
    Set(Vec<u8>),
    Delete,
}

fn io_err(err: impl ToString) -> io::Error {
    io::Error::other(err.to_string())
}

#[inline]
fn record_doc_trace(
    op: &str,
    doc_kind: &str,
    session_id: &str,
    bytes: u64,
    start: Option<std::time::Instant>,
) {
    if let Some(start) = start {
        super::perf_trace::record_op(
            &format!("{op}:{doc_kind}"),
            Some(session_id),
            bytes,
            start.elapsed().as_secs_f64() * 1000.0,
        );
    }
}

fn invalidate_doc_caches(data_dir: &std::path::Path, session_id: &str, doc_kind: &str) {
    match doc_kind {
        "inputs" => super::inputs::invalidate_sqlite_cache(data_dir, session_id),
        "snapshot_inflight" => super::manager::invalidate_inflight_cache_for_session(session_id),
        _ => {}
    }
}

fn load_session_doc_in_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    doc_kind: &str,
) -> io::Result<Option<Vec<u8>>> {
    let row: Option<(Vec<u8>, i64)> = conn
        .query_row(
            "SELECT payload_blob, raw_len FROM session_docs
             WHERE session_id = ?1 AND doc_kind = ?2",
            params![session_id, doc_kind],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(io_err)?;
    let Some((blob, raw_len)) = row else {
        return Ok(None);
    };
    if !blob.is_empty() || raw_len <= 0 {
        return Ok(Some(decompress_zstd_bytes(&blob)?));
    }
    let mut out = Vec::with_capacity(raw_len.max(0) as usize);
    let mut stmt = conn
        .prepare(
            "SELECT payload FROM session_doc_chunks
             WHERE session_id = ?1 AND doc_kind = ?2
             ORDER BY chunk_idx ASC",
        )
        .map_err(io_err)?;
    let rows = stmt
        .query_map(params![session_id, doc_kind], |r| r.get::<_, Vec<u8>>(0))
        .map_err(io_err)?;
    for chunk in rows {
        out.extend_from_slice(&chunk.map_err(io_err)?);
    }
    Ok(Some(out))
}

fn load_session_doc_from_offset_in_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    doc_kind: &str,
    byte_offset: u64,
) -> io::Result<Option<Vec<u8>>> {
    let Some(sql_offset) = byte_offset
        .checked_add(1)
        .and_then(|v| i64::try_from(v).ok())
    else {
        return Ok(None);
    };
    let magic = super::blob_store::BLOB_ZSTD_MAGIC;
    let magic_len = magic.len() as i64;
    let hdr_len = super::blob_store::BLOB_ZSTD_HEADER_LEN as i64;
    // Slice uncompressed single-row blobs inside SQLite via `substr()` so tail reads
    // never copy multi-megabyte `display_log` payloads into Rust heap just to discard the prefix.
    let row: Option<(Vec<u8>, i64, i64)> = conn
        .query_row(
            "SELECT
                 CASE
                     WHEN length(payload_blob) = 0 THEN payload_blob
                     WHEN length(payload_blob) >= ?3 AND substr(payload_blob, 1, ?4) = ?5
                         THEN payload_blob
                     ELSE substr(payload_blob, ?6)
                 END,
                 raw_len,
                 CASE
                     WHEN length(payload_blob) >= ?3 AND substr(payload_blob, 1, ?4) = ?5
                         THEN 1
                     ELSE 0
                 END
             FROM session_docs
             WHERE session_id = ?1 AND doc_kind = ?2",
            params![session_id, doc_kind, hdr_len, magic_len, magic, sql_offset],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(io_err)?;
    let Some((blob, raw_len, is_zstd)) = row else {
        return Ok(None);
    };
    let total = raw_len.max(0) as u64;
    if is_zstd != 0 {
        let decoded = decompress_zstd_bytes(&blob)?;
        let off = match usize::try_from(byte_offset) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        return Ok(decoded.get(off..).map(|slice| slice.to_vec()));
    }
    if !(blob.is_empty() && raw_len > 0 && byte_offset < total) {
        if byte_offset > total {
            return Ok(None);
        }
        if byte_offset == total {
            return Ok(Some(Vec::new()));
        }
        return Ok(Some(blob));
    }
    let start_idx: Option<i64> = conn
        .query_row(
            "SELECT chunk_idx FROM session_doc_chunks
             WHERE session_id = ?1 AND doc_kind = ?2 AND byte_offset <= ?3
             ORDER BY byte_offset DESC
             LIMIT 1",
            params![session_id, doc_kind, byte_offset as i64],
            |r| r.get(0),
        )
        .optional()
        .map_err(io_err)?;
    let Some(start_idx) = start_idx else {
        return Ok(None);
    };
    let mut out = Vec::with_capacity((total - byte_offset) as usize);
    let mut stmt = conn
        .prepare(
            "SELECT byte_offset, payload FROM session_doc_chunks
             WHERE session_id = ?1 AND doc_kind = ?2 AND chunk_idx >= ?3
             ORDER BY chunk_idx ASC",
        )
        .map_err(io_err)?;
    let mut rows = stmt
        .query_map(params![session_id, doc_kind, start_idx], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .map_err(io_err)?;
    if let Some(first) = rows.next() {
        let (chunk_off, payload) = first.map_err(io_err)?;
        let rel = match byte_offset
            .checked_sub(chunk_off.max(0) as u64)
            .and_then(|v| usize::try_from(v).ok())
        {
            Some(v) => v,
            None => return Ok(None),
        };
        let Some(slice) = payload.get(rel..) else {
            return Ok(None);
        };
        out.extend_from_slice(slice);
    }
    for row in rows {
        let (_, payload) = row.map_err(io_err)?;
        out.extend_from_slice(&payload);
    }
    Ok(Some(out))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SqliteSessionSummary {
    pub id: String,
    pub shard_id: usize,
    pub project_bucket: String,
    pub working_dir: String,
    pub name: String,
    pub origin: String,
    pub parent_id: Option<String>,
    pub turn_count: u64,
    pub message_count: u64,
    pub has_error: bool,
    pub generation: u64,
    pub created_at_ms: u64,
    pub last_sent_at_ms: u64,
    pub updated_at_ms: u64,
}

/// Optional display/grouping fields mirrored into `catalog.db` (`kv_state` namespace
/// `catalog_ext`) so cold catalog listings never need to open shard DBs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct CatalogExtMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fork_root_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thinking_budget: Option<u32>,
}

/// Catalog listing row loaded strictly from `catalog.db` without touching any shard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogSessionRow {
    pub id: String,
    pub project_bucket: String,
    pub working_dir: String,
    pub name: String,
    pub origin: String,
    pub preferred_model: Option<String>,
    pub approval_mode: Option<String>,
    pub turn_count: u64,
    pub message_count: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub fork_root_id: Option<String>,
    pub reasoning_effort: Option<String>,
    pub thinking_budget: Option<u32>,
}

fn catalog_ext_from_meta_json(meta_json: &str) -> Option<CatalogExtMeta> {
    let val: serde_json::Value = serde_json::from_str(meta_json).ok()?;
    let fork_root_id = val.get("fork_info").and_then(|f| {
        let independent = f
            .get("independent")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if independent {
            None
        } else {
            f.get("root_id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        }
    });
    let reasoning_effort = val
        .get("reasoning_effort")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let thinking_budget = val
        .get("thinking_budget")
        .and_then(serde_json::Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());
    if fork_root_id.is_none() && reasoning_effort.is_none() && thinking_budget.is_none() {
        None
    } else {
        Some(CatalogExtMeta {
            fork_root_id,
            reasoning_effort,
            thinking_budget,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewTimelinePart {
    pub part_id: String,
    pub part_kind: String,
    pub call_id: Option<String>,
    pub event_id: Option<String>,
    pub image_media_type: Option<String>,
    pub image_base64: Option<String>,
    pub blob_sha256: Option<String>,
    pub payload_json: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewTimelineItem {
    pub id: String,
    pub session_id: String,
    pub expected_generation: u64,
    pub turn_id: u64,
    pub role: String,
    pub item_kind: String,
    pub audience: String,
    pub synthetic: bool,
    pub is_root_turn: bool,
    pub client_input_id: Option<String>,
    pub content_text: String,
    pub reasoning_text: Option<String>,
    pub tool_name: Option<String>,
    pub tool_args_idx: Option<String>,
    pub tool_output_idx: Option<String>,
    pub stop_reason: Option<String>,
    pub is_error: bool,
    pub elapsed_ms: Option<u64>,
    pub notice_kind: Option<String>,
    pub severity: Option<String>,
    pub created_at_ms: u64,
    pub parts: Vec<NewTimelinePart>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredTimelinePart {
    pub part_id: String,
    pub part_order: u32,
    pub part_kind: String,
    pub call_id: Option<String>,
    pub event_id: Option<String>,
    pub blob_sha256: Option<String>,
    pub payload_json: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredTimelineItem {
    pub id: String,
    pub session_id: String,
    pub seq: u64,
    pub turn_id: u64,
    pub role: String,
    pub item_kind: String,
    pub audience: String,
    pub is_root_turn: bool,
    pub client_input_id: Option<String>,
    pub content_text: String,
    pub reasoning_text: Option<String>,
    pub tool_name: Option<String>,
    pub is_error: bool,
    pub created_at_ms: u64,
    pub parts: Vec<StoredTimelinePart>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineSearchHit {
    pub session_id: String,
    pub item_id: String,
    pub seq: u64,
    pub turn_id: u64,
    pub role: String,
    pub content_text: String,
    pub created_at_ms: u64,
}

pub(crate) fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// High-level sharded repository combining `ShardedSqliteEngine` and autonomous `GlobalBlobStore`.
/// Extracted scalar fields required to keep SQLite `timeline_items` / FTS5 in sync
/// without re-parsing the full serialized `display_log` JSONL bytes.
pub(crate) struct TimelineIndexRow {
    pub id: Option<String>,
    pub turn_id: u64,
    pub index: u32,
    pub role: String,
    pub content: String,
    pub reasoning: Option<String>,
    pub tool_name: Option<String>,
    pub tool_args: Option<String>,
    pub tool_output_idx: Option<String>,
    pub synthetic: bool,
    pub is_steer: bool,
    pub is_error: bool,
    pub elapsed_ms: Option<u64>,
    pub notice_kind: Option<String>,
    pub severity: Option<String>,
    pub created_at: u64,
}

impl TimelineIndexRow {
    pub(crate) fn from_display_record(rec: &super::display::DisplayRecord) -> Self {
        let tool_name = (!rec.tool_calls.is_empty()).then(|| {
            rec.tool_calls
                .iter()
                .map(|tc| tc.name.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        });
        let tool_args = (!rec.tool_calls.is_empty()).then(|| {
            rec.tool_calls
                .iter()
                .map(|tc| tc.arguments.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        });
        let tool_output_idx = (rec.role == "tool" && !rec.content.is_empty())
            .then(|| rec.content.chars().take(1024).collect::<String>());
        let notice_kind = rec
            .notice_kind
            .as_ref()
            .and_then(|v| serde_json::to_value(v).ok())
            .and_then(|v| v.as_str().map(str::to_string));
        let severity = rec
            .severity
            .as_ref()
            .and_then(|v| serde_json::to_value(v).ok())
            .and_then(|v| v.as_str().map(str::to_string));
        Self {
            id: rec.id.clone(),
            turn_id: rec.turn_id,
            index: rec.index,
            role: rec.role.clone(),
            content: rec.content.clone(),
            reasoning: rec.reasoning.clone(),
            tool_name,
            tool_args,
            tool_output_idx,
            synthetic: rec.synthetic,
            is_steer: rec.is_steer,
            is_error: rec.is_error,
            elapsed_ms: rec.elapsed_ms,
            notice_kind,
            severity,
            created_at: rec.created_at.unwrap_or(0),
        }
    }
}

pub struct SqliteSessionStore {
    engine: Arc<ShardedSqliteEngine>,
    blobs: Arc<GlobalBlobStore>,
}

impl SqliteSessionStore {
    pub fn new(engine: Arc<ShardedSqliteEngine>, blobs: Arc<GlobalBlobStore>) -> Self {
        Self { engine, blobs }
    }

    pub fn open_shared(data_dir: &std::path::Path) -> io::Result<Self> {
        let engine = ShardedSqliteEngine::open_shared(data_dir)?;
        let blobs = GlobalBlobStore::open_shared(data_dir.join("blobs"))?;
        Ok(Self { engine, blobs })
    }

    pub fn engine(&self) -> &Arc<ShardedSqliteEngine> {
        &self.engine
    }

    pub fn blobs(&self) -> &Arc<GlobalBlobStore> {
        &self.blobs
    }

    /// Create or upsert a session across its assigned shard head and global `catalog.db`.
    pub fn create_or_upsert_session(&self, summary: &SqliteSessionSummary) -> io::Result<()> {
        let shard_idx = self.engine.shard_idx(&summary.id);
        let sid = summary.id.clone();
        let gen = summary.generation.max(1) as i64;
        let ts = summary.updated_at_ms as i64;
        let meta_json = serde_json::to_string(summary).map_err(io_err)?;
        self.engine
            .shard_at(shard_idx)?
            .write_immediate(move |tx| {
                tx.execute(
                    "INSERT INTO session_heads (id, generation, next_seq, meta_json, updated_at_ms)
                 VALUES (?1, ?2, 1, ?3, ?4)
                 ON CONFLICT(id) DO UPDATE SET
                     generation = MAX(session_heads.generation, excluded.generation),
                     meta_json = excluded.meta_json,
                     updated_at_ms = excluded.updated_at_ms",
                    params![sid, gen, meta_json, ts],
                )
                .map_err(io_err)?;
                Ok(())
            })?;

        let s = summary.clone();
        self.engine.catalog.write_immediate(move |tx| {
            tx.execute(
                "INSERT INTO sessions (
                     id, shard_id, project_bucket, working_dir, name, origin, parent_id,
                     turn_count, message_count, has_error, generation,
                     created_at_ms, last_sent_at_ms, updated_at_ms, deleted_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, NULL)
                 ON CONFLICT(id) DO UPDATE SET
                     name = excluded.name,
                     turn_count = excluded.turn_count,
                     message_count = excluded.message_count,
                     has_error = excluded.has_error,
                     generation = MAX(sessions.generation, excluded.generation),
                     last_sent_at_ms = MAX(sessions.last_sent_at_ms, excluded.last_sent_at_ms),
                     updated_at_ms = excluded.updated_at_ms,
                     deleted_at_ms = NULL",
                params![
                    s.id,
                    shard_idx as i64,
                    s.project_bucket,
                    s.working_dir,
                    s.name,
                    s.origin,
                    s.parent_id,
                    s.turn_count as i64,
                    s.message_count as i64,
                    i64::from(s.has_error),
                    s.generation.max(1) as i64,
                    s.created_at_ms as i64,
                    s.last_sent_at_ms as i64,
                    s.updated_at_ms as i64,
                ],
            )
            .map_err(io_err)?;
            Ok(())
        })?;
        bump_sqlite_catalog_epoch();
        Ok(())
    }

    /// Append one item with write-ahead blob storage, fencing `generation` verification,
    /// `client_input_id` idempotency, and DB-allocated monotonic `seq`.
    pub fn append_timeline_item(&self, item: &NewTimelineItem) -> io::Result<u64> {
        // Invariant 4: always persist blob bytes + `blob_refs` BEFORE referencing inside SQLite.
        type ResolvedPart = (
            u32,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        let mut resolved_parts: Vec<ResolvedPart> = Vec::with_capacity(item.parts.len());
        let mut pinned_shas: Vec<String> = Vec::new();
        for (order, part) in item.parts.iter().enumerate() {
            let mut sha = part.blob_sha256.clone();
            if sha.is_none() {
                if let Some(b64) = part.image_base64.as_deref() {
                    if !b64.is_empty() && !b64.starts_with(IMAGE_BLOB_REF_PREFIX) {
                        let raw = base64::engine::general_purpose::STANDARD
                            .decode(b64)
                            .map_err(io_err)?;
                        let digest = self.blobs.put_typed_pinned(
                            &raw,
                            BlobKind::Image,
                            part.image_media_type.as_deref(),
                            true,
                        )?;
                        pinned_shas.push(digest.clone());
                        sha = Some(digest);
                    }
                }
            } else if let Some(existing_sha) = &sha {
                pinned_shas.push(existing_sha.clone());
            }
            resolved_parts.push((
                order as u32,
                part.part_id.clone(),
                part.call_id.clone(),
                part.event_id.clone(),
                sha,
                part.payload_json.clone(),
            ));
        }
        if !pinned_shas.is_empty() {
            self.blobs
                .record_refs("session", &item.session_id, &pinned_shas);
        }

        let item_w = item.clone();
        let part_kinds: Vec<String> = item.parts.iter().map(|p| p.part_kind.clone()).collect();
        let seq = self
            .engine
            .shard(&item.session_id)?
            .write_immediate(move |tx| {
                // Invariant 3: idempotency check BEFORE incrementing `next_seq`.
                if let Some(cid) = item_w.client_input_id.as_deref() {
                    let existing: Option<i64> = tx
                        .query_row(
                            "SELECT seq FROM timeline_items
                         WHERE session_id = ?1 AND client_input_id = ?2",
                            params![item_w.session_id, cid],
                            |row| row.get(0),
                        )
                        .ok();
                    if let Some(seq) = existing {
                        return Ok(seq.max(0) as u64);
                    }
                }

                // Invariant 1 + 2: fencing generation check + atomic monotonic seq allocation.
                let allocated: i64 = tx
                    .query_row(
                        "UPDATE session_heads
                     SET next_seq = next_seq + 1,
                         updated_at_ms = MAX(updated_at_ms, ?3)
                     WHERE id = ?1 AND generation = ?2
                     RETURNING next_seq - 1",
                        params![
                            item_w.session_id,
                            item_w.expected_generation.max(1) as i64,
                            item_w.created_at_ms as i64,
                        ],
                        |row| row.get(0),
                    )
                    .map_err(|e| match e {
                        rusqlite::Error::QueryReturnedNoRows => {
                            io_err("fencing generation mismatch or session deleted")
                        }
                        other => io_err(other),
                    })?;

                let out_idx = item_w
                    .tool_output_idx
                    .as_deref()
                    .map(|s| truncate_utf8(s, MAX_FTS_TOOL_OUTPUT_BYTES));
                tx.execute(
                    "INSERT INTO timeline_items (
                     id, session_id, seq, turn_id, role, item_kind, audience, synthetic,
                     is_root_turn, client_input_id, content_text, reasoning_text, tool_name,
                     tool_args_idx, tool_output_idx, stop_reason, is_error, elapsed_ms,
                     notice_kind, severity, created_at_ms
                 ) VALUES (
                     ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                     ?17, ?18, ?19, ?20, ?21
                 )",
                    params![
                        item_w.id,
                        item_w.session_id,
                        allocated,
                        item_w.turn_id as i64,
                        item_w.role,
                        item_w.item_kind,
                        item_w.audience,
                        i64::from(item_w.synthetic),
                        i64::from(item_w.is_root_turn),
                        item_w.client_input_id,
                        item_w.content_text,
                        item_w.reasoning_text,
                        item_w.tool_name,
                        item_w.tool_args_idx,
                        out_idx,
                        item_w.stop_reason,
                        i64::from(item_w.is_error),
                        item_w.elapsed_ms.map(|v| v as i64),
                        item_w.notice_kind,
                        item_w.severity,
                        item_w.created_at_ms as i64,
                    ],
                )
                .map_err(io_err)?;

                for ((order, part_id, call_id, event_id, blob_sha, payload), kind) in
                    resolved_parts.into_iter().zip(part_kinds.into_iter())
                {
                    tx.execute(
                        "INSERT INTO timeline_parts (
                         part_id, session_id, item_id, part_order, part_kind,
                         call_id, event_id, blob_sha256, payload_json, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                        params![
                            part_id,
                            item_w.session_id,
                            item_w.id,
                            i64::from(order),
                            kind,
                            call_id,
                            event_id,
                            blob_sha,
                            payload,
                            item_w.created_at_ms as i64,
                        ],
                    )
                    .map_err(io_err)?;
                }
                Ok(allocated.max(0) as u64)
            })?;

        let sid = item.session_id.clone();
        let ts = item.created_at_ms as i64;
        let is_user = item.role == "user";
        let is_err = i64::from(item.is_error);
        let _ = self.engine.catalog.write_group_async(move |tx| {
            let sql = if is_user {
                "UPDATE sessions
                 SET message_count = message_count + 1,
                     has_error = MAX(has_error, ?3),
                     last_sent_at_ms = MAX(last_sent_at_ms, ?2),
                     updated_at_ms = MAX(updated_at_ms, ?2)
                 WHERE id = ?1"
            } else {
                "UPDATE sessions
                 SET message_count = message_count + 1,
                     has_error = MAX(has_error, ?3),
                     updated_at_ms = MAX(updated_at_ms, ?2)
                 WHERE id = ?1"
            };
            tx.execute(sql, params![sid, ts, is_err])
                .map(|_| ())
                .map_err(io_err)?;
            bump_sqlite_catalog_epoch();
            Ok(())
        });
        Ok(seq)
    }

    /// Group-committed streaming checkpoint (flushed within 8 ms, never blocks turn tokens).
    pub fn upsert_stream_checkpoint(
        &self,
        session_id: &str,
        turn_id: u64,
        seq_anchor: u64,
        partial_bytes: &[u8],
    ) -> io::Result<()> {
        let sid = session_id.to_string();
        let blob = compress_zstd_bytes(partial_bytes);
        let ts = now_ms().max(0);
        self.engine.shard(session_id)?.write_group_async(move |tx| {
            tx.execute(
                "INSERT INTO stream_checkpoints (
                     session_id, turn_id, seq_anchor, partial_blob, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(session_id) DO UPDATE SET
                     turn_id = excluded.turn_id,
                     seq_anchor = excluded.seq_anchor,
                     partial_blob = excluded.partial_blob,
                     updated_at_ms = excluded.updated_at_ms",
                params![sid, turn_id as i64, seq_anchor as i64, blob, ts],
            )
            .map(|_| ())
            .map_err(io_err)
        })
    }

    /// Keyset cursor read in strict ascending `seq` order (`before_seq = None` reads newest page).
    pub fn read_timeline_page(
        &self,
        session_id: &str,
        before_seq: Option<u64>,
        limit: usize,
    ) -> io::Result<Vec<StoredTimelineItem>> {
        let cap = limit.clamp(1, 500) as i64;
        let upper = before_seq.map(|s| s as i64).unwrap_or(i64::MAX);
        self.engine.shard(session_id)?.with_reader(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, session_id, seq, turn_id, role, item_kind, audience,
                            is_root_turn, client_input_id, content_text, reasoning_text,
                            tool_name, is_error, created_at_ms
                     FROM timeline_items
                     WHERE session_id = ?1 AND seq < ?2
                     ORDER BY seq DESC
                     LIMIT ?3",
                )
                .map_err(io_err)?;
            let mut items: Vec<StoredTimelineItem> = stmt
                .query_map(params![session_id, upper, cap], |row| {
                    Ok(StoredTimelineItem {
                        id: row.get(0)?,
                        session_id: row.get(1)?,
                        seq: row.get::<_, i64>(2)?.max(0) as u64,
                        turn_id: row.get::<_, i64>(3)?.max(0) as u64,
                        role: row.get(4)?,
                        item_kind: row.get(5)?,
                        audience: row.get(6)?,
                        is_root_turn: row.get::<_, i64>(7)? != 0,
                        client_input_id: row.get(8)?,
                        content_text: row.get(9)?,
                        reasoning_text: row.get(10)?,
                        tool_name: row.get(11)?,
                        is_error: row.get::<_, i64>(12)? != 0,
                        created_at_ms: row.get::<_, i64>(13)?.max(0) as u64,
                        parts: Vec::new(),
                    })
                })
                .map_err(io_err)?
                .flatten()
                .collect();
            items.reverse();
            for item in &mut items {
                let mut pstmt = conn
                    .prepare(
                        "SELECT part_id, part_order, part_kind, call_id, event_id,
                                blob_sha256, payload_json
                         FROM timeline_parts
                         WHERE item_id = ?1
                         ORDER BY part_order ASC",
                    )
                    .map_err(io_err)?;
                item.parts = pstmt
                    .query_map(params![item.id], |row| {
                        Ok(StoredTimelinePart {
                            part_id: row.get(0)?,
                            part_order: row.get::<_, i64>(1)?.max(0) as u32,
                            part_kind: row.get(2)?,
                            call_id: row.get(3)?,
                            event_id: row.get(4)?,
                            blob_sha256: row.get(5)?,
                            payload_json: row.get(6)?,
                        })
                    })
                    .map_err(io_err)?
                    .flatten()
                    .collect();
            }
            Ok(items)
        })
    }

    /// Atomically truncate items after `keep_through_seq` and bump `generation` + `cache_epoch`.
    pub fn truncate_after_seq(&self, session_id: &str, keep_through_seq: u64) -> io::Result<u64> {
        let sid = session_id.to_string();
        let ts = now_ms().max(0);
        let new_gen = self.engine.shard(session_id)?.write_immediate(move |tx| {
            tx.execute(
                "DELETE FROM timeline_items WHERE session_id = ?1 AND seq > ?2",
                params![sid, keep_through_seq as i64],
            )
            .map_err(io_err)?;
            tx.execute(
                "DELETE FROM stream_checkpoints WHERE session_id = ?1",
                params![sid],
            )
            .map_err(io_err)?;
            let gen: i64 = tx
                .query_row(
                    "UPDATE session_heads
                     SET generation = generation + 1,
                         cache_epoch = cache_epoch + 1,
                         next_seq = ?2,
                         updated_at_ms = ?3
                     WHERE id = ?1
                     RETURNING generation",
                    params![sid, keep_through_seq.saturating_add(1) as i64, ts],
                    |row| row.get(0),
                )
                .map_err(io_err)?;
            Ok(gen.max(0) as u64)
        })?;
        let sid_cat = session_id.to_string();
        self.engine.catalog.write_immediate(move |tx| {
            tx.execute(
                "UPDATE sessions SET generation = ?2, updated_at_ms = ?3 WHERE id = ?1",
                params![sid_cat, new_gen as i64, ts],
            )
            .map_err(io_err)?;
            Ok(())
        })?;
        bump_sqlite_catalog_epoch();
        Ok(new_gen)
    }

    fn prepare_snapshot_blob(
        &self,
        session_id: &str,
        snap: &SessionSnapshot,
    ) -> io::Result<PreparedSnapshotBlob> {
        let dehydrated = self.blobs.dehydrate_messages_images(&snap.messages);
        let slice = dehydrated.as_ref();
        self.blobs
            .record_image_refs_from_messages("session", session_id, slice);
        let payload_json = if matches!(dehydrated, std::borrow::Cow::Owned(_)) {
            let mut cloned = snap.clone();
            cloned.messages = dehydrated.into_owned();
            serde_json::to_vec(&cloned).map_err(io_err)?
        } else {
            serde_json::to_vec(snap).map_err(io_err)?
        };
        Ok(PreparedSnapshotBlob {
            cache_epoch: snap.cache_epoch as i64,
            turn_counter: snap.turn_counter as i64,
            request_counter: snap.request_counter as i64,
            payload_blob: compress_zstd_bytes(&payload_json),
        })
    }

    pub fn save_context_snapshot(
        &self,
        session_id: &str,
        snap: &SessionSnapshot,
    ) -> io::Result<()> {
        let trace_start = super::perf_trace::perf_trace_enabled().then(std::time::Instant::now);
        let prepared = self.prepare_snapshot_blob(session_id, snap)?;
        let blob_bytes = prepared.payload_blob.len() as u64;
        let sid = session_id.to_string();
        let ts = now_ms().max(0);
        let res = self.engine.shard(session_id)?.write_immediate(move |tx| {
            let updated = tx
                .execute(
                    "UPDATE session_heads
                     SET cache_epoch = ?2,
                         turn_counter = ?3,
                         request_counter = ?4,
                         updated_at_ms = ?5
                     WHERE id = ?1",
                    params![
                        sid,
                        prepared.cache_epoch,
                        prepared.turn_counter,
                        prepared.request_counter,
                        ts,
                    ],
                )
                .map_err(io_err)?;
            if updated == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("session head missing for snapshot save: {sid}"),
                ));
            }
            tx.execute(
                "INSERT INTO context_snapshots (session_id, cache_epoch, payload_blob, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(session_id) DO UPDATE SET
                     cache_epoch = excluded.cache_epoch,
                     payload_blob = excluded.payload_blob,
                     updated_at_ms = excluded.updated_at_ms",
                params![sid, prepared.cache_epoch, prepared.payload_blob, ts],
            )
            .map_err(io_err)?;
            Ok(())
        });
        if res.is_ok() {
            invalidate_context_snapshot_cache(self.engine.data_dir(), session_id);
        }
        if let Some(start) = trace_start {
            super::perf_trace::record_op(
                "snapshot_write",
                Some(session_id),
                if res.is_ok() { blob_bytes } else { 0 },
                start.elapsed().as_secs_f64() * 1000.0,
            );
        }
        res
    }

    pub fn load_context_snapshot(&self, session_id: &str) -> io::Result<Option<SessionSnapshot>> {
        let trace_start = super::perf_trace::perf_trace_enabled().then(std::time::Instant::now);
        let head_stamp: Option<SnapshotHeadStamp> =
            self.engine.shard(session_id)?.with_reader(|conn| {
                conn.query_row(
                    "SELECT cache_epoch, turn_counter, request_counter, updated_at_ms
                     FROM session_heads WHERE id = ?1",
                    params![session_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()
                .map_err(io_err)
            })?;
        let cache_key = (self.engine.data_dir().to_path_buf(), session_id.to_string());
        if let Some(stamp) = head_stamp {
            let now = Instant::now();
            let mut cache = context_snapshot_cache()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            cache.retain(|_, v| now.duration_since(v.cached_at) < CONTEXT_SNAPSHOT_CACHE_TTL);
            if let Some(entry) = cache.get(&cache_key) {
                if entry.stamp == stamp {
                    let cloned = entry.snapshot.clone();
                    drop(cache);
                    if let Some(start) = trace_start {
                        super::perf_trace::record_op(
                            "snapshot_read:hit",
                            Some(session_id),
                            0,
                            start.elapsed().as_secs_f64() * 1000.0,
                        );
                    }
                    return Ok(Some(cloned));
                }
            }
        }
        let epoch = context_snapshot_cache_epoch().load(Ordering::Acquire);
        let blob: Option<Vec<u8>> = self.engine.shard(session_id)?.with_reader(|conn| {
            conn.query_row(
                "SELECT payload_blob FROM context_snapshots WHERE session_id = ?1",
                params![session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(io_err)
        })?;
        let Some(blob) = blob else {
            if let Some(start) = trace_start {
                super::perf_trace::record_op(
                    "snapshot_read",
                    Some(session_id),
                    0,
                    start.elapsed().as_secs_f64() * 1000.0,
                );
            }
            return Ok(None);
        };
        let blob_bytes = blob.len() as u64;
        let json = decompress_zstd_bytes(&blob)?;
        let mut snap: SessionSnapshot = serde_json::from_slice(&json).map_err(io_err)?;
        self.blobs.hydrate_messages_images(&mut snap.messages);
        if let Some(stamp) = head_stamp {
            if blob.len() <= CONTEXT_SNAPSHOT_CACHE_MAX_BLOB_BYTES
                && context_snapshot_cache_epoch().load(Ordering::Acquire) == epoch
            {
                let mut cache = context_snapshot_cache()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let now = Instant::now();
                cache.retain(|_, v| now.duration_since(v.cached_at) < CONTEXT_SNAPSHOT_CACHE_TTL);
                if cache.len() >= CONTEXT_SNAPSHOT_CACHE_MAX_ENTRIES
                    && !cache.contains_key(&cache_key)
                {
                    if let Some(oldest_key) = cache
                        .iter()
                        .min_by_key(|(_, v)| v.cached_at)
                        .map(|(k, _)| k.clone())
                    {
                        cache.remove(&oldest_key);
                    }
                }
                cache.insert(
                    cache_key,
                    CachedContextSnapshot {
                        stamp,
                        snapshot: snap.clone(),
                        approx_json_bytes: json.len(),
                        cached_at: now,
                    },
                );
            }
        }
        if let Some(start) = trace_start {
            super::perf_trace::record_op(
                "snapshot_read",
                Some(session_id),
                blob_bytes,
                start.elapsed().as_secs_f64() * 1000.0,
            );
        }
        Ok(Some(snap))
    }

    /// Store a plain UTF-8 session document (`presentation`, `transcript`,
    /// `display_meta`, `display_log`, `display_index`, `images`, `request`) inside the session shard.
    pub fn save_session_doc(
        &self,
        session_id: &str,
        doc_kind: &str,
        bytes: &[u8],
    ) -> io::Result<()> {
        let trace_start = super::perf_trace::perf_trace_enabled().then(std::time::Instant::now);
        let sid = session_id.to_string();
        let kind = doc_kind.to_string();
        let blob = compress_zstd_bytes(bytes);
        let raw_len = bytes.len() as i64;
        let ts = now_ms().max(0);
        let res = self.engine.shard(session_id)?.write_immediate(move |tx| {
            if doc_kind_uses_chunks(&kind) {
                tx.execute(
                    "DELETE FROM session_doc_chunks WHERE session_id = ?1 AND doc_kind = ?2",
                    params![sid, kind],
                )
                .map_err(io_err)?;
            }
            tx.execute(
                "INSERT INTO session_docs (session_id, doc_kind, payload_blob, raw_len, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(session_id, doc_kind) DO UPDATE SET
                     payload_blob = excluded.payload_blob,
                     raw_len = excluded.raw_len,
                     updated_at_ms = excluded.updated_at_ms",
                params![sid, kind, blob, raw_len, ts],
            )
            .map_err(io_err)?;
            Ok(())
        });
        if res.is_ok() {
            if doc_kind == "snapshot_inflight" {
                let _ = self.set_inflight_snapshot_marker(session_id, true);
            }
            invalidate_doc_caches(self.engine.data_dir(), session_id, doc_kind);
        }
        record_doc_trace(
            "doc_write",
            doc_kind,
            session_id,
            if res.is_ok() { bytes.len() as u64 } else { 0 },
            trace_start,
        );
        res
    }

    pub fn load_session_doc(
        &self,
        session_id: &str,
        doc_kind: &str,
    ) -> io::Result<Option<Vec<u8>>> {
        let trace_start = super::perf_trace::perf_trace_enabled().then(std::time::Instant::now);
        let res = self
            .engine
            .shard(session_id)?
            .with_reader(|conn| load_session_doc_in_conn(conn, session_id, doc_kind));
        if let Some(start) = trace_start {
            let bytes = res
                .as_ref()
                .ok()
                .and_then(|o| o.as_ref())
                .map_or(0, |b| b.len() as u64);
            super::perf_trace::record_op(
                &format!("doc_read:{doc_kind}"),
                Some(session_id),
                bytes,
                start.elapsed().as_secs_f64() * 1000.0,
            );
        }
        res
    }

    /// Read a suffix of a session document starting at `byte_offset`, seeking via
    /// `idx_doc_chunks_offset` for chunked append logs so earlier bytes are never read.
    pub fn load_session_doc_from_offset(
        &self,
        session_id: &str,
        doc_kind: &str,
        byte_offset: u64,
    ) -> io::Result<Option<Vec<u8>>> {
        let trace_start = super::perf_trace::perf_trace_enabled().then(std::time::Instant::now);
        let res = self.engine.shard(session_id)?.with_reader(|conn| {
            load_session_doc_from_offset_in_conn(conn, session_id, doc_kind, byte_offset)
        });
        if let Some(start) = trace_start {
            let bytes = res
                .as_ref()
                .ok()
                .and_then(|o| o.as_ref())
                .map_or(0, |b| b.len() as u64);
            super::perf_trace::record_op(
                &format!("doc_read_offset:{doc_kind}"),
                Some(session_id),
                bytes,
                start.elapsed().as_secs_f64() * 1000.0,
            );
        }
        res
    }

    pub fn stat_session_doc(
        &self,
        session_id: &str,
        doc_kind: &str,
    ) -> io::Result<Option<(u64, u64)>> {
        let trace_start = super::perf_trace::perf_trace_enabled().then(std::time::Instant::now);
        let res = self.engine.shard(session_id)?.with_reader(|conn| {
            conn.query_row(
                "SELECT raw_len, updated_at_ms FROM session_docs
                 WHERE session_id = ?1 AND doc_kind = ?2",
                params![session_id, doc_kind],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?.max(0) as u64,
                        row.get::<_, i64>(1)?.max(0) as u64,
                    ))
                },
            )
            .optional()
            .map_err(io_err)
        });
        record_doc_trace("doc_stat", doc_kind, session_id, 0, trace_start);
        res
    }

    pub fn delete_session_doc(&self, session_id: &str, doc_kind: &str) -> io::Result<()> {
        let trace_start = super::perf_trace::perf_trace_enabled().then(std::time::Instant::now);
        let sid = session_id.to_string();
        let kind = doc_kind.to_string();
        let res = self.engine.shard(session_id)?.write_immediate(move |tx| {
            if doc_kind_uses_chunks(&kind) {
                tx.execute(
                    "DELETE FROM session_doc_chunks WHERE session_id = ?1 AND doc_kind = ?2",
                    params![sid, kind],
                )
                .map_err(io_err)?;
            }
            tx.execute(
                "DELETE FROM session_docs WHERE session_id = ?1 AND doc_kind = ?2",
                params![sid, kind],
            )
            .map_err(io_err)?;
            Ok(())
        });
        if res.is_ok() {
            if doc_kind == "snapshot_inflight" {
                let _ = self.set_inflight_snapshot_marker(session_id, false);
            }
            invalidate_doc_caches(self.engine.data_dir(), session_id, doc_kind);
        }
        record_doc_trace("doc_delete", doc_kind, session_id, 0, trace_start);
        res
    }

    /// Atomically read-modify-write a `session_docs` entry inside a single `BEGIN IMMEDIATE`
    /// transaction (cross-process safe without creating sidecar `.lock` files).
    pub fn update_session_doc_atomic<T, F>(
        &self,
        session_id: &str,
        doc_kind: &str,
        f: F,
    ) -> io::Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Option<Vec<u8>>) -> io::Result<(SessionDocMutation, T)> + Send + 'static,
    {
        let trace_start = super::perf_trace::perf_trace_enabled().then(std::time::Instant::now);
        let sid = session_id.to_string();
        let kind = doc_kind.to_string();
        let ts = now_ms().max(0);
        let mutated = Arc::new(AtomicBool::new(false));
        let written_bytes = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mutated_w = Arc::clone(&mutated);
        let written_w = Arc::clone(&written_bytes);
        let res = self.engine.shard(session_id)?.write_immediate(move |tx| {
            let decoded = load_session_doc_in_conn(tx, &sid, &kind)?;
            let (mutation, value) = f(decoded)?;
            match mutation {
                SessionDocMutation::Keep => {}
                SessionDocMutation::Set(bytes) => {
                    let raw_len = bytes.len();
                    let blob = compress_zstd_bytes(&bytes);
                    if doc_kind_uses_chunks(&kind) {
                        tx.execute(
                            "DELETE FROM session_doc_chunks WHERE session_id = ?1 AND doc_kind = ?2",
                            params![sid, kind],
                        )
                        .map_err(io_err)?;
                    }
                    tx.execute(
                        "INSERT INTO session_docs (
                             session_id, doc_kind, payload_blob, raw_len, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5)
                         ON CONFLICT(session_id, doc_kind) DO UPDATE SET
                             payload_blob = excluded.payload_blob,
                             raw_len = excluded.raw_len,
                             updated_at_ms = excluded.updated_at_ms",
                        params![sid, kind, blob, raw_len as i64, ts],
                    )
                    .map_err(io_err)?;
                    mutated_w.store(true, Ordering::Release);
                    written_w.store(raw_len as u64, Ordering::Relaxed);
                }
                SessionDocMutation::Delete => {
                    if doc_kind_uses_chunks(&kind) {
                        tx.execute(
                            "DELETE FROM session_doc_chunks WHERE session_id = ?1 AND doc_kind = ?2",
                            params![sid, kind],
                        )
                        .map_err(io_err)?;
                    }
                    tx.execute(
                        "DELETE FROM session_docs WHERE session_id = ?1 AND doc_kind = ?2",
                        params![sid, kind],
                    )
                    .map_err(io_err)?;
                    mutated_w.store(true, Ordering::Release);
                }
            }
            Ok(value)
        });
        if res.is_ok() && mutated.load(Ordering::Acquire) {
            invalidate_doc_caches(self.engine.data_dir(), session_id, doc_kind);
        }
        record_doc_trace(
            "doc_update",
            doc_kind,
            session_id,
            if res.is_ok() {
                written_bytes.load(Ordering::Relaxed)
            } else {
                0
            },
            trace_start,
        );
        res
    }

    /// Atomically append bytes to a session document using `session_doc_chunks` in O(len(append)).
    /// Legacy inline rows in `session_docs` are split once into chunk 0 + chunk 1 inside the same
    /// `BEGIN IMMEDIATE` transaction, leaving `session_docs.payload_blob = X''` as the O(1) header.
    pub fn append_session_doc_bytes(
        &self,
        session_id: &str,
        doc_kind: &str,
        append: &[u8],
        max_bytes: usize,
    ) -> io::Result<()> {
        let trace_start = super::perf_trace::perf_trace_enabled().then(std::time::Instant::now);
        let sid = session_id.to_string();
        let kind = doc_kind.to_string();
        let extra = append.to_vec();
        let extra_len = extra.len() as u64;
        let ts = now_ms().max(0);
        let res = self.engine.shard(session_id)?.write_immediate(move |tx| {
            let existing: Option<(Vec<u8>, i64)> = tx
                .query_row(
                    "SELECT payload_blob, raw_len FROM session_docs
                     WHERE session_id = ?1 AND doc_kind = ?2",
                    params![sid, kind],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(io_err)?;
            match existing {
                None => {
                    if extra.len() > max_bytes {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("session doc exceeds limit ({} > {max_bytes})", extra.len()),
                        ));
                    }
                    if !extra.is_empty() {
                        tx.execute(
                            "INSERT INTO session_doc_chunks (
                                 session_id, doc_kind, chunk_idx, byte_offset, payload
                             ) VALUES (?1, ?2, 0, 0, ?3)",
                            params![sid, kind, extra],
                        )
                        .map_err(io_err)?;
                    }
                    tx.execute(
                        "INSERT INTO session_docs (
                             session_id, doc_kind, payload_blob, raw_len, updated_at_ms
                         ) VALUES (?1, ?2, X'', ?3, ?4)",
                        params![sid, kind, extra.len() as i64, ts],
                    )
                    .map_err(io_err)?;
                }
                Some((blob, _)) if !blob.is_empty() => {
                    if extra.is_empty() {
                        return Ok(());
                    }
                    let prior = decompress_zstd_bytes(&blob)?;
                    let prior_len = prior.len();
                    let next_len = prior_len
                        .checked_add(extra.len())
                        .ok_or_else(|| io_err("session doc size overflow"))?;
                    if next_len > max_bytes {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("session doc exceeds limit ({next_len} > {max_bytes})"),
                        ));
                    }
                    tx.execute(
                        "INSERT INTO session_doc_chunks (
                             session_id, doc_kind, chunk_idx, byte_offset, payload
                         ) VALUES (?1, ?2, 0, 0, ?3)",
                        params![sid, kind, prior],
                    )
                    .map_err(io_err)?;
                    tx.execute(
                        "INSERT INTO session_doc_chunks (
                             session_id, doc_kind, chunk_idx, byte_offset, payload
                         ) VALUES (?1, ?2, 1, ?3, ?4)",
                        params![sid, kind, prior_len as i64, extra],
                    )
                    .map_err(io_err)?;
                    tx.execute(
                        "UPDATE session_docs
                         SET payload_blob = X'', raw_len = ?3, updated_at_ms = ?4
                         WHERE session_id = ?1 AND doc_kind = ?2",
                        params![sid, kind, next_len as i64, ts],
                    )
                    .map_err(io_err)?;
                }
                Some((_, raw_len)) => {
                    if extra.is_empty() {
                        return Ok(());
                    }
                    let cur_len = usize::try_from(raw_len.max(0))
                        .map_err(|_| io_err("session doc size overflow"))?;
                    let projected = cur_len
                        .checked_add(extra.len())
                        .ok_or_else(|| io_err("session doc size overflow"))?;
                    if projected > max_bytes {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("session doc exceeds limit ({projected} > {max_bytes})"),
                        ));
                    }
                    let last: Option<(i64, i64, i64)> = tx
                        .query_row(
                            "SELECT chunk_idx, byte_offset, length(payload)
                             FROM session_doc_chunks
                             WHERE session_id = ?1 AND doc_kind = ?2
                             ORDER BY chunk_idx DESC
                             LIMIT 1",
                            params![sid, kind],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                        )
                        .optional()
                        .map_err(io_err)?;
                    let (next_idx, next_offset) = match last {
                        Some((idx, off, len)) => (
                            idx.checked_add(1)
                                .ok_or_else(|| io_err("session doc chunk index overflow"))?,
                            usize::try_from(off.max(0))
                                .ok()
                                .and_then(|o| {
                                    usize::try_from(len.max(0))
                                        .ok()
                                        .and_then(|l| o.checked_add(l))
                                })
                                .ok_or_else(|| io_err("session doc offset overflow"))?,
                        ),
                        None => (0, 0),
                    };
                    let final_len = next_offset
                        .checked_add(extra.len())
                        .ok_or_else(|| io_err("session doc size overflow"))?;
                    if final_len > max_bytes {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("session doc exceeds limit ({final_len} > {max_bytes})"),
                        ));
                    }
                    tx.execute(
                        "INSERT INTO session_doc_chunks (
                             session_id, doc_kind, chunk_idx, byte_offset, payload
                         ) VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![sid, kind, next_idx, next_offset as i64, extra],
                    )
                    .map_err(io_err)?;
                    tx.execute(
                        "UPDATE session_docs
                         SET raw_len = ?3, updated_at_ms = ?4
                         WHERE session_id = ?1 AND doc_kind = ?2",
                        params![sid, kind, final_len as i64, ts],
                    )
                    .map_err(io_err)?;
                }
            }
            Ok(())
        });
        if res.is_ok() {
            invalidate_doc_caches(self.engine.data_dir(), session_id, doc_kind);
        }
        record_doc_trace(
            "doc_append",
            doc_kind,
            session_id,
            if res.is_ok() { extra_len } else { 0 },
            trace_start,
        );
        res
    }

    /// Replace only the tail of a chunked `session_doc_chunks` document starting at `splice_offset`.
    /// Returns `Ok(false)` (leaving the document untouched) when missing, legacy inline-blob, or
    /// chunk invariants do not match, so callers can safely fall back to a full rewrite.
    pub fn splice_session_doc_tail(
        &self,
        session_id: &str,
        doc_kind: &str,
        splice_offset: u64,
        tail_bytes: &[u8],
        max_bytes: usize,
    ) -> io::Result<bool> {
        if !doc_kind_uses_chunks(doc_kind) {
            return Ok(false);
        }
        let trace_start = super::perf_trace::perf_trace_enabled().then(std::time::Instant::now);
        let sid = session_id.to_string();
        let kind = doc_kind.to_string();
        let tail = tail_bytes.to_vec();
        let tail_len = tail.len() as u64;
        let ts = now_ms().max(0);
        let spliced = self.engine.shard(session_id)?.write_immediate(move |tx| {
            let Some((blob, raw_len)) = tx
                .query_row(
                    "SELECT payload_blob, raw_len FROM session_docs
                     WHERE session_id = ?1 AND doc_kind = ?2",
                    params![sid, kind],
                    |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, i64>(1)?)),
                )
                .optional()
                .map_err(io_err)?
            else {
                return Ok(false);
            };
            if !blob.is_empty() {
                return Ok(false);
            }
            let cur_len = raw_len.max(0) as u64;
            if splice_offset > cur_len {
                return Ok(false);
            }
            let next_len = splice_offset
                .checked_add(tail.len() as u64)
                .ok_or_else(|| io_err("session doc size overflow"))?;
            if next_len > max_bytes as u64 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("session doc exceeds limit ({next_len} > {max_bytes})"),
                ));
            }
            let Some((chunk_idx, chunk_off_i64, chunk_payload)) = tx
                .query_row(
                    "SELECT chunk_idx, byte_offset, payload
                     FROM session_doc_chunks
                     WHERE session_id = ?1 AND doc_kind = ?2 AND byte_offset <= ?3
                     ORDER BY chunk_idx DESC
                     LIMIT 1",
                    params![sid, kind, splice_offset as i64],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, Vec<u8>>(2)?,
                        ))
                    },
                )
                .optional()
                .map_err(io_err)?
            else {
                return Ok(false);
            };
            let chunk_off = chunk_off_i64.max(0) as u64;
            let chunk_end = chunk_off.saturating_add(chunk_payload.len() as u64);
            if splice_offset < chunk_off || splice_offset > chunk_end {
                return Ok(false);
            }
            let prefix_len = (splice_offset - chunk_off) as usize;
            let prefix = &chunk_payload[..prefix_len];

            tx.execute(
                "DELETE FROM session_doc_chunks
                 WHERE session_id = ?1 AND doc_kind = ?2 AND chunk_idx >= ?3",
                params![sid, kind, chunk_idx],
            )
            .map_err(io_err)?;
            let mut next_idx = chunk_idx;
            if !prefix.is_empty() {
                tx.execute(
                    "INSERT INTO session_doc_chunks (
                         session_id, doc_kind, chunk_idx, byte_offset, payload
                     ) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![sid, kind, next_idx, chunk_off as i64, prefix],
                )
                .map_err(io_err)?;
                next_idx = next_idx
                    .checked_add(1)
                    .ok_or_else(|| io_err("session doc chunk index overflow"))?;
            }
            if !tail.is_empty() {
                tx.execute(
                    "INSERT INTO session_doc_chunks (
                         session_id, doc_kind, chunk_idx, byte_offset, payload
                     ) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![sid, kind, next_idx, splice_offset as i64, tail],
                )
                .map_err(io_err)?;
            }
            tx.execute(
                "UPDATE session_docs
                 SET raw_len = ?3, updated_at_ms = ?4
                 WHERE session_id = ?1 AND doc_kind = ?2",
                params![sid, kind, next_len as i64, ts],
            )
            .map_err(io_err)?;
            Ok(true)
        })?;
        if spliced {
            invalidate_doc_caches(self.engine.data_dir(), session_id, doc_kind);
        }
        record_doc_trace(
            if spliced {
                "doc_splice"
            } else {
                "doc_splice_skip"
            },
            doc_kind,
            session_id,
            if spliced { tail_len } else { 0 },
            trace_start,
        );
        Ok(spliced)
    }

    #[allow(clippy::too_many_arguments)]
    fn upsert_catalog_summary(
        &self,
        summary: &SqliteSessionSummary,
        shard_idx: usize,
        protocol_key: Option<&str>,
        parent_call_id: Option<&str>,
        preferred_model: Option<&str>,
        approval_mode: Option<&str>,
        ext: Option<CatalogExtMeta>,
    ) -> io::Result<()> {
        let mut s = summary.clone();
        s.working_dir = super::sqlite_engine::normalize_catalog_working_dir(&s.working_dir);
        let proto = protocol_key.map(str::to_string);
        let p_call = parent_call_id.map(str::to_string);
        let model = preferred_model.map(str::to_string);
        let mode = approval_mode.map(str::to_string);
        let ext_json = ext.and_then(|e| serde_json::to_string(&e).ok());
        self.engine.catalog.write_immediate(move |tx| {
            tx.execute(
                "INSERT INTO sessions (
                     id, shard_id, project_bucket, working_dir, name, origin, protocol_key,
                     parent_id, parent_call_id, preferred_model, approval_mode,
                     turn_count, message_count, has_error, generation,
                     created_at_ms, last_sent_at_ms, updated_at_ms, deleted_at_ms
                 ) VALUES (
                     ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                     ?16, ?17, ?18, NULL
                 )
                 ON CONFLICT(id) DO UPDATE SET
                     working_dir = excluded.working_dir,
                     name = excluded.name,
                     origin = excluded.origin,
                     protocol_key = excluded.protocol_key,
                     parent_id = excluded.parent_id,
                     parent_call_id = excluded.parent_call_id,
                     preferred_model = excluded.preferred_model,
                     approval_mode = excluded.approval_mode,
                     turn_count = excluded.turn_count,
                     message_count = excluded.message_count,
                     has_error = excluded.has_error,
                     generation = MAX(sessions.generation, excluded.generation),
                     last_sent_at_ms = MAX(sessions.last_sent_at_ms, excluded.last_sent_at_ms),
                     updated_at_ms = excluded.updated_at_ms,
                     deleted_at_ms = NULL",
                params![
                    s.id,
                    shard_idx as i64,
                    s.project_bucket,
                    s.working_dir,
                    s.name,
                    s.origin,
                    proto,
                    s.parent_id,
                    p_call,
                    model,
                    mode,
                    s.turn_count as i64,
                    s.message_count as i64,
                    i64::from(s.has_error),
                    s.generation.max(1) as i64,
                    s.created_at_ms as i64,
                    s.last_sent_at_ms as i64,
                    s.updated_at_ms as i64,
                ],
            )
            .map_err(io_err)?;
            if let Some(json) = ext_json {
                tx.execute(
                    "INSERT INTO kv_state (namespace, key, value_json, updated_at_ms)
                     VALUES ('catalog_ext', ?1, ?2, ?3)
                     ON CONFLICT(namespace, key) DO UPDATE SET
                         value_json = excluded.value_json,
                         updated_at_ms = excluded.updated_at_ms",
                    params![s.id, json, s.updated_at_ms as i64],
                )
                .map_err(io_err)?;
            } else {
                tx.execute(
                    "DELETE FROM kv_state WHERE namespace = 'catalog_ext' AND key = ?1",
                    params![s.id],
                )
                .map_err(io_err)?;
            }
            Ok(())
        })?;
        bump_sqlite_catalog_epoch();
        Ok(())
    }

    /// Atomically commit `session_heads` + optional `context_snapshots` + optional `presentation`
    /// inside a single shard `BEGIN IMMEDIATE` transaction (satisfying the `context_snapshots` FK
    /// on `session_heads`), then publish the searchable row into `catalog.db`.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_session_aggregate(
        &self,
        summary: &SqliteSessionSummary,
        meta_json: &str,
        protocol_key: Option<&str>,
        parent_call_id: Option<&str>,
        preferred_model: Option<&str>,
        approval_mode: Option<&str>,
        snapshot: Option<&SessionSnapshot>,
        presentation_bytes: Option<&[u8]>,
    ) -> io::Result<()> {
        let shard_idx = self.engine.shard_idx(&summary.id);
        let snap_entry = match snapshot {
            Some(snap) => Some(self.prepare_snapshot_blob(&summary.id, snap)?),
            None => None,
        };
        let pres_entry =
            presentation_bytes.map(|bytes| (compress_zstd_bytes(bytes), bytes.len() as i64));
        let sid = summary.id.clone();
        let gen = summary.generation.max(1) as i64;
        let ts = summary.updated_at_ms as i64;
        let json_owned = meta_json.to_string();
        self.engine
            .shard_at(shard_idx)?
            .write_immediate(move |tx| {
                if let Some(ref prepared) = snap_entry {
                    tx.execute(
                        "INSERT INTO session_heads (
                         id, generation, next_seq, cache_epoch, turn_counter, request_counter,
                         meta_json, updated_at_ms
                     ) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(id) DO UPDATE SET
                         generation = MAX(session_heads.generation, excluded.generation),
                         cache_epoch = MAX(session_heads.cache_epoch, excluded.cache_epoch),
                         turn_counter = excluded.turn_counter,
                         request_counter = excluded.request_counter,
                         meta_json = excluded.meta_json,
                         updated_at_ms = excluded.updated_at_ms",
                        params![
                            sid,
                            gen,
                            prepared.cache_epoch,
                            prepared.turn_counter,
                            prepared.request_counter,
                            json_owned,
                            ts,
                        ],
                    )
                    .map_err(io_err)?;
                    tx.execute(
                        "INSERT INTO context_snapshots (
                         session_id, cache_epoch, payload_blob, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(session_id) DO UPDATE SET
                         cache_epoch = excluded.cache_epoch,
                         payload_blob = excluded.payload_blob,
                         updated_at_ms = excluded.updated_at_ms",
                        params![sid, prepared.cache_epoch, &prepared.payload_blob, ts],
                    )
                    .map_err(io_err)?;
                } else {
                    tx.execute(
                    "INSERT INTO session_heads (id, generation, next_seq, meta_json, updated_at_ms)
                     VALUES (?1, ?2, 1, ?3, ?4)
                     ON CONFLICT(id) DO UPDATE SET
                         generation = MAX(session_heads.generation, excluded.generation),
                         meta_json = excluded.meta_json,
                         updated_at_ms = excluded.updated_at_ms",
                    params![sid, gen, json_owned, ts],
                )
                .map_err(io_err)?;
                }
                if let Some((payload_blob, raw_len)) = pres_entry {
                    tx.execute(
                        "INSERT INTO session_docs (
                         session_id, doc_kind, payload_blob, raw_len, updated_at_ms
                     ) VALUES (?1, 'presentation', ?2, ?3, ?4)
                     ON CONFLICT(session_id, doc_kind) DO UPDATE SET
                         payload_blob = excluded.payload_blob,
                         raw_len = excluded.raw_len,
                         updated_at_ms = excluded.updated_at_ms",
                        params![sid, payload_blob, raw_len, ts],
                    )
                    .map_err(io_err)?;
                }
                Ok(())
            })?;
        invalidate_context_snapshot_cache(self.engine.data_dir(), &summary.id);
        let ext = catalog_ext_from_meta_json(meta_json);
        self.upsert_catalog_summary(
            summary,
            shard_idx,
            protocol_key,
            parent_call_id,
            preferred_model,
            approval_mode,
            ext,
        )
    }

    /// Persist full lossless `SessionMeta` JSON in `session_heads` and index columns in `catalog.db`.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_raw_meta_json(
        &self,
        summary: &SqliteSessionSummary,
        meta_json: &str,
        protocol_key: Option<&str>,
        parent_call_id: Option<&str>,
        preferred_model: Option<&str>,
        approval_mode: Option<&str>,
    ) -> io::Result<()> {
        self.commit_session_aggregate(
            summary,
            meta_json,
            protocol_key,
            parent_call_id,
            preferred_model,
            approval_mode,
            None,
            None,
        )
    }

    pub fn load_raw_meta_json(&self, session_id: &str) -> io::Result<Option<String>> {
        self.engine.shard(session_id)?.with_reader(|conn| {
            conn.query_row(
                "SELECT meta_json FROM session_heads WHERE id = ?1",
                params![session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(io_err)
        })
    }

    pub fn stat_session_meta(&self, session_id: &str) -> io::Result<Option<(u64, u64)>> {
        self.engine.shard(session_id)?.with_reader(|conn| {
            conn.query_row(
                "SELECT LENGTH(CAST(meta_json AS BLOB)), updated_at_ms
                 FROM session_heads WHERE id = ?1",
                params![session_id],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?.max(0) as u64,
                        row.get::<_, i64>(1)?.max(0) as u64,
                    ))
                },
            )
            .optional()
            .map_err(io_err)
        })
    }

    pub fn has_session(&self, session_id: &str) -> io::Result<bool> {
        if self.stat_session_meta(session_id)?.is_some() {
            return Ok(true);
        }
        let has_snap = self.engine.shard(session_id)?.with_reader(|conn| {
            conn.query_row(
                "SELECT 1 FROM context_snapshots WHERE session_id = ?1",
                params![session_id],
                |_| Ok(()),
            )
            .optional()
            .map_err(io_err)
            .map(|r| r.is_some())
        })?;
        Ok(has_snap)
    }

    pub fn list_bucket_meta_json(&self, project_bucket: &str) -> io::Result<Vec<String>> {
        let rows: Vec<(String, usize)> = self.engine.catalog.with_reader(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, shard_id FROM sessions
                     WHERE project_bucket = ?1 AND deleted_at_ms IS NULL
                     ORDER BY updated_at_ms DESC",
                )
                .map_err(io_err)?;
            let out = stmt
                .query_map(params![project_bucket], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?.max(0) as usize,
                    ))
                })
                .map_err(io_err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(io_err)?;
            Ok(out)
        })?;
        let mut out = Vec::with_capacity(rows.len());
        for (sid, _shard_id) in rows {
            if let Some(json) = self.load_raw_meta_json(&sid)? {
                out.push(json);
            }
        }
        Ok(out)
    }

    pub fn catalog_signature(&self) -> io::Result<u64> {
        use std::hash::{Hash, Hasher};
        let row: (i64, i64, i64, i64, i64, i64, i64, i64, i64, i64) =
            self.engine.catalog.with_reader(|conn| {
                conn.query_row(
                    "SELECT
                         COUNT(*),
                         COALESCE(MAX(updated_at_ms), 0),
                         COALESCE(SUM(updated_at_ms & 2147483647), 0),
                         COALESCE(SUM(turn_count), 0),
                         COALESCE(SUM(message_count), 0),
                         COALESCE(SUM(has_error), 0),
                         COALESCE(SUM(generation), 0),
                         COALESCE(SUM(CASE WHEN deleted_at_ms IS NOT NULL THEN 1 ELSE 0 END), 0),
                         COALESCE(MAX(deleted_at_ms), 0),
                         COALESCE(SUM(LENGTH(name) + LENGTH(COALESCE(preferred_model, '')) + LENGTH(COALESCE(approval_mode, '')) + LENGTH(working_dir)), 0)
                     FROM sessions",
                    [],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                            r.get(8)?,
                            r.get(9)?,
                        ))
                    },
                )
                .map_err(io_err)
            })?;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        SQLITE_CATALOG_EPOCH.load(Ordering::Acquire).hash(&mut h);
        row.hash(&mut h);
        Ok(h.finish())
    }

    fn catalog_ext_index_ready(&self) -> io::Result<bool> {
        self.engine.catalog.with_reader(|conn| {
            let val: Option<String> = conn
                .query_row(
                    "SELECT value_json FROM kv_state WHERE namespace = 'app' AND key = 'catalog_ext_v1'",
                    [],
                    |row| row.get(0),
                )
                .optional()
                .map_err(io_err)?;
            Ok(val.is_some())
        })
    }

    /// One-time backfill mirroring optional `SessionMeta` listing fields
    /// (`fork_root_id`, `reasoning_effort`, `thinking_budget`) into `catalog.db` so
    /// subsequent cold catalog scans open zero shard DBs.
    fn ensure_catalog_ext_index(&self) -> io::Result<()> {
        if self.catalog_ext_index_ready()? {
            return Ok(());
        }
        static BACKFILL_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> =
            std::sync::OnceLock::new();
        let _guard = BACKFILL_LOCK
            .get_or_init(|| std::sync::Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.catalog_ext_index_ready()? {
            return Ok(());
        }
        let by_shard: std::collections::BTreeMap<usize, std::collections::HashSet<String>> =
            self.engine.catalog.with_reader(|conn| {
                let mut stmt = conn
                    .prepare("SELECT id, shard_id FROM sessions WHERE deleted_at_ms IS NULL")
                    .map_err(io_err)?;
                let mut map: std::collections::BTreeMap<usize, std::collections::HashSet<String>> =
                    std::collections::BTreeMap::new();
                let mut rows = stmt.query([]).map_err(io_err)?;
                while let Some(row) = rows.next().map_err(io_err)? {
                    let sid: String = row.get(0).map_err(io_err)?;
                    let shard_id = row.get::<_, i64>(1).map_err(io_err)?.max(0) as usize;
                    if shard_id < self.engine.shard_count() {
                        map.entry(shard_id).or_default().insert(sid);
                    }
                }
                Ok(map)
            })?;
        let mut updates: Vec<(String, String)> = Vec::new();
        for (shard_idx, active_ids) in by_shard {
            if active_ids.is_empty() {
                continue;
            }
            let shard_rows: Vec<(String, String)> =
                self.engine.shard_at(shard_idx)?.with_reader(|conn| {
                    let mut stmt = conn
                        .prepare("SELECT id, meta_json FROM session_heads")
                        .map_err(io_err)?;
                    let out = stmt
                        .query_map([], |row| {
                            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                        })
                        .map_err(io_err)?
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .map_err(io_err)?;
                    Ok(out)
                })?;
            for (sid, meta_json) in shard_rows {
                if !active_ids.contains(&sid) {
                    continue;
                }
                if let Some(ext) = catalog_ext_from_meta_json(&meta_json) {
                    if let Ok(json) = serde_json::to_string(&ext) {
                        updates.push((sid, json));
                    }
                }
            }
        }
        let ts = now_ms().max(0);
        self.engine.catalog.write_immediate(move |tx| {
            for (sid, json) in updates {
                tx.execute(
                    "INSERT INTO kv_state (namespace, key, value_json, updated_at_ms)
                     VALUES ('catalog_ext', ?1, ?2, ?3)
                     ON CONFLICT(namespace, key) DO UPDATE SET
                         value_json = excluded.value_json,
                         updated_at_ms = excluded.updated_at_ms",
                    params![sid, json, ts],
                )
                .map_err(io_err)?;
            }
            tx.execute(
                "INSERT INTO kv_state (namespace, key, value_json, updated_at_ms)
                 VALUES ('app', 'catalog_ext_v1', '1', ?1)
                 ON CONFLICT(namespace, key) DO UPDATE SET
                     value_json = '1',
                     updated_at_ms = excluded.updated_at_ms",
                params![ts],
            )
            .map_err(io_err)?;
            Ok(())
        })
    }

    /// List all non-deleted session catalog entries directly from `catalog.db`
    /// without waking any cold shard DB once the one-time `catalog_ext_v1` backfill ran.
    pub fn list_catalog_rows(&self) -> io::Result<Vec<CatalogSessionRow>> {
        self.ensure_catalog_ext_index()?;
        self.engine.catalog.with_reader(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT s.id, s.project_bucket, s.working_dir, s.name, s.origin,
                            s.preferred_model, s.approval_mode, s.turn_count, s.message_count,
                            s.created_at_ms, s.updated_at_ms, k.value_json
                     FROM sessions s
                     LEFT JOIN kv_state k
                       ON k.namespace = 'catalog_ext' AND k.key = s.id
                     WHERE s.deleted_at_ms IS NULL
                     ORDER BY s.updated_at_ms DESC, s.project_bucket, s.id",
                )
                .map_err(io_err)?;
            let out = stmt
                .query_map([], |row| {
                    let ext_json: Option<String> = row.get(11)?;
                    let ext: CatalogExtMeta = ext_json
                        .as_deref()
                        .and_then(|raw| serde_json::from_str(raw).ok())
                        .unwrap_or_default();
                    Ok(CatalogSessionRow {
                        id: row.get(0)?,
                        project_bucket: row.get(1)?,
                        working_dir: row.get(2)?,
                        name: row.get(3)?,
                        origin: row.get(4)?,
                        preferred_model: row.get(5)?,
                        approval_mode: row.get(6)?,
                        turn_count: row.get::<_, i64>(7)?.max(0) as u64,
                        message_count: row.get::<_, i64>(8)?.max(0) as u64,
                        created_at_ms: row.get(9)?,
                        updated_at_ms: row.get(10)?,
                        fork_root_id: ext.fork_root_id,
                        reasoning_effort: ext.reasoning_effort,
                        thinking_budget: ext.thinking_budget,
                    })
                })
                .map_err(io_err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(io_err)?;
            Ok(out)
        })
    }

    pub fn list_all_catalog_metas(&self) -> io::Result<Vec<(String, String)>> {
        let rows: Vec<(String, String)> = self.engine.catalog.with_reader(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, project_bucket FROM sessions
                     WHERE deleted_at_ms IS NULL
                     ORDER BY updated_at_ms DESC",
                )
                .map_err(io_err)?;
            let out = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(io_err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(io_err)?;
            Ok(out)
        })?;
        let mut out = Vec::with_capacity(rows.len());
        for (sid, bucket) in rows {
            if let Some(json) = self.load_raw_meta_json(&sid)? {
                out.push((bucket, json));
            }
        }
        Ok(out)
    }

    pub fn list_deleted_session_ids(&self) -> io::Result<Vec<String>> {
        self.engine.catalog.with_reader(|conn| {
            let mut stmt = conn
                .prepare("SELECT id FROM sessions WHERE deleted_at_ms IS NOT NULL")
                .map_err(io_err)?;
            let out = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(io_err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(io_err)?;
            Ok(out)
        })
    }

    /// Mirror `snapshot_inflight` presence in `catalog.db` (`kv_state`) so sidebar
    /// visibility checks for zero-message sessions never wake cold shard DBs.
    pub fn set_inflight_snapshot_marker(&self, session_id: &str, present: bool) -> io::Result<()> {
        let sid = session_id.to_string();
        let ts = now_ms().max(0);
        self.engine.catalog.write_immediate(move |tx| {
            if present {
                tx.execute(
                    "INSERT INTO kv_state (namespace, key, value_json, updated_at_ms)
                     VALUES ('inflight_snapshot', ?1, '1', ?2)
                     ON CONFLICT(namespace, key) DO UPDATE SET
                         value_json = '1',
                         updated_at_ms = excluded.updated_at_ms",
                    params![sid, ts],
                )
                .map_err(io_err)?;
            } else {
                tx.execute(
                    "DELETE FROM kv_state WHERE namespace = 'inflight_snapshot' AND key = ?1",
                    params![sid],
                )
                .map_err(io_err)?;
            }
            Ok(())
        })
    }

    fn inflight_snapshot_index_ready(&self) -> io::Result<bool> {
        self.engine.catalog.with_reader(|conn| {
            let val: Option<String> = conn
                .query_row(
                    "SELECT value_json FROM kv_state WHERE namespace = 'app' AND key = 'inflight_index_v1'",
                    [],
                    |row| row.get(0),
                )
                .optional()
                .map_err(io_err)?;
            Ok(val.is_some())
        })
    }

    /// One-time backfill populating `kv_state('inflight_snapshot', session_id)` from shards
    /// so every subsequent boot checks `catalog.db` with zero cold-shard opens.
    fn ensure_inflight_snapshot_index(&self) -> io::Result<()> {
        if self.inflight_snapshot_index_ready()? {
            return Ok(());
        }
        static BACKFILL_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> =
            std::sync::OnceLock::new();
        let _guard = BACKFILL_LOCK
            .get_or_init(|| std::sync::Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.inflight_snapshot_index_ready()? {
            return Ok(());
        }
        let sids = self.list_doc_session_ids("snapshot_inflight")?;
        let ts = now_ms().max(0);
        self.engine.catalog.write_immediate(move |tx| {
            for sid in sids {
                tx.execute(
                    "INSERT INTO kv_state (namespace, key, value_json, updated_at_ms)
                     VALUES ('inflight_snapshot', ?1, '1', ?2)
                     ON CONFLICT(namespace, key) DO UPDATE SET
                         value_json = '1',
                         updated_at_ms = excluded.updated_at_ms",
                    params![sid, ts],
                )
                .map_err(io_err)?;
            }
            tx.execute(
                "INSERT INTO kv_state (namespace, key, value_json, updated_at_ms)
                 VALUES ('app', 'inflight_index_v1', '1', ?1)
                 ON CONFLICT(namespace, key) DO UPDATE SET
                     value_json = '1',
                     updated_at_ms = excluded.updated_at_ms",
                params![ts],
            )
            .map_err(io_err)?;
            Ok(())
        })
    }

    /// Check whether `session_id` has a `snapshot_inflight` doc using `catalog.db` alone
    /// once the one-time index backfill has completed.
    pub fn has_inflight_snapshot_indexed(&self, session_id: &str) -> io::Result<bool> {
        self.ensure_inflight_snapshot_index()?;
        self.engine.catalog.with_reader(|conn| {
            let found: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM kv_state WHERE namespace = 'inflight_snapshot' AND key = ?1",
                    params![session_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(io_err)?;
            Ok(found.is_some())
        })
    }

    pub fn list_doc_session_ids(&self, doc_kind: &str) -> io::Result<Vec<String>> {
        let mut ids = std::collections::BTreeSet::new();
        for idx in 0..self.engine.shard_count() {
            let chunk: Vec<String> = self.engine.shard_at(idx)?.with_reader(|conn| {
                let mut stmt = conn
                    .prepare("SELECT DISTINCT session_id FROM session_docs WHERE doc_kind = ?1")
                    .map_err(io_err)?;
                let out = stmt
                    .query_map(params![doc_kind], |row| row.get::<_, String>(0))
                    .map_err(io_err)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(io_err)?;
                Ok(out)
            })?;
            ids.extend(chunk);
        }
        Ok(ids.into_iter().collect())
    }

    pub fn set_catalog_message_count(
        &self,
        session_id: &str,
        message_count: u64,
    ) -> io::Result<()> {
        let sid = session_id.to_string();
        let count = message_count as i64;
        self.engine.catalog.write_immediate(move |tx| {
            tx.execute(
                "UPDATE sessions SET message_count = ?2 WHERE id = ?1",
                params![sid, count],
            )
            .map_err(io_err)?;
            Ok(())
        })?;
        bump_sqlite_catalog_epoch();
        Ok(())
    }

    pub fn list_bucket_session_ids(&self, project_bucket: &str) -> io::Result<Vec<String>> {
        self.engine.catalog.with_reader(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id FROM sessions
                     WHERE project_bucket = ?1 AND deleted_at_ms IS NULL
                     ORDER BY updated_at_ms DESC",
                )
                .map_err(io_err)?;
            let out = stmt
                .query_map(params![project_bucket], |row| row.get::<_, String>(0))
                .map_err(io_err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(io_err)?;
            Ok(out)
        })
    }

    pub fn session_belongs_to_bucket(
        &self,
        session_id: &str,
        project_bucket: &str,
    ) -> io::Result<bool> {
        self.engine.catalog.with_reader(|conn| {
            conn.query_row(
                "SELECT 1 FROM sessions
                 WHERE id = ?1 AND project_bucket = ?2 AND deleted_at_ms IS NULL",
                params![session_id, project_bucket],
                |_| Ok(()),
            )
            .optional()
            .map_err(io_err)
            .map(|r| r.is_some())
        })
    }

    pub fn delete_timeline_items_for_session(&self, session_id: &str) -> io::Result<()> {
        let sid = session_id.to_string();
        self.engine.shard(session_id)?.write_immediate(move |tx| {
            tx.execute(
                "DELETE FROM timeline_items WHERE session_id = ?1",
                params![sid],
            )
            .map_err(io_err)?;
            Ok(())
        })
    }

    /// Best-effort sync of `.display.jsonl` records into `timeline_items` so FTS5 `timeline_fts`
    /// stays live for messages written or rewritten while running on SQLite mode.
    /// Pass `replace_all = true` when overwriting the full log so deleted/rewound rows are pruned.
    pub fn index_display_jsonl_into_timeline(
        &self,
        session_id: &str,
        bytes: &[u8],
        replace_all: bool,
    ) -> io::Result<()> {
        let mut parsed = Vec::new();
        for line in bytes.split(|&b| b == b'\n') {
            if line.is_empty() {
                continue;
            }
            if let Ok(rec) = serde_json::from_slice::<super::display::DisplayRecord>(line) {
                parsed.push(TimelineIndexRow::from_display_record(&rec));
            }
        }
        self.index_timeline_rows(session_id, parsed, replace_all)
    }

    pub(crate) fn index_timeline_rows(
        &self,
        session_id: &str,
        parsed: Vec<TimelineIndexRow>,
        replace_all: bool,
    ) -> io::Result<()> {
        if parsed.is_empty() && !replace_all {
            return Ok(());
        }
        let sid = session_id.to_string();
        self.engine.shard(session_id)?.write_immediate(move |tx| {
            let has_head = tx
                .query_row(
                    "SELECT 1 FROM session_heads WHERE id = ?1",
                    params![sid],
                    |_| Ok(()),
                )
                .optional()
                .map_err(io_err)?
                .is_some();
            if !has_head {
                return Ok(());
            }
            let mut retained_ids: std::collections::HashSet<String> = if replace_all {
                std::collections::HashSet::with_capacity(parsed.len())
            } else {
                std::collections::HashSet::new()
            };
            {
                let mut stmt_item_seq = tx
                    .prepare_cached(
                        "SELECT seq FROM timeline_items WHERE id = ?1 AND session_id = ?2",
                    )
                    .map_err(io_err)?;
                // 仅在至少一个字段实际变化时执行 UPDATE，避免无变更行触发
                // `timeline_au` 把整段 trigram FTS5 索引逐行删除并重建。
                let mut stmt_update_item = tx
                    .prepare_cached(
                        "UPDATE timeline_items
                         SET content_text = ?3,
                             reasoning_text = ?4,
                             tool_name = ?5,
                             tool_args_idx = ?6,
                             tool_output_idx = COALESCE(?7, tool_output_idx),
                             is_error = ?8,
                             elapsed_ms = ?9,
                             notice_kind = ?10,
                             severity = ?11,
                             created_at_ms = CASE WHEN created_at_ms = 0 AND ?12 > 0 THEN ?12 ELSE created_at_ms END
                         WHERE id = ?1 AND session_id = ?2
                           AND (
                               content_text IS NOT ?3
                               OR reasoning_text IS NOT ?4
                               OR tool_name IS NOT ?5
                               OR tool_args_idx IS NOT ?6
                               OR tool_output_idx IS NOT COALESCE(?7, tool_output_idx)
                               OR is_error IS NOT ?8
                               OR elapsed_ms IS NOT ?9
                               OR notice_kind IS NOT ?10
                               OR severity IS NOT ?11
                               OR (created_at_ms = 0 AND ?12 > 0)
                           )",
                    )
                    .map_err(io_err)?;
                let mut stmt_alloc_seq = tx
                    .prepare_cached(
                        "UPDATE session_heads
                         SET next_seq = next_seq + 1
                         WHERE id = ?1
                         RETURNING next_seq - 1",
                    )
                    .map_err(io_err)?;
                let mut stmt_insert_item = tx
                    .prepare_cached(
                        "INSERT INTO timeline_items (
                             id, session_id, seq, turn_id, role, item_kind, audience, synthetic,
                             is_root_turn, client_input_id, content_text, reasoning_text,
                             tool_name, tool_args_idx, tool_output_idx, stop_reason, is_error,
                             elapsed_ms, notice_kind, severity, created_at_ms
                         ) VALUES (
                             ?1, ?2, ?3, ?4, ?5, 'message', 'both', ?6, ?7, NULL, ?8, ?9,
                             ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18
                         )",
                    )
                    .map_err(io_err)?;

                let mut resolved: Vec<(String, Option<i64>, TimelineIndexRow)> =
                    Vec::with_capacity(parsed.len());
                for (idx, rec) in parsed.into_iter().enumerate() {
                    // Namespace `DisplayRecord.id` by `session_id` because `timeline_items.id` is
                    // UNIQUE shard-wide and forked sessions preserve parent `DisplayRecord.id` values.
                    // Reuse pre-namespaced `raw_id` rows belonging to this exact session so existing
                    // v2/pre-fix shards update in place without cascade-deleting `timeline_parts`.
                    let (item_id, existing_seq) = match &rec.id {
                        Some(raw_id) => {
                            let namespaced = format!("{sid}:{raw_id}");
                            let ns_seq = stmt_item_seq
                                .query_row(params![namespaced, sid], |r| r.get::<_, i64>(0))
                                .optional()
                                .map_err(io_err)?;
                            if ns_seq.is_some() {
                                (namespaced, ns_seq)
                            } else {
                                let legacy_seq = stmt_item_seq
                                    .query_row(params![raw_id, sid], |r| r.get::<_, i64>(0))
                                    .optional()
                                    .map_err(io_err)?;
                                if legacy_seq.is_some() {
                                    (raw_id.clone(), legacy_seq)
                                } else {
                                    (namespaced, None)
                                }
                            }
                        }
                        None => {
                            let fallback =
                                format!("{sid}-d-{}-{}", rec.turn_id, rec.index.max(idx as u32));
                            let fb_seq = stmt_item_seq
                                .query_row(params![fallback, sid], |r| r.get::<_, i64>(0))
                                .optional()
                                .map_err(io_err)?;
                            (fallback, fb_seq)
                        }
                    };
                    if replace_all {
                        retained_ids.insert(item_id.clone());
                    }
                    resolved.push((item_id, existing_seq, rec));
                }

                // 增量在已落盘尾部消息之前插入通知时（例如冷折叠紫线插在用户消息 "OK" 上方），
                // 先通过负区间中转把锚点及之后的 `seq` 整体顺移，再把新行填入腾出的空位，
                // 全程不触碰 FTS5 列，避免触发 `timeline_au` 重建且保证 `UNIQUE(session_id, seq)` 安全。
                let delta_insert_anchor: Option<(usize, i64)> =
                    if !replace_all && resolved.len() > 1 && resolved[0].1.is_none() {
                        resolved[1..]
                            .iter()
                            .enumerate()
                            .find_map(|(offset, (_, seq, _))| {
                                (*seq).filter(|&s| s >= 0).map(|s| (offset + 1, s))
                            })
                    } else {
                        None
                    };
                if let Some((shift_count, anchor_seq)) = delta_insert_anchor {
                    let shift = shift_count as i64;
                    tx.execute(
                        "UPDATE timeline_items SET seq = -(seq + 1) WHERE session_id = ?1 AND seq >= ?2",
                        params![sid, anchor_seq],
                    )
                    .map_err(io_err)?;
                    tx.execute(
                        "UPDATE timeline_items SET seq = -seq + ?2 WHERE session_id = ?1 AND seq < 0",
                        params![sid, shift - 1],
                    )
                    .map_err(io_err)?;
                    tx.execute(
                        "UPDATE session_heads
                         SET next_seq = MAX(next_seq, (SELECT COALESCE(MAX(seq), 0) + 1 FROM timeline_items WHERE session_id = ?1))
                         WHERE id = ?1",
                        params![sid],
                    )
                    .map_err(io_err)?;
                }

                for (pos, (item_id, existing_seq, rec)) in resolved.into_iter().enumerate() {
                    let stop_reason: Option<String> = None;
                    if existing_seq.is_some() {
                        stmt_update_item
                            .execute(params![
                                item_id,
                                sid,
                                rec.content,
                                rec.reasoning,
                                rec.tool_name,
                                rec.tool_args,
                                rec.tool_output_idx,
                                i64::from(rec.is_error),
                                rec.elapsed_ms.map(|v| v as i64),
                                rec.notice_kind,
                                rec.severity,
                                rec.created_at as i64,
                            ])
                            .map_err(io_err)?;
                    } else {
                        let allocated: i64 = match delta_insert_anchor {
                            Some((shift_count, anchor_seq)) if pos < shift_count => {
                                anchor_seq + pos as i64
                            }
                            _ => stmt_alloc_seq
                                .query_row(params![sid], |row| row.get(0))
                                .map_err(io_err)?,
                        };
                        stmt_insert_item
                            .execute(params![
                                item_id,
                                sid,
                                allocated,
                                rec.turn_id as i64,
                                rec.role,
                                i64::from(rec.synthetic),
                                i64::from(!rec.synthetic && !rec.is_steer),
                                rec.content,
                                rec.reasoning,
                                rec.tool_name,
                                rec.tool_args,
                                rec.tool_output_idx,
                                stop_reason,
                                i64::from(rec.is_error),
                                rec.elapsed_ms.map(|v| v as i64),
                                rec.notice_kind,
                                rec.severity,
                                rec.created_at as i64,
                            ])
                            .map_err(io_err)?;
                    }
                }
            }
            if replace_all {
                let existing_ids: Vec<String> = {
                    let mut stmt = tx
                        .prepare_cached("SELECT id FROM timeline_items WHERE session_id = ?1")
                        .map_err(io_err)?;
                    let out = stmt
                        .query_map(params![sid], |row| row.get::<_, String>(0))
                        .map_err(io_err)?
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .map_err(io_err)?;
                    out
                };
                let mut stmt_delete_item = tx
                    .prepare_cached("DELETE FROM timeline_items WHERE id = ?1")
                    .map_err(io_err)?;
                for old_id in existing_ids {
                    if !retained_ids.contains(&old_id) {
                        stmt_delete_item
                            .execute(params![old_id])
                            .map_err(io_err)?;
                    }
                }
            }
            Ok(())
        })
    }

    /// Delete shard rows first, mark deleted in `catalog.db`, then release `blob_refs` (2-phase GC).
    pub fn delete_session_hard(&self, session_id: &str) -> io::Result<()> {
        let sid = session_id.to_string();
        self.engine.shard(session_id)?.write_immediate(move |tx| {
            tx.execute(
                "DELETE FROM session_doc_chunks WHERE session_id = ?1",
                params![sid],
            )
            .map_err(io_err)?;
            tx.execute(
                "DELETE FROM session_docs WHERE session_id = ?1",
                params![sid],
            )
            .map_err(io_err)?;
            tx.execute("DELETE FROM session_heads WHERE id = ?1", params![sid])
                .map_err(io_err)?;
            Ok(())
        })?;
        super::inputs::invalidate_sqlite_cache(self.engine.data_dir(), session_id);
        super::manager::invalidate_inflight_cache_for_session(session_id);
        invalidate_context_snapshot_cache(self.engine.data_dir(), session_id);
        let sid_cat = session_id.to_string();
        let ts = now_ms().max(0);
        self.engine.catalog.write_immediate(move |tx| {
            tx.execute(
                "UPDATE sessions SET deleted_at_ms = ?2, generation = generation + 1 WHERE id = ?1",
                params![sid_cat, ts],
            )
            .map_err(io_err)?;
            tx.execute(
                "DELETE FROM session_leases WHERE session_id = ?1",
                params![sid_cat],
            )
            .map_err(io_err)?;
            tx.execute(
                "DELETE FROM kv_state WHERE namespace = 'inflight_snapshot' AND key = ?1",
                params![sid_cat],
            )
            .map_err(io_err)?;
            tx.execute(
                "DELETE FROM kv_state WHERE namespace = 'catalog_ext' AND key = ?1",
                params![sid_cat],
            )
            .map_err(io_err)?;
            Ok(())
        })?;
        bump_sqlite_catalog_epoch();
        self.blobs.release_session_refs(session_id);
        Ok(())
    }

    /// Search `catalog.db` by exact ID, short prefix, title (`sessions_fts` or `<3` char `LIKE`),
    /// and `last_sent_at_ms` keyset pagination.
    pub fn search_sessions(
        &self,
        project_bucket: Option<&str>,
        query: Option<&str>,
        before_sent_at_ms: Option<u64>,
        limit: usize,
    ) -> io::Result<Vec<SqliteSessionSummary>> {
        let cap = limit.clamp(1, 200) as i64;
        let upper = before_sent_at_ms.map(|v| v as i64).unwrap_or(i64::MAX);
        let needle = query.map(str::trim).filter(|s| !s.is_empty());
        self.engine.catalog.with_reader(|conn| {
            let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<SqliteSessionSummary> {
                Ok(SqliteSessionSummary {
                    id: row.get(0)?,
                    shard_id: row.get::<_, i64>(1)?.max(0) as usize,
                    project_bucket: row.get(2)?,
                    working_dir: row.get(3)?,
                    name: row.get(4)?,
                    origin: row.get(5)?,
                    parent_id: row.get(6)?,
                    turn_count: row.get::<_, i64>(7)?.max(0) as u64,
                    message_count: row.get::<_, i64>(8)?.max(0) as u64,
                    has_error: row.get::<_, i64>(9)? != 0,
                    generation: row.get::<_, i64>(10)?.max(0) as u64,
                    created_at_ms: row.get::<_, i64>(11)?.max(0) as u64,
                    last_sent_at_ms: row.get::<_, i64>(12)?.max(0) as u64,
                    updated_at_ms: row.get::<_, i64>(13)?.max(0) as u64,
                })
            };
            let bucket_filter = project_bucket.unwrap_or("");
            let use_bucket = !bucket_filter.is_empty();
            let rows: Vec<SqliteSessionSummary> = if let Some(q) = needle {
                if q.chars().count() >= 3 {
                    let fts_q = format!("\"{}\"", q.replace('"', "\"\""));
                    let mut stmt = conn
                        .prepare(
                            "SELECT s.id, s.shard_id, s.project_bucket, s.working_dir, s.name,
                                    s.origin, s.parent_id, s.turn_count, s.message_count,
                                    s.has_error, s.generation, s.created_at_ms,
                                    s.last_sent_at_ms, s.updated_at_ms
                             FROM sessions_fts f
                             JOIN sessions s ON s.doc_id = f.rowid
                             WHERE sessions_fts MATCH ?1
                               AND s.deleted_at_ms IS NULL
                               AND (?2 = 0 OR s.project_bucket = ?3)
                               AND s.last_sent_at_ms < ?4
                             ORDER BY s.last_sent_at_ms DESC, s.id DESC
                             LIMIT ?5",
                        )
                        .map_err(io_err)?;
                    let out: Vec<SqliteSessionSummary> = stmt
                        .query_map(
                            params![fts_q, i64::from(use_bucket), bucket_filter, upper, cap],
                            map_row,
                        )
                        .map_err(io_err)?
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .map_err(io_err)?;
                    out
                } else {
                    let like = format!("%{q}%");
                    let mut stmt = conn
                        .prepare(
                            "SELECT id, shard_id, project_bucket, working_dir, name, origin,
                                    parent_id, turn_count, message_count, has_error, generation,
                                    created_at_ms, last_sent_at_ms, updated_at_ms
                             FROM sessions
                             WHERE deleted_at_ms IS NULL
                               AND (?1 = 0 OR project_bucket = ?2)
                               AND last_sent_at_ms < ?3
                               AND (id LIKE ?4 OR name LIKE ?5)
                             ORDER BY last_sent_at_ms DESC, id DESC
                             LIMIT ?6",
                        )
                        .map_err(io_err)?;
                    let out: Vec<SqliteSessionSummary> = stmt
                        .query_map(
                            params![
                                i64::from(use_bucket),
                                bucket_filter,
                                upper,
                                format!("{q}%"),
                                like,
                                cap
                            ],
                            map_row,
                        )
                        .map_err(io_err)?
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .map_err(io_err)?;
                    out
                }
            } else {
                let mut stmt = conn
                    .prepare(
                        "SELECT id, shard_id, project_bucket, working_dir, name, origin,
                                parent_id, turn_count, message_count, has_error, generation,
                                created_at_ms, last_sent_at_ms, updated_at_ms
                         FROM sessions
                         WHERE deleted_at_ms IS NULL
                           AND (?1 = 0 OR project_bucket = ?2)
                           AND last_sent_at_ms < ?3
                         ORDER BY last_sent_at_ms DESC, id DESC
                         LIMIT ?4",
                    )
                    .map_err(io_err)?;
                let out: Vec<SqliteSessionSummary> = stmt
                    .query_map(
                        params![i64::from(use_bucket), bucket_filter, upper, cap],
                        map_row,
                    )
                    .map_err(io_err)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(io_err)?;
                out
            };
            Ok(rows)
        })
    }

    /// Fan out content search across all shards in parallel using FTS5 `trigram` (or `<3` char `LIKE`).
    pub fn search_timeline_parallel(
        &self,
        query: &str,
        limit_per_shard: usize,
        cancel: &AtomicBool,
    ) -> io::Result<Vec<TimelineSearchHit>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let use_fts = q.chars().count() >= 3;
        let cap = limit_per_shard.clamp(1, 100) as i64;
        let engine = &self.engine;
        let shard_count = engine.shard_count();
        let mut results: Vec<TimelineSearchHit> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..shard_count)
                .map(|idx| {
                    scope.spawn(move || -> Vec<TimelineSearchHit> {
                        if cancel.load(Ordering::Relaxed) {
                            return Vec::new();
                        }
                        let Ok(shard) = engine.shard_at(idx) else {
                            return Vec::new();
                        };
                        shard
                            .with_reader(|conn| {
                                if use_fts {
                                    let fts_q = format!("\"{}\"", q.replace('"', "\"\""));
                                    let mut stmt = conn
                                        .prepare(
                                            "SELECT t.session_id, t.id, t.seq, t.turn_id, t.role,
                                                    t.content_text, t.created_at_ms
                                             FROM timeline_fts f
                                             JOIN timeline_items t ON t.doc_id = f.rowid
                                             WHERE timeline_fts MATCH ?1
                                             ORDER BY t.created_at_ms DESC
                                             LIMIT ?2",
                                        )
                                        .map_err(io_err)?;
                                    let out: Vec<TimelineSearchHit> = stmt
                                        .query_map(params![fts_q, cap], |row| {
                                            Ok(TimelineSearchHit {
                                                session_id: row.get(0)?,
                                                item_id: row.get(1)?,
                                                seq: row.get::<_, i64>(2)?.max(0) as u64,
                                                turn_id: row.get::<_, i64>(3)?.max(0) as u64,
                                                role: row.get(4)?,
                                                content_text: row.get(5)?,
                                                created_at_ms: row.get::<_, i64>(6)?.max(0) as u64,
                                            })
                                        })
                                        .map_err(io_err)?
                                        .collect::<rusqlite::Result<Vec<_>>>()
                                        .map_err(io_err)?;
                                    Ok(out)
                                } else {
                                    let like = format!("%{q}%");
                                    let mut stmt = conn
                                        .prepare(
                                            "SELECT session_id, id, seq, turn_id, role,
                                                    content_text, created_at_ms
                                             FROM timeline_items
                                             WHERE content_text LIKE ?1
                                             ORDER BY created_at_ms DESC
                                             LIMIT ?2",
                                        )
                                        .map_err(io_err)?;
                                    let out: Vec<TimelineSearchHit> = stmt
                                        .query_map(params![like, cap], |row| {
                                            Ok(TimelineSearchHit {
                                                session_id: row.get(0)?,
                                                item_id: row.get(1)?,
                                                seq: row.get::<_, i64>(2)?.max(0) as u64,
                                                turn_id: row.get::<_, i64>(3)?.max(0) as u64,
                                                role: row.get(4)?,
                                                content_text: row.get(5)?,
                                                created_at_ms: row.get::<_, i64>(6)?.max(0) as u64,
                                            })
                                        })
                                        .map_err(io_err)?
                                        .collect::<rusqlite::Result<Vec<_>>>()
                                        .map_err(io_err)?;
                                    Ok(out)
                                }
                            })
                            .unwrap_or_default()
                    })
                })
                .collect();
            let mut merged = Vec::new();
            for h in handles {
                if let Ok(part) = h.join() {
                    merged.extend(part);
                }
            }
            merged
        });
        results.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::message::{ImageContent, Message};

    #[test]
    fn hundred_concurrent_sessions_never_cross_talk_reorder_or_lose_images() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let engine = Arc::new(ShardedSqliteEngine::open(&data_dir, Some(8)).unwrap());
        let blobs = Arc::new(GlobalBlobStore::open(data_dir.join("blobs")).unwrap());
        let store = Arc::new(SqliteSessionStore::new(
            Arc::clone(&engine),
            Arc::clone(&blobs),
        ));

        // Shard count mismatch must fail closed.
        assert!(ShardedSqliteEngine::open(&data_dir, Some(4)).is_err());

        let raw_png = vec![0x89, 0x50, 0x4E, 0x47, 10, 20, 30, 40];
        let b64 = base64::engine::general_purpose::STANDARD.encode(&raw_png);
        let cancel = AtomicBool::new(false);

        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for s_idx in 0..100usize {
                let st = Arc::clone(&store);
                let b64_c = b64.clone();
                handles.push(scope.spawn(move || {
                    let sid = format!("sess-{s_idx:03}");
                    st.create_or_upsert_session(&SqliteSessionSummary {
                        id: sid.clone(),
                        shard_id: 0,
                        project_bucket: "proj-stress".into(),
                        working_dir: "/work".into(),
                        name: format!("Session {s_idx:03} needle_{s_idx:03}"),
                        origin: "manual".into(),
                        parent_id: None,
                        turn_count: 1,
                        message_count: 0,
                        has_error: false,
                        generation: 1,
                        created_at_ms: 1_000 + s_idx as u64,
                        last_sent_at_ms: 1_000 + s_idx as u64,
                        updated_at_ms: 1_000 + s_idx as u64,
                    })
                    .unwrap();

                    // Duplicate client_input_id must allocate only one row.
                    let first = NewTimelineItem {
                        id: format!("{sid}-m0"),
                        session_id: sid.clone(),
                        expected_generation: 1,
                        turn_id: 1,
                        role: "user".into(),
                        item_kind: "message".into(),
                        audience: "both".into(),
                        synthetic: false,
                        is_root_turn: true,
                        client_input_id: Some(format!("cid-{sid}-0")),
                        content_text: format!("alpha_{s_idx:03} hello"),
                        reasoning_text: None,
                        tool_name: None,
                        tool_args_idx: None,
                        tool_output_idx: None,
                        stop_reason: None,
                        is_error: false,
                        elapsed_ms: None,
                        notice_kind: None,
                        severity: None,
                        created_at_ms: 2_000 + s_idx as u64,
                        parts: vec![NewTimelinePart {
                            part_id: format!("{sid}-p0"),
                            part_kind: "image".into(),
                            call_id: None,
                            event_id: None,
                            image_media_type: Some("image/png".into()),
                            image_base64: Some(b64_c.clone()),
                            blob_sha256: None,
                            payload_json: None,
                        }],
                    };
                    let seq_a = st.append_timeline_item(&first).unwrap();
                    let seq_dup = st.append_timeline_item(&first).unwrap();
                    assert_eq!(seq_a, 1);
                    assert_eq!(seq_dup, 1);

                    for m in 1..6u64 {
                        let _ = st.upsert_stream_checkpoint(
                            &sid,
                            1,
                            seq_a,
                            format!("delta-{m}").as_bytes(),
                        );
                        let seq = st
                            .append_timeline_item(&NewTimelineItem {
                                id: format!("{sid}-m{m}"),
                                session_id: sid.clone(),
                                expected_generation: 1,
                                turn_id: 1,
                                role: if m % 2 == 0 { "user" } else { "assistant" }.into(),
                                item_kind: "message".into(),
                                audience: "both".into(),
                                synthetic: false,
                                is_root_turn: m % 2 == 0,
                                client_input_id: Some(format!("cid-{sid}-{m}")),
                                content_text: format!("msg-{s_idx:03}-{m}"),
                                reasoning_text: None,
                                tool_name: None,
                                tool_args_idx: None,
                                tool_output_idx: None,
                                stop_reason: None,
                                is_error: false,
                                elapsed_ms: None,
                                notice_kind: None,
                                severity: None,
                                created_at_ms: 2_000 + s_idx as u64 + m,
                                parts: Vec::new(),
                            })
                            .unwrap();
                        assert_eq!(seq, m + 1);
                    }

                    let mut msg = Message::user("snap");
                    msg.images.push(ImageContent::new("image/png", &b64_c));
                    let mut snap = SessionSnapshot::new(vec![msg]);
                    snap.cache_epoch = 3;
                    snap.turn_counter = 2;
                    snap.request_counter = 9;
                    st.save_context_snapshot(&sid, &snap).unwrap();
                    let loaded = st.load_context_snapshot(&sid).unwrap().unwrap();
                    assert_eq!(loaded.messages[0].images[0].data, b64_c);
                    let head_counters: (i64, i64, i64) = st
                        .engine
                        .shard(&sid)
                        .unwrap()
                        .with_reader(|conn| {
                            conn.query_row(
                                "SELECT cache_epoch, turn_counter, request_counter FROM session_heads WHERE id = ?1",
                                params![sid],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                            )
                            .map_err(io_err)
                        })
                        .unwrap();
                    assert_eq!(head_counters, (3, 2, 9));

                    let page = st.read_timeline_page(&sid, None, 20).unwrap();
                    assert_eq!(page.len(), 6);
                    assert!(page.iter().all(|item| item.session_id == sid));
                    let seqs: Vec<u64> = page.iter().map(|item| item.seq).collect();
                    assert_eq!(seqs, vec![1, 2, 3, 4, 5, 6]);
                    assert!(page[0].parts[0].blob_sha256.is_some());
                }));
            }
            for h in handles {
                h.join().unwrap();
            }
        });

        // Search checks: catalog FTS5 title search + parallel 8-shard timeline FTS5 search.
        let cat_hits = store
            .search_sessions(Some("proj-stress"), Some("needle_042"), None, 10)
            .unwrap();
        assert_eq!(cat_hits.len(), 1);
        assert_eq!(cat_hits[0].id, "sess-042");

        let tl_hits = store
            .search_timeline_parallel("alpha_077", 10, &cancel)
            .unwrap();
        assert_eq!(tl_hits.len(), 1);
        assert_eq!(tl_hits[0].session_id, "sess-077");

        // Fencing epoch drops stale writes after truncation.
        let new_gen = store.truncate_after_seq("sess-001", 2).unwrap();
        assert_eq!(new_gen, 2);
        let stale = store.append_timeline_item(&NewTimelineItem {
            id: "sess-001-stale".into(),
            session_id: "sess-001".into(),
            expected_generation: 1,
            turn_id: 2,
            role: "assistant".into(),
            item_kind: "message".into(),
            audience: "both".into(),
            synthetic: false,
            is_root_turn: false,
            client_input_id: None,
            content_text: "must be rejected".into(),
            reasoning_text: None,
            tool_name: None,
            tool_args_idx: None,
            tool_output_idx: None,
            stop_reason: None,
            is_error: false,
            elapsed_ms: None,
            notice_kind: None,
            severity: None,
            created_at_ms: 9_999,
            parts: Vec::new(),
        });
        assert!(stale.is_err());

        // Online hot backup via VACUUM INTO passes quick_check on every DB.
        let backup_dir = dir.path().join("backup");
        let files = engine.vacuum_backup_to(&backup_dir).unwrap();
        assert_eq!(files.len(), 9);
        engine.quick_check_all().unwrap();
        engine.checkpoint_and_optimize_all().unwrap();
        engine.graceful_shutdown();
    }

    #[test]
    fn append_session_doc_chunks_migrates_inline_serves_offsets_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let engine = Arc::new(ShardedSqliteEngine::open(&data_dir, Some(1)).unwrap());
        let blobs = Arc::new(GlobalBlobStore::open(data_dir.join("blobs")).unwrap());
        let store = SqliteSessionStore::new(Arc::clone(&engine), Arc::clone(&blobs));

        // 1. Fresh append path creates empty header + chunk 0.
        let line0 = "{\"i\":0,\"t\":\"你好\"}\n".as_bytes();
        let line1 = "{\"i\":1,\"t\":\"alpha\"}\n".as_bytes();
        let line2 = "{\"i\":2,\"t\":\"beta\"}\n".as_bytes();
        store
            .append_session_doc_bytes("s-fresh", "display_log", line0, 1024)
            .unwrap();
        store
            .append_session_doc_bytes("s-fresh", "display_log", b"", 1024)
            .unwrap();
        store
            .append_session_doc_bytes("s-fresh", "display_log", line1, 1024)
            .unwrap();
        store
            .append_session_doc_bytes("s-fresh", "display_log", line2, 1024)
            .unwrap();

        let mut expected = Vec::new();
        expected.extend_from_slice(line0);
        expected.extend_from_slice(line1);
        expected.extend_from_slice(line2);

        assert_eq!(
            store.load_session_doc("s-fresh", "display_log").unwrap(),
            Some(expected.clone())
        );
        let (raw_len, _) = store
            .stat_session_doc("s-fresh", "display_log")
            .unwrap()
            .unwrap();
        assert_eq!(raw_len, expected.len() as u64);

        let (header_blob, chunk_meta): (Vec<u8>, Vec<(i64, i64, i64)>) = engine
            .shard("s-fresh")
            .unwrap()
            .with_reader(|conn| {
                let blob: Vec<u8> = conn
                    .query_row(
                        "SELECT payload_blob FROM session_docs WHERE session_id='s-fresh' AND doc_kind='display_log'",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(io_err)?;
                let mut stmt = conn
                    .prepare(
                        "SELECT chunk_idx, byte_offset, length(payload)
                         FROM session_doc_chunks
                         WHERE session_id='s-fresh' AND doc_kind='display_log'
                         ORDER BY chunk_idx ASC",
                    )
                    .map_err(io_err)?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .map_err(io_err)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(io_err)?;
                Ok((blob, rows))
            })
            .unwrap();
        assert!(header_blob.is_empty());
        assert_eq!(
            chunk_meta,
            vec![
                (0, 0, line0.len() as i64),
                (1, line0.len() as i64, line1.len() as i64),
                (2, (line0.len() + line1.len()) as i64, line2.len() as i64),
            ]
        );

        // Offset reads: start, chunk boundary, mid-chunk, EOF, past EOF.
        for off in [
            0u64,
            line0.len() as u64,
            (line0.len() + 3) as u64,
            expected.len() as u64,
        ] {
            let got = store
                .load_session_doc_from_offset("s-fresh", "display_log", off)
                .unwrap()
                .unwrap();
            assert_eq!(got, expected[off as usize..]);
        }
        assert!(store
            .load_session_doc_from_offset("s-fresh", "display_log", expected.len() as u64 + 1)
            .unwrap()
            .is_none());

        // Size limit rejects cleanly without mutating chunks or raw_len.
        assert!(store
            .append_session_doc_bytes("s-fresh", "display_log", b"too-big", expected.len() + 2)
            .is_err());
        assert_eq!(
            store
                .stat_session_doc("s-fresh", "display_log")
                .unwrap()
                .unwrap()
                .0,
            expected.len() as u64
        );

        // 2. Legacy inline row splits once on first append and stays readable across atomic updates.
        let legacy = b"legacy-line-0\n";
        store
            .save_session_doc("s-legacy", "transcript", legacy)
            .unwrap();
        // Offset read works before migration too.
        assert_eq!(
            store
                .load_session_doc_from_offset("s-legacy", "transcript", 7)
                .unwrap(),
            Some(b"line-0\n".to_vec())
        );
        store
            .append_session_doc_bytes("s-legacy", "transcript", b"next\n", 1024)
            .unwrap();
        assert_eq!(
            store.load_session_doc("s-legacy", "transcript").unwrap(),
            Some(b"legacy-line-0\nnext\n".to_vec())
        );
        store
            .update_session_doc_atomic("s-legacy", "transcript", |cur| {
                assert_eq!(cur, Some(b"legacy-line-0\nnext\n".to_vec()));
                Ok((SessionDocMutation::Set(b"rewritten\n".to_vec()), ()))
            })
            .unwrap();
        let legacy_chunks_after_set: i64 = engine
            .shard("s-legacy")
            .unwrap()
            .with_reader(|conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM session_doc_chunks WHERE session_id='s-legacy'",
                    [],
                    |r| r.get(0),
                )
                .map_err(io_err)
            })
            .unwrap();
        assert_eq!(legacy_chunks_after_set, 0);

        // 3. Delete paths leave zero orphan chunks.
        store.delete_session_doc("s-fresh", "display_log").unwrap();
        store
            .append_session_doc_bytes("s-del", "display_log", b"x\n", 1024)
            .unwrap();
        store.delete_session_hard("s-del").unwrap();
        let leftover_chunks: i64 = engine
            .shard("s-fresh")
            .unwrap()
            .with_reader(|conn| {
                conn.query_row("SELECT COUNT(*) FROM session_doc_chunks", [], |r| r.get(0))
                    .map_err(io_err)
            })
            .unwrap();
        assert_eq!(leftover_chunks, 0);
        engine.graceful_shutdown();
    }

    #[test]
    fn index_timeline_rows_skips_unchanged_fts_updates_and_supports_delta_insert() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Arc::new(ShardedSqliteEngine::open(dir.path(), Some(1)).unwrap());
        let blobs = Arc::new(GlobalBlobStore::open(dir.path().join("blobs")).unwrap());
        let store = SqliteSessionStore::new(Arc::clone(&engine), blobs);
        let sid = "s-tl-diff";
        engine
            .shard(sid)
            .unwrap()
            .write_immediate(move |tx| {
                tx.execute(
                    "INSERT INTO session_heads (id, generation, next_seq, cache_epoch, turn_counter, request_counter, meta_json, updated_at_ms)
                     VALUES (?1, 1, 1, 0, 0, 0, '{}', 1)",
                    params![sid],
                )
                .map_err(io_err)?;
                Ok(())
            })
            .unwrap();

        let make_row =
            |id: &str, role: &str, content: &str, turn_id: u64, created_at: u64| TimelineIndexRow {
                id: Some(id.to_string()),
                turn_id,
                index: turn_id as u32,
                role: role.to_string(),
                content: content.to_string(),
                reasoning: None,
                tool_name: None,
                tool_args: None,
                tool_output_idx: None,
                synthetic: false,
                is_steer: false,
                is_error: false,
                elapsed_ms: None,
                notice_kind: None,
                severity: None,
                created_at,
            };

        let initial = vec![
            make_row("u1", "user", "alpha_query_token", 1, 100),
            make_row("a1", "assistant", "beta_answer_token", 1, 200),
            make_row("u2", "user", "gamma_followup_token", 2, 300),
        ];
        store.index_timeline_rows(sid, initial, true).unwrap();

        // 记录无变更前后的写连接 `total_changes()`，证明未改动行不会触发 `timeline_au` 重写 FTS5。
        let before_write: i64 = engine
            .shard(sid)
            .unwrap()
            .write_immediate(|tx| {
                tx.query_row("SELECT total_changes()", [], |r| r.get(0))
                    .map_err(io_err)
            })
            .unwrap();

        let same_rows = vec![
            make_row("u1", "user", "alpha_query_token", 1, 100),
            make_row("a1", "assistant", "beta_answer_token", 1, 200),
            make_row("u2", "user", "gamma_followup_token", 2, 300),
        ];
        store.index_timeline_rows(sid, same_rows, true).unwrap();

        let after_noop: i64 = engine
            .shard(sid)
            .unwrap()
            .write_immediate(|tx| {
                tx.query_row("SELECT total_changes()", [], |r| r.get(0))
                    .map_err(io_err)
            })
            .unwrap();
        assert_eq!(
            after_noop, before_write,
            "unchanged rows must not execute UPDATE or fire timeline_au FTS5 trigger"
        );

        // 单行内容变更应准确同步至 FTS5，且未改动行仍保留。
        let updated_rows = vec![
            make_row("u1", "user", "alpha_query_token", 1, 100),
            make_row("a1", "assistant", "delta_updated_token", 1, 200),
            make_row("u2", "user", "gamma_followup_token", 2, 300),
        ];
        store.index_timeline_rows(sid, updated_rows, true).unwrap();
        let hits = engine
            .shard(sid)
            .unwrap()
            .with_reader(|conn| {
                let old_cnt: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM timeline_fts WHERE timeline_fts MATCH 'beta_answer_token'",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(io_err)?;
                let new_cnt: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM timeline_fts WHERE timeline_fts MATCH 'delta_updated_token'",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(io_err)?;
                Ok((old_cnt, new_cnt))
            })
            .unwrap();
        assert_eq!(hits, (0, 1));

        // 增量写入单条通知（replace_all = false）应保留既有 3 行并让新通知可被 FTS5 命中。
        let mut notice = make_row(
            "compact:epoch:3",
            "assistant",
            "cold_fold_notice_token",
            1,
            250,
        );
        notice.notice_kind = Some("compaction".to_string());
        store.index_timeline_rows(sid, vec![notice], false).unwrap();
        let final_counts = engine
            .shard(sid)
            .unwrap()
            .with_reader(|conn| {
                let total: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM timeline_items WHERE session_id = ?1",
                        params![sid],
                        |r| r.get(0),
                    )
                    .map_err(io_err)?;
                let fts_notice: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM timeline_fts WHERE timeline_fts MATCH 'cold_fold_notice_token'",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(io_err)?;
                Ok((total, fts_notice))
            })
            .unwrap();
        assert_eq!(final_counts, (4, 1));
        engine.graceful_shutdown();
    }

    #[test]
    fn index_timeline_rows_delta_insert_before_existing_tail_preserves_order() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Arc::new(ShardedSqliteEngine::open(dir.path(), Some(1)).unwrap());
        let blobs = Arc::new(GlobalBlobStore::open(dir.path().join("blobs")).unwrap());
        let store = SqliteSessionStore::new(Arc::clone(&engine), blobs);
        let sid = "s-tl-insert-order";
        engine
            .shard(sid)
            .unwrap()
            .write_immediate(move |tx| {
                tx.execute(
                    "INSERT INTO session_heads (id, generation, next_seq, cache_epoch, turn_counter, request_counter, meta_json, updated_at_ms)
                     VALUES (?1, 1, 1, 0, 0, 0, '{}', 1)",
                    params![sid],
                )
                .map_err(io_err)?;
                Ok(())
            })
            .unwrap();

        let make_row =
            |id: &str, role: &str, content: &str, turn_id: u64, created_at: u64| TimelineIndexRow {
                id: Some(id.to_string()),
                turn_id,
                index: turn_id as u32,
                role: role.to_string(),
                content: content.to_string(),
                reasoning: None,
                tool_name: None,
                tool_args: None,
                tool_output_idx: None,
                synthetic: false,
                is_steer: false,
                is_error: false,
                elapsed_ms: None,
                notice_kind: None,
                severity: None,
                created_at,
            };

        store
            .index_timeline_rows(
                sid,
                vec![
                    make_row("u1", "user", "first_prompt", 1, 100),
                    make_row("a1", "assistant", "first_reply", 1, 200),
                    make_row("u2", "user", "ok_followup_token", 2, 300),
                ],
                true,
            )
            .unwrap();

        // 模拟冷折叠通知插在已落盘的 "OK"（seq=3）之前：delta 同时携带 [notice, u2]。
        let mut notice = make_row(
            "compact:epoch:7",
            "assistant",
            "cold_fold_notice_token",
            2,
            250,
        );
        notice.notice_kind = Some("compaction".to_string());
        store
            .index_timeline_rows(
                sid,
                vec![notice, make_row("u2", "user", "ok_followup_token", 2, 300)],
                false,
            )
            .unwrap();

        // 之后再追加一条新消息，验证 `next_seq` 已同步推进且无 UNIQUE 冲突。
        store
            .index_timeline_rows(
                sid,
                vec![make_row("a2", "assistant", "second_reply", 2, 350)],
                false,
            )
            .unwrap();

        let (ordered, fts_ok, fts_notice, next_seq) = engine
            .shard(sid)
            .unwrap()
            .with_reader(|conn| {
                let mut stmt = conn
                    .prepare(
                        "SELECT id, seq FROM timeline_items WHERE session_id = ?1 ORDER BY seq ASC",
                    )
                    .map_err(io_err)?;
                let rows: Vec<(String, i64)> = stmt
                    .query_map(params![sid], |r| Ok((r.get(0)?, r.get(1)?)))
                    .map_err(io_err)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(io_err)?;
                let fts_ok: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM timeline_fts WHERE timeline_fts MATCH 'ok_followup_token'",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(io_err)?;
                let fts_notice: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM timeline_fts WHERE timeline_fts MATCH 'cold_fold_notice_token'",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(io_err)?;
                let next_seq: i64 = conn
                    .query_row(
                        "SELECT next_seq FROM session_heads WHERE id = ?1",
                        params![sid],
                        |r| r.get(0),
                    )
                    .map_err(io_err)?;
                Ok((rows, fts_ok, fts_notice, next_seq))
            })
            .unwrap();

        assert_eq!(
            ordered,
            vec![
                (format!("{sid}:u1"), 1),
                (format!("{sid}:a1"), 2),
                (format!("{sid}:compact:epoch:7"), 3),
                (format!("{sid}:u2"), 4),
                (format!("{sid}:a2"), 5),
            ]
        );
        assert_eq!(fts_ok, 1);
        assert_eq!(fts_notice, 1);
        assert_eq!(next_seq, 6);
        engine.graceful_shutdown();
    }

    #[test]
    fn splice_session_doc_tail_rewrites_only_tail_chunks_and_preserves_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let engine = Arc::new(ShardedSqliteEngine::open(&data_dir, Some(1)).unwrap());
        let blobs = Arc::new(GlobalBlobStore::open(data_dir.join("blobs")).unwrap());
        let store = SqliteSessionStore::new(Arc::clone(&engine), blobs);

        let l0 = b"{\"seq\":1}\n";
        let l1 = b"{\"seq\":2}\n";
        let l2 = b"{\"seq\":3}\n";
        store
            .append_session_doc_bytes("s-sp", "display_log", l0, 4096)
            .unwrap();
        store
            .append_session_doc_bytes("s-sp", "display_log", l1, 4096)
            .unwrap();
        store
            .append_session_doc_bytes("s-sp", "display_log", l2, 4096)
            .unwrap();

        let splice_off = (l0.len() + l1.len()) as u64;
        let replacement = b"{\"seq\":3,\"notice\":1}\n{\"seq\":4}\n";
        let ok = store
            .splice_session_doc_tail("s-sp", "display_log", splice_off, replacement, 4096)
            .unwrap();
        assert!(ok);

        let mut want = Vec::new();
        want.extend_from_slice(l0);
        want.extend_from_slice(l1);
        want.extend_from_slice(replacement);
        assert_eq!(
            store.load_session_doc("s-sp", "display_log").unwrap(),
            Some(want.clone())
        );
        assert_eq!(
            store
                .load_session_doc_from_offset("s-sp", "display_log", splice_off)
                .unwrap(),
            Some(replacement.to_vec())
        );

        // 验证前两个 chunk 未被删除重写（原 chunk_idx 与 byte_offset 保持不变）。
        let chunks: Vec<(i64, i64, i64)> = engine
            .shard("s-sp")
            .unwrap()
            .with_reader(|conn| {
                let mut stmt = conn
                    .prepare(
                        "SELECT chunk_idx, byte_offset, length(payload)
                         FROM session_doc_chunks
                         WHERE session_id='s-sp' AND doc_kind='display_log'
                         ORDER BY chunk_idx ASC",
                    )
                    .map_err(io_err)?;
                let out = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .map_err(io_err)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(io_err)?;
                Ok(out)
            })
            .unwrap();
        assert_eq!(
            chunks,
            vec![
                (0, 0, l0.len() as i64),
                (1, l0.len() as i64, l1.len() as i64),
                (2, splice_off as i64, replacement.len() as i64),
            ]
        );

        // 中间偏移裁剪（保留 chunk 1 前半段）也应精确无损。
        let mid_off = (l0.len() + 3) as u64;
        let mid_tail = b"MID_TAIL\n";
        assert!(store
            .splice_session_doc_tail("s-sp", "display_log", mid_off, mid_tail, 4096)
            .unwrap());
        let mut want_mid = Vec::new();
        want_mid.extend_from_slice(l0);
        want_mid.extend_from_slice(&l1[..3]);
        want_mid.extend_from_slice(mid_tail);
        assert_eq!(
            store.load_session_doc("s-sp", "display_log").unwrap(),
            Some(want_mid)
        );

        // 旧式单 blob 文档必须返回 Ok(false) 且保持原数据不变，交给调用方回退全量重写。
        store
            .save_session_doc("s-inline", "display_log", l0)
            .unwrap();
        assert!(!store
            .splice_session_doc_tail("s-inline", "display_log", 0, replacement, 4096)
            .unwrap());
        assert_eq!(
            store.load_session_doc("s-inline", "display_log").unwrap(),
            Some(l0.to_vec())
        );
        engine.graceful_shutdown();
    }

    #[test]
    fn inflight_snapshot_index_avoids_waking_cold_shards_after_backfill() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let blobs = Arc::new(GlobalBlobStore::open(data_dir.join("blobs")).unwrap());
        {
            let engine = Arc::new(ShardedSqliteEngine::open(&data_dir, Some(4)).unwrap());
            let store = SqliteSessionStore::new(Arc::clone(&engine), Arc::clone(&blobs));
            store
                .save_session_doc("s-present", "snapshot_inflight", b"{}")
                .unwrap();
            // Simulate a pre-upgrade DB before the sentinel is recorded.
            engine
                .catalog
                .write_immediate(|tx| {
                    tx.execute("DELETE FROM kv_state WHERE namespace IN ('app', 'inflight_snapshot') AND key IN ('inflight_index_v1', 's-present')", [])
                        .map_err(io_err)?;
                    Ok(())
                })
                .unwrap();
            assert!(store.has_inflight_snapshot_indexed("s-present").unwrap());
            assert!(!store.has_inflight_snapshot_indexed("s-absent").unwrap());
            engine.graceful_shutdown();
        }
        // Reopen fresh: checking absent and present markers must open zero shards.
        let engine = Arc::new(ShardedSqliteEngine::open(&data_dir, Some(4)).unwrap());
        let store = SqliteSessionStore::new(Arc::clone(&engine), blobs);
        assert_eq!(engine.open_shard_count(), 0);
        assert!(!store.has_inflight_snapshot_indexed("s-absent").unwrap());
        assert!(store.has_inflight_snapshot_indexed("s-present").unwrap());
        assert_eq!(
            engine.open_shard_count(),
            0,
            "indexed inflight lookups must stay strictly inside catalog.db"
        );
        // Deleting the inflight doc clears the marker too.
        store
            .delete_session_doc("s-present", "snapshot_inflight")
            .unwrap();
        assert!(!store.has_inflight_snapshot_indexed("s-present").unwrap());
        engine.graceful_shutdown();
    }

    #[test]
    fn list_catalog_rows_reads_strictly_from_catalog_after_backfill() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let blobs = Arc::new(GlobalBlobStore::open(data_dir.join("blobs")).unwrap());
        let mk_summary = |id: &str, name: &str| SqliteSessionSummary {
            id: id.to_string(),
            shard_id: 0,
            project_bucket: "bucket-a".to_string(),
            working_dir: "E:/repo".to_string(),
            name: name.to_string(),
            origin: "manual".to_string(),
            parent_id: None,
            turn_count: 2,
            message_count: 5,
            has_error: false,
            generation: 1,
            created_at_ms: 1000,
            last_sent_at_ms: 2000,
            updated_at_ms: 2000,
        };
        {
            let engine = Arc::new(ShardedSqliteEngine::open(&data_dir, Some(4)).unwrap());
            let store = SqliteSessionStore::new(Arc::clone(&engine), Arc::clone(&blobs));
            let s_ext = mk_summary("s-ext", "Extended");
            let meta_ext = serde_json::json!({
                "id": "s-ext",
                "fork_info": { "root_id": "root-1", "independent": false },
                "reasoning_effort": "high",
                "thinking_budget": 4096
            })
            .to_string();
            store
                .commit_session_aggregate(
                    &s_ext,
                    &meta_ext,
                    None,
                    None,
                    Some("m1"),
                    Some("auto"),
                    None,
                    None,
                )
                .unwrap();
            let s_indep = mk_summary("s-indep", "Independent Fork");
            let meta_indep = serde_json::json!({
                "id": "s-indep",
                "fork_info": { "root_id": "root-2", "independent": true }
            })
            .to_string();
            store
                .commit_session_aggregate(&s_indep, &meta_indep, None, None, None, None, None, None)
                .unwrap();
            // Simulate pre-upgrade DB missing `catalog_ext_v1` and `catalog_ext`.
            engine
                .catalog
                .write_immediate(|tx| {
                    tx.execute(
                        "DELETE FROM kv_state WHERE namespace IN ('app', 'catalog_ext') AND key IN ('catalog_ext_v1', 's-ext')",
                        [],
                    )
                    .map_err(io_err)?;
                    Ok(())
                })
                .unwrap();
            let rows = store.list_catalog_rows().unwrap();
            assert_eq!(rows.len(), 2);
            let ext = rows.iter().find(|r| r.id == "s-ext").unwrap();
            assert_eq!(ext.fork_root_id.as_deref(), Some("root-1"));
            assert_eq!(ext.reasoning_effort.as_deref(), Some("high"));
            assert_eq!(ext.thinking_budget, Some(4096));
            let indep = rows.iter().find(|r| r.id == "s-indep").unwrap();
            assert_eq!(indep.fork_root_id, None);
            engine.graceful_shutdown();
        }
        // Reopen fresh: listing entire catalog must open zero shards.
        let engine = Arc::new(ShardedSqliteEngine::open(&data_dir, Some(4)).unwrap());
        let store = SqliteSessionStore::new(Arc::clone(&engine), blobs);
        assert_eq!(engine.open_shard_count(), 0);
        let rows = store.list_catalog_rows().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            engine.open_shard_count(),
            0,
            "cold catalog scan must read strictly from catalog.db"
        );
        let ext = rows.iter().find(|r| r.id == "s-ext").unwrap();
        assert_eq!(ext.preferred_model.as_deref(), Some("m1"));
        assert_eq!(ext.approval_mode.as_deref(), Some("auto"));
        assert_eq!(ext.fork_root_id.as_deref(), Some("root-1"));
        assert_eq!(ext.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(ext.thinking_budget, Some(4096));
        engine.graceful_shutdown();
    }
}
