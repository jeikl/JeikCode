//! Unified Stage 3 observability & evaluation SQLite ledger (`data/telemetry.db`).
//!
//! Architecture:
//! - Single dedicated OS writer thread (`jeikcode-telemetry-writer`) draining a bounded
//!   `sync_channel` with a **10 ms micro-batch** window (max 256 commands) committed inside
//!   one `BEGIN IMMEDIATE` transaction (`TransactionBehavior::Immediate`).
//! - Never blocks Tokio worker threads or chat turns on writes (`try_send` fail-open with
//!   atomic drop counting and rate-limited warnings).
//! - Readers open short-lived `SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX` connections
//!   with `busy_timeout = 5000`; `flush_if_dirty()` does a single atomic compare when idle
//!   and guarantees read-your-own-writes consistency when writes are in flight.
//! - Default TTL pruning keeps `trace_spans`, `trace_errors_fts`, and `model_switches` for
//!   14 days and `eval_round_deltas` for 2 days capped at 64 MiB (oldest rows first; pause
//!   automatic pruning with `JEIKCODE_TELEMETRY_DISABLE_PRUNE=1`), then drains freed pages
//!   via bounded `PRAGMA incremental_vacuum` passes.
//!   Durable KV tables (`session_telemetry_kv` and `provider_activity`) are never TTL-pruned.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use jeikcode_kernel::message::Message;
use jeikcode_kernel::provider::ChatOptions;
use jeikcode_kernel::stream::TokenUsage;
use rusqlite::{params, Connection, OpenFlags, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

use super::blob_store::{
    compress_zstd_bytes, decompress_zstd_bytes, default_telemetry_db_path_for, sha256_hex,
};
use super::eval_trace::{TraceRecord, EVAL_TRACE_VERSION};
use super::manager::SessionTelemetry;
use super::model_switch_log::ModelSwitchRecord;
use super::now_ms;
use super::tool_metrics::{ToolMetricRecord, ToolMetricStatus, TOOL_METRIC_VERSION};

/// Default TTL for high-volume observability rows (14 days).
pub const DEFAULT_TELEMETRY_TTL_MS: u64 = 14 * 24 * 3600 * 1000;
/// Default TTL for heavy per-round lossless replay rows in `eval_round_deltas` (2 days).
pub const DEFAULT_EVAL_ROUND_DELTA_TTL_MS: u64 = 2 * 24 * 3600 * 1000;
/// Default payload cap for `eval_round_deltas` (64 MiB), pruning oldest rows first when exceeded.
pub const DEFAULT_EVAL_ROUND_DELTA_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Env var to temporarily disable automatic `telemetry.db` TTL pruning during ops/diagnostics.
pub const TELEMETRY_DISABLE_PRUNE_ENV: &str = "JEIKCODE_TELEMETRY_DISABLE_PRUNE";
const TELEMETRY_VACUUM_FREELIST_THRESHOLD: i64 = 1_000;
const TELEMETRY_VACUUM_BATCH_PAGES: u32 = 4_000;
const TELEMETRY_VACUUM_MAX_BATCHES: usize = 32;
const WRITER_QUEUE_CAPACITY: usize = 1_024;
const BATCH_WINDOW: Duration = Duration::from_millis(10);
const MAX_BATCH_SIZE: usize = 256;
const AUTO_PRUNE_INTERVAL: Duration = Duration::from_secs(6 * 3600);
const DROP_WARN_EVERY: u64 = 256;

/// Returns `true` when automatic `telemetry.db` TTL pruning is paused via env var.
pub fn telemetry_prune_disabled() -> bool {
    std::env::var(TELEMETRY_DISABLE_PRUNE_ENV)
        .ok()
        .is_some_and(|raw| {
            matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "on" | "yes"
            )
        })
}

static SHARED_TELEMETRY_DBS: OnceLock<Mutex<HashMap<PathBuf, Arc<TelemetryDb>>>> = OnceLock::new();

/// Non-blocking count of open shared telemetry DB handles.
/// Non-blocking `PRAGMA shrink_memory` across all cached `telemetry.db` writer actors.
pub fn shrink_memory_shared_telemetry_dbs() {
    let Some(map) = SHARED_TELEMETRY_DBS.get() else {
        return;
    };
    let Ok(guard) = map.try_lock() else {
        return;
    };
    for db in guard.values() {
        db.try_shrink_memory();
    }
}

pub fn shared_telemetry_dbs_stats() -> serde_json::Value {
    let Some(map) = SHARED_TELEMETRY_DBS.get() else {
        return serde_json::json!({ "count": 0 });
    };
    match map.try_lock() {
        Ok(guard) => serde_json::json!({ "count": guard.len() }),
        Err(_) => serde_json::json!({ "contended": true }),
    }
}

/// Compact row returned by [`TelemetryDb::read_trace_spans`].
#[derive(Clone, Debug, PartialEq)]
pub struct TraceSpanRow {
    pub span_id: String,
    pub parent_span_id: Option<String>,
    pub root_session_id: String,
    pub agent_run_id: String,
    pub parent_call_id: Option<String>,
    pub turn_id: u64,
    pub round_index: u32,
    pub call_id: Option<String>,
    pub event_id: Option<String>,
    pub kind: String,
    pub name: String,
    pub started_at_ms: u64,
    pub first_token_ms: Option<u64>,
    pub reasoning_elapsed_ms: Option<u64>,
    pub ended_at_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    pub switch_ms: u64,
    pub approval_wait_ms: u64,
    pub status: String,
    pub error_kind: Option<String>,
    pub error_message: Option<String>,
    pub target_resource: Option<String>,
    pub repaired_args: bool,
    pub truncated: bool,
    pub result_bytes: Option<usize>,
    pub detail_json: Option<String>,
}

/// Repeated-failure cluster surfaced by [`TelemetryDb::detect_repeat_failures`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoopSuspect {
    pub turn_id: u64,
    pub name: String,
    pub target_resource: String,
    pub result_hash: String,
    pub repeat_count: usize,
}

/// Full-text search hit returned by [`TelemetryDb::search_trace_errors`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceErrorHit {
    pub span_id: String,
    pub root_session_id: String,
    pub error_kind: Option<String>,
    pub name: String,
    pub error_message: String,
}

/// Lossless row loaded from `eval_round_deltas`.
#[derive(Clone, Debug)]
pub struct EvalRoundDeltaRow {
    pub seq: u64,
    pub turn_id: u64,
    pub round_index: u32,
    pub request_id: u64,
    pub cache_epoch: u64,
    pub provider: String,
    pub model: String,
    pub context_bundle_sha256: String,
    pub options_json: String,
    pub total_non_sys_msgs: usize,
    pub prefix_keep: usize,
    pub messages_delta_blob: Vec<u8>,
    pub ttft_ms: Option<u64>,
    pub reasoning_elapsed_ms: Option<u64>,
    pub elapsed_ms: Option<u64>,
    pub tokens_in: u32,
    pub tokens_cached: u32,
    pub tokens_out: u32,
    pub used_tokens: u32,
    pub ctx_window: u32,
    pub utilization: Option<f32>,
    pub finish_reason: Option<String>,
    pub provider_model: Option<String>,
    pub provider_response_id: Option<String>,
    pub response_msg_blob: Option<Vec<u8>>,
    pub created_at_ms: u64,
}

/// Persisted `provider_activity` timestamp and usage-count tuple.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderActivityRow {
    pub entity_kind: String,
    pub entity_id: String,
    pub last_used_at: i64,
    pub created_at: i64,
    pub use_count: i64,
}

/// New span payload queued onto the telemetry writer actor.
#[derive(Clone, Debug)]
pub struct SpanWrite {
    pub span_id: String,
    pub parent_span_id: Option<String>,
    pub root_session_id: String,
    pub agent_run_id: String,
    pub parent_call_id: Option<String>,
    pub turn_id: u64,
    pub round_index: u32,
    pub part_id: Option<String>,
    pub event_id: Option<String>,
    pub call_id: Option<String>,
    pub kind: String,
    pub name: String,
    pub started_at_ms: u64,
    pub first_token_ms: Option<u64>,
    pub reasoning_elapsed_ms: Option<u64>,
    pub ended_at_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    pub switch_ms: u64,
    pub approval_wait_ms: u64,
    pub status: String,
    pub error_kind: Option<String>,
    pub error_message: Option<String>,
    pub http_status: Option<i64>,
    pub retry_attempt: u32,
    pub backoff_ms: u64,
    pub target_resource: Option<String>,
    pub args_hash: Option<String>,
    pub result_hash: Option<String>,
    pub repaired_args: bool,
    pub truncated: bool,
    pub result_bytes: Option<usize>,
    pub is_repeat_failure: bool,
    pub utilization: Option<f32>,
    pub stop_reason: Option<String>,
    pub tokens_in: u32,
    pub tokens_out: u32,
    pub tokens_cached: u32,
    pub detail_json: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct ToolDetailMeta {
    #[serde(default)]
    v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    background_kind: Option<jeikcode_kernel::tool::TaskKind>,
}

/// Correlation IDs linking spans across subagent trees.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpanLinkage {
    pub root_session_id: String,
    pub agent_run_id: String,
    pub parent_call_id: Option<String>,
    pub parent_span_id: Option<String>,
}

impl SpanLinkage {
    pub fn resolve<'a>(&'a self, fallback_session_id: &'a str) -> (&'a str, &'a str) {
        let root = if self.root_session_id.is_empty() {
            fallback_session_id
        } else {
            self.root_session_id.as_str()
        };
        let agent = if self.agent_run_id.is_empty() {
            fallback_session_id
        } else {
            self.agent_run_id.as_str()
        };
        (root, agent)
    }
}

struct RoundRequestWrite {
    session_id: String,
    linkage: Option<SpanLinkage>,
    seq: u64,
    ts_ms: u64,
    turn_id: u64,
    round: u32,
    request_id: u64,
    cache_epoch: u64,
    provider: String,
    model: String,
    context_bundle_sha256: String,
    options_json: String,
    total_non_sys_msgs: usize,
    prefix_keep: usize,
    messages_delta_blob: Vec<u8>,
}

struct RoundResponseWrite {
    session_id: String,
    linkage: Option<SpanLinkage>,
    ts_ms: u64,
    turn_id: u64,
    round: u32,
    request_id: u64,
    ttft_ms: Option<u64>,
    reasoning_elapsed_ms: u64,
    elapsed_ms: u64,
    tokens: TokenUsage,
    used_tokens: u32,
    ctx_window: u32,
    utilization: f32,
    finish_reason: String,
    provider_model: Option<String>,
    provider_response_id: Option<String>,
    response_msg_blob: Vec<u8>,
}

struct RoundAttemptWrite {
    session_id: String,
    linkage: Option<SpanLinkage>,
    ts_ms: u64,
    turn_id: u64,
    round: u32,
    request_id: u64,
    model: String,
    status: String,
    http_status: Option<i64>,
    retry_attempt: u32,
    backoff_ms: u64,
    duration_ms: Option<u64>,
    error_kind: Option<String>,
    error_message: Option<String>,
    detail_json: Option<String>,
}

enum TelemetryWriteCmd {
    Span {
        seq: u64,
        span: Box<SpanWrite>,
    },
    ToolMetric {
        seq: u64,
        session_id: String,
        linkage: Option<SpanLinkage>,
        record: Box<ToolMetricRecord>,
    },
    RoundRequest {
        seq: u64,
        req: Box<RoundRequestWrite>,
    },
    RoundResponse {
        seq: u64,
        resp: Box<RoundResponseWrite>,
    },
    RoundAttempt {
        seq: u64,
        attempt: Box<RoundAttemptWrite>,
    },
    ModelSwitch {
        seq: u64,
        session_id: String,
        record: Box<ModelSwitchRecord>,
    },
    SessionTelemetry {
        seq: u64,
        session_id: String,
        payload_json: String,
        rev: u64,
        updated_at_ms: u64,
    },
    ProviderActivityUpsert {
        seq: u64,
        entity_kind: String,
        entity_id: String,
        last_used_at: i64,
        created_at: i64,
        use_count: i64,
    },
    ProviderActivityRename {
        seq: u64,
        entity_kind: String,
        old_id: String,
        new_id: String,
    },
    ProviderActivityRemove {
        seq: u64,
        entity_kind: String,
        entity_id: String,
    },
    DeleteSession {
        seq: u64,
        session_id: String,
    },
    MarkRewound {
        seq: u64,
        session_id: String,
        from_turn_id: u64,
    },
    SetMeta {
        seq: u64,
        key: String,
        value: String,
    },
    Flush {
        ack: SyncSender<()>,
    },
    Prune {
        max_age_ms: u64,
        eval_max_age_ms: u64,
        eval_max_bytes: Option<u64>,
        ack: SyncSender<usize>,
    },
    ShrinkMemory,
}

impl TelemetryWriteCmd {
    fn seq(&self) -> Option<u64> {
        match self {
            Self::Span { seq, .. }
            | Self::ToolMetric { seq, .. }
            | Self::RoundRequest { seq, .. }
            | Self::RoundResponse { seq, .. }
            | Self::RoundAttempt { seq, .. }
            | Self::ModelSwitch { seq, .. }
            | Self::SessionTelemetry { seq, .. }
            | Self::ProviderActivityUpsert { seq, .. }
            | Self::ProviderActivityRename { seq, .. }
            | Self::ProviderActivityRemove { seq, .. }
            | Self::DeleteSession { seq, .. }
            | Self::MarkRewound { seq, .. }
            | Self::SetMeta { seq, .. } => Some(*seq),
            Self::Flush { .. } | Self::Prune { .. } | Self::ShrinkMemory => None,
        }
    }
}

/// Thread-safe handle to a single `data/telemetry.db` writer actor + read-only query helper.
pub struct TelemetryDb {
    db_path: PathBuf,
    tx: SyncSender<TelemetryWriteCmd>,
    enqueued_seq: AtomicU64,
    committed_seq: Arc<AtomicU64>,
    dropped_writes: AtomicU64,
}

fn open_writer_conn(db_path: &Path) -> Result<Connection, rusqlite::Error> {
    if let Some(parent) = db_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    // Set `auto_vacuum = INCREMENTAL` BEFORE enabling WAL so fresh databases honor it.
    conn.execute_batch(
        "PRAGMA auto_vacuum = INCREMENTAL;
         PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA temp_store = MEMORY;
         PRAGMA busy_timeout = 5000;
         PRAGMA cache_size = -1024;
         PRAGMA journal_size_limit = 67108864;
         PRAGMA wal_autocheckpoint = 1000;",
    )?;
    migrate_schema(&mut conn)?;
    Ok(conn)
}

fn migrate_schema(conn: &mut Connection) -> Result<(), rusqlite::Error> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < 1 {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS trace_spans (
                 span_id              TEXT PRIMARY KEY,
                 parent_span_id       TEXT,
                 root_session_id      TEXT NOT NULL,
                 agent_run_id         TEXT NOT NULL,
                 parent_call_id       TEXT,
                 turn_id              INTEGER NOT NULL DEFAULT 0,
                 round_index          INTEGER NOT NULL DEFAULT 0,
                 part_id              TEXT,
                 event_id             TEXT,
                 call_id              TEXT,
                 kind                 TEXT NOT NULL,
                 name                 TEXT NOT NULL,
                 started_at_ms        INTEGER NOT NULL,
                 first_token_ms       INTEGER,
                 reasoning_elapsed_ms INTEGER,
                 ended_at_ms          INTEGER,
                 duration_ms          INTEGER,
                 switch_ms            INTEGER DEFAULT 0,
                 approval_wait_ms     INTEGER DEFAULT 0,
                 status               TEXT NOT NULL,
                 error_kind           TEXT,
                 error_message        TEXT,
                 http_status          INTEGER,
                 retry_attempt        INTEGER DEFAULT 0,
                 backoff_ms           INTEGER DEFAULT 0,
                 target_resource      TEXT,
                 args_hash            TEXT,
                 result_hash          TEXT,
                 repaired_args        INTEGER NOT NULL DEFAULT 0,
                 truncated            INTEGER NOT NULL DEFAULT 0,
                 result_bytes         INTEGER,
                 is_repeat_failure    INTEGER NOT NULL DEFAULT 0,
                 utilization          REAL,
                 stop_reason          TEXT,
                 rewound              INTEGER NOT NULL DEFAULT 0,
                 tokens_in            INTEGER DEFAULT 0,
                 tokens_out           INTEGER DEFAULT 0,
                 tokens_cached        INTEGER DEFAULT 0,
                 detail_json          TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_spans_timeline
                 ON trace_spans(root_session_id, turn_id, started_at_ms);
             CREATE INDEX IF NOT EXISTS idx_spans_agent
                 ON trace_spans(agent_run_id, started_at_ms);
             CREATE INDEX IF NOT EXISTS idx_spans_parent_call
                 ON trace_spans(parent_call_id) WHERE parent_call_id IS NOT NULL;
             CREATE INDEX IF NOT EXISTS idx_spans_part
                 ON trace_spans(part_id) WHERE part_id IS NOT NULL;
             CREATE INDEX IF NOT EXISTS idx_spans_event
                 ON trace_spans(event_id) WHERE event_id IS NOT NULL;
             CREATE INDEX IF NOT EXISTS idx_spans_call
                 ON trace_spans(call_id) WHERE call_id IS NOT NULL;
             CREATE INDEX IF NOT EXISTS idx_spans_anomalies
                 ON trace_spans(status, error_kind, http_status, started_at_ms DESC)
                 WHERE status != 'ok';
             CREATE INDEX IF NOT EXISTS idx_spans_duration
                 ON trace_spans(kind, name, duration_ms DESC)
                 WHERE duration_ms IS NOT NULL;
             CREATE INDEX IF NOT EXISTS idx_spans_loop
                 ON trace_spans(root_session_id, turn_id, name, target_resource, result_hash)
                 WHERE target_resource IS NOT NULL;

             CREATE TABLE IF NOT EXISTS eval_round_deltas (
                 id                    INTEGER PRIMARY KEY AUTOINCREMENT,
                 session_id            TEXT NOT NULL,
                 eval_seq              INTEGER NOT NULL,
                 turn_id               INTEGER NOT NULL,
                 round_index           INTEGER NOT NULL,
                 request_id            INTEGER NOT NULL,
                 cache_epoch           INTEGER NOT NULL,
                 provider              TEXT NOT NULL,
                 model                 TEXT NOT NULL,
                 context_bundle_sha256 TEXT NOT NULL,
                 options_json          TEXT NOT NULL,
                 total_non_sys_msgs    INTEGER NOT NULL,
                 prefix_keep           INTEGER NOT NULL,
                 messages_delta_blob   BLOB NOT NULL,
                 ttft_ms               INTEGER,
                 reasoning_elapsed_ms  INTEGER,
                 elapsed_ms            INTEGER,
                 tokens_in             INTEGER DEFAULT 0,
                 tokens_cached         INTEGER DEFAULT 0,
                 tokens_out            INTEGER DEFAULT 0,
                 used_tokens           INTEGER DEFAULT 0,
                 ctx_window            INTEGER DEFAULT 0,
                 utilization           REAL,
                 finish_reason         TEXT,
                 provider_model        TEXT,
                 provider_response_id  TEXT,
                 response_item_id      TEXT,
                 response_msg_blob     BLOB,
                 rewound               INTEGER NOT NULL DEFAULT 0,
                 created_at_ms         INTEGER NOT NULL
             );
             CREATE UNIQUE INDEX IF NOT EXISTS idx_eval_session_seq
                 ON eval_round_deltas(session_id, eval_seq);
             CREATE INDEX IF NOT EXISTS idx_eval_turn_round
                 ON eval_round_deltas(session_id, turn_id, round_index);
             CREATE INDEX IF NOT EXISTS idx_eval_bundle
                 ON eval_round_deltas(context_bundle_sha256);

             CREATE VIRTUAL TABLE IF NOT EXISTS trace_errors_fts USING fts5(
                 span_id UNINDEXED,
                 root_session_id UNINDEXED,
                 error_kind UNINDEXED,
                 name,
                 error_message,
                 detail_json,
                 tokenize = 'unicode61'
             );

             CREATE TABLE IF NOT EXISTS session_telemetry_kv (
                 session_id    TEXT PRIMARY KEY,
                 payload_json  TEXT NOT NULL,
                 rev           INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS provider_activity (
                 entity_kind  TEXT NOT NULL,
                 entity_id    TEXT NOT NULL,
                 last_used_at INTEGER NOT NULL,
                 created_at   INTEGER NOT NULL,
                 use_count    INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (entity_kind, entity_id)
             );

             CREATE TABLE IF NOT EXISTS model_switches (
                 id               INTEGER PRIMARY KEY AUTOINCREMENT,
                 session_id       TEXT NOT NULL,
                 provider         TEXT NOT NULL,
                 model            TEXT NOT NULL,
                 reasoning_effort TEXT,
                 status           TEXT NOT NULL,
                 requested_at     INTEGER NOT NULL,
                 applied_at       INTEGER,
                 message_id       TEXT,
                 wait_ms          INTEGER
             );
             CREATE INDEX IF NOT EXISTS idx_model_switches_session
                 ON model_switches(session_id, id);",
        )?;
    }
    if version < 2 {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS telemetry_meta (
                 key   TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );
             PRAGMA user_version = 2;",
        )?;
    }
    if version < 3 {
        let mut existing = std::collections::HashSet::new();
        {
            let mut stmt = tx.prepare("PRAGMA table_info(model_switches)")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
            for name in rows.flatten() {
                existing.insert(name);
            }
        }
        for col in ["context_window", "max_tokens", "thinking_budget"] {
            if !existing.contains(col) {
                tx.execute(
                    &format!("ALTER TABLE model_switches ADD COLUMN {col} INTEGER"),
                    [],
                )?;
            }
        }
        tx.execute_batch("PRAGMA user_version = 3;")?;
    }
    if version < 4 {
        let mut existing = std::collections::HashSet::new();
        {
            let mut stmt = tx.prepare("PRAGMA table_info(provider_activity)")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
            for name in rows.flatten() {
                existing.insert(name);
            }
        }
        if !existing.contains("use_count") {
            tx.execute(
                "ALTER TABLE provider_activity ADD COLUMN use_count INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        tx.execute_batch("PRAGMA user_version = 4;")?;
    }
    tx.commit()?;
    Ok(())
}

fn tool_status_to_span_status(status: ToolMetricStatus) -> &'static str {
    match status {
        ToolMetricStatus::Running => "running",
        ToolMetricStatus::Done => "ok",
        ToolMetricStatus::Error => "error",
        ToolMetricStatus::Incomplete => "incomplete",
        ToolMetricStatus::Promoted => "promoted",
        ToolMetricStatus::Detached => "detached",
    }
}

fn span_status_to_tool_status(status: &str) -> ToolMetricStatus {
    match status {
        "running" => ToolMetricStatus::Running,
        "ok" | "done" => ToolMetricStatus::Done,
        "error" => ToolMetricStatus::Error,
        "incomplete" => ToolMetricStatus::Incomplete,
        "promoted" => ToolMetricStatus::Promoted,
        "detached" => ToolMetricStatus::Detached,
        _ => ToolMetricStatus::Running,
    }
}

fn apply_span(tx: &Transaction<'_>, span: &SpanWrite) -> Result<(), rusqlite::Error> {
    tx.execute(
        "INSERT INTO trace_spans (
             span_id, parent_span_id, root_session_id, agent_run_id, parent_call_id,
             turn_id, round_index, part_id, event_id, call_id, kind, name,
             started_at_ms, first_token_ms, reasoning_elapsed_ms, ended_at_ms, duration_ms,
             switch_ms, approval_wait_ms, status, error_kind, error_message, http_status,
             retry_attempt, backoff_ms, target_resource, args_hash, result_hash,
             repaired_args, truncated, result_bytes, is_repeat_failure, utilization,
             stop_reason, tokens_in, tokens_out, tokens_cached, detail_json
         ) VALUES (
             ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
             ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23,
             ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34,
             ?35, ?36, ?37, ?38
         )
         ON CONFLICT(span_id) DO UPDATE SET
             turn_id = CASE WHEN excluded.turn_id > 0 THEN excluded.turn_id ELSE trace_spans.turn_id END,
             round_index = CASE WHEN excluded.round_index > 0 THEN excluded.round_index ELSE trace_spans.round_index END,
             first_token_ms = COALESCE(excluded.first_token_ms, trace_spans.first_token_ms),
             reasoning_elapsed_ms = COALESCE(excluded.reasoning_elapsed_ms, trace_spans.reasoning_elapsed_ms),
             ended_at_ms = COALESCE(excluded.ended_at_ms, trace_spans.ended_at_ms),
             duration_ms = COALESCE(excluded.duration_ms, trace_spans.duration_ms),
             switch_ms = MAX(excluded.switch_ms, trace_spans.switch_ms),
             approval_wait_ms = MAX(excluded.approval_wait_ms, trace_spans.approval_wait_ms),
             status = excluded.status,
             error_kind = CASE WHEN excluded.status = 'ok' THEN excluded.error_kind ELSE COALESCE(excluded.error_kind, trace_spans.error_kind) END,
             error_message = CASE WHEN excluded.status = 'ok' THEN excluded.error_message ELSE COALESCE(excluded.error_message, trace_spans.error_message) END,
             http_status = CASE WHEN excluded.status = 'ok' THEN excluded.http_status ELSE COALESCE(excluded.http_status, trace_spans.http_status) END,
             retry_attempt = MAX(excluded.retry_attempt, trace_spans.retry_attempt),
             backoff_ms = MAX(excluded.backoff_ms, trace_spans.backoff_ms),
             target_resource = COALESCE(excluded.target_resource, trace_spans.target_resource),
             args_hash = COALESCE(excluded.args_hash, trace_spans.args_hash),
             result_hash = COALESCE(excluded.result_hash, trace_spans.result_hash),
             repaired_args = MAX(excluded.repaired_args, trace_spans.repaired_args),
             truncated = MAX(excluded.truncated, trace_spans.truncated),
             result_bytes = COALESCE(excluded.result_bytes, trace_spans.result_bytes),
             is_repeat_failure = MAX(excluded.is_repeat_failure, trace_spans.is_repeat_failure),
             utilization = COALESCE(excluded.utilization, trace_spans.utilization),
             stop_reason = COALESCE(excluded.stop_reason, trace_spans.stop_reason),
             tokens_in = MAX(excluded.tokens_in, trace_spans.tokens_in),
             tokens_out = MAX(excluded.tokens_out, trace_spans.tokens_out),
             tokens_cached = MAX(excluded.tokens_cached, trace_spans.tokens_cached),
             detail_json = COALESCE(excluded.detail_json, trace_spans.detail_json)",
        params![
            span.span_id,
            span.parent_span_id,
            span.root_session_id,
            span.agent_run_id,
            span.parent_call_id,
            span.turn_id as i64,
            i64::from(span.round_index),
            span.part_id,
            span.event_id,
            span.call_id,
            span.kind,
            span.name,
            span.started_at_ms as i64,
            span.first_token_ms.map(|v| v as i64),
            span.reasoning_elapsed_ms.map(|v| v as i64),
            span.ended_at_ms.map(|v| v as i64),
            span.duration_ms.map(|v| v as i64),
            span.switch_ms as i64,
            span.approval_wait_ms as i64,
            span.status,
            span.error_kind,
            span.error_message,
            span.http_status,
            i64::from(span.retry_attempt),
            span.backoff_ms as i64,
            span.target_resource,
            span.args_hash,
            span.result_hash,
            i64::from(span.repaired_args),
            i64::from(span.truncated),
            span.result_bytes.map(|v| v as i64),
            i64::from(span.is_repeat_failure),
            span.utilization.map(f64::from),
            span.stop_reason,
            i64::from(span.tokens_in),
            i64::from(span.tokens_out),
            i64::from(span.tokens_cached),
            span.detail_json,
        ],
    )?;

    if matches!(
        span.status.as_str(),
        "error" | "timeout" | "incomplete" | "cancelled" | "deny" | "timed_out"
    ) || (span.error_message.is_some() && span.status != "ok")
    {
        let _ = tx.execute(
            "DELETE FROM trace_errors_fts WHERE span_id = ?1",
            params![span.span_id],
        );
        let msg = span
            .error_message
            .as_deref()
            .unwrap_or(span.status.as_str());
        let _ = tx.execute(
            "INSERT INTO trace_errors_fts (
                 span_id, root_session_id, error_kind, name, error_message, detail_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                span.span_id,
                span.root_session_id,
                span.error_kind,
                span.name,
                msg,
                span.detail_json.as_deref().unwrap_or(""),
            ],
        );
    } else if span.status == "ok" {
        let _ = tx.execute(
            "DELETE FROM trace_errors_fts WHERE span_id = ?1",
            params![span.span_id],
        );
    }
    Ok(())
}

fn apply_command(tx: &Transaction<'_>, cmd: TelemetryWriteCmd) -> Result<(), rusqlite::Error> {
    match cmd {
        TelemetryWriteCmd::Span { span, .. } => apply_span(tx, &span),
        TelemetryWriteCmd::ToolMetric {
            session_id,
            linkage,
            record,
            ..
        } => {
            let status = tool_status_to_span_status(record.status);
            let error_kind = match record.status {
                ToolMetricStatus::Error => Some("tool_error".to_string()),
                ToolMetricStatus::Incomplete => Some("incomplete".to_string()),
                _ => None,
            };
            let error_message = match record.status {
                ToolMetricStatus::Error => Some(
                    record
                        .error_message
                        .clone()
                        .filter(|s| !s.is_empty())
                        .or_else(|| record.target_hint.clone())
                        .unwrap_or_else(|| format!("{} failed", record.name)),
                ),
                ToolMetricStatus::Incomplete => Some(format!("{} incomplete", record.name)),
                _ => None,
            };
            let result_hash = if matches!(
                record.status,
                ToolMetricStatus::Error | ToolMetricStatus::Incomplete
            ) {
                let sig = format!(
                    "{}:{}:{}",
                    record.name,
                    status,
                    record
                        .error_message
                        .as_deref()
                        .or(record.target_hint.as_deref())
                        .unwrap_or("")
                );
                Some(sha256_hex(sig.as_bytes())[..16].to_string())
            } else {
                None
            };
            let detail_json = serde_json::to_string(&ToolDetailMeta {
                v: record.v,
                task_id: record.task_id,
                background_kind: record.background_kind,
            })
            .ok();
            let (root_sid, agent_sid) = linkage
                .as_ref()
                .map(|l| l.resolve(&session_id))
                .unwrap_or((session_id.as_str(), session_id.as_str()));
            let span = SpanWrite {
                span_id: format!("tool:{session_id}:{}", record.call_id),
                parent_span_id: linkage.as_ref().and_then(|l| l.parent_span_id.clone()),
                root_session_id: root_sid.to_string(),
                agent_run_id: agent_sid.to_string(),
                parent_call_id: linkage.as_ref().and_then(|l| l.parent_call_id.clone()),
                turn_id: record.turn_id.unwrap_or(0),
                round_index: record.round.unwrap_or(0),
                part_id: None,
                event_id: None,
                call_id: Some(record.call_id),
                kind: "tool_call".to_string(),
                name: record.name,
                started_at_ms: record.started_at,
                first_token_ms: None,
                reasoning_elapsed_ms: None,
                ended_at_ms: record.finished_at,
                duration_ms: record.duration_ms,
                switch_ms: record.switch_ms,
                approval_wait_ms: record.approval_wait_ms.unwrap_or(0),
                status: status.to_string(),
                error_kind,
                error_message,
                http_status: None,
                retry_attempt: 0,
                backoff_ms: 0,
                target_resource: record.target_hint,
                args_hash: None,
                result_hash,
                repaired_args: record.repaired_args.unwrap_or(false),
                truncated: record.truncated.unwrap_or(false),
                result_bytes: record.result_bytes,
                is_repeat_failure: false,
                utilization: None,
                stop_reason: None,
                tokens_in: 0,
                tokens_out: 0,
                tokens_cached: 0,
                detail_json,
            };
            apply_span(tx, &span)
        }
        TelemetryWriteCmd::RoundRequest { req, .. } => {
            tx.execute(
                "INSERT INTO eval_round_deltas (
                     session_id, eval_seq, turn_id, round_index, request_id, cache_epoch,
                     provider, model, context_bundle_sha256, options_json,
                     total_non_sys_msgs, prefix_keep, messages_delta_blob, created_at_ms
                 ) VALUES (
                     ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14
                 )
                 ON CONFLICT(session_id, eval_seq) DO UPDATE SET
                     context_bundle_sha256 = excluded.context_bundle_sha256,
                     options_json = excluded.options_json,
                     total_non_sys_msgs = excluded.total_non_sys_msgs,
                     prefix_keep = excluded.prefix_keep,
                     messages_delta_blob = excluded.messages_delta_blob,
                     created_at_ms = excluded.created_at_ms",
                params![
                    req.session_id,
                    req.seq as i64,
                    req.turn_id as i64,
                    i64::from(req.round),
                    req.request_id as i64,
                    req.cache_epoch as i64,
                    req.provider,
                    req.model,
                    req.context_bundle_sha256,
                    req.options_json,
                    req.total_non_sys_msgs as i64,
                    req.prefix_keep as i64,
                    req.messages_delta_blob,
                    req.ts_ms as i64,
                ],
            )?;
            let (root_sid, agent_sid) = req
                .linkage
                .as_ref()
                .map(|l| l.resolve(&req.session_id))
                .unwrap_or((req.session_id.as_str(), req.session_id.as_str()));
            let span = SpanWrite {
                span_id: format!(
                    "llm:{}:{}:{}:{}",
                    req.session_id, req.turn_id, req.round, req.request_id
                ),
                parent_span_id: req.linkage.as_ref().and_then(|l| l.parent_span_id.clone()),
                root_session_id: root_sid.to_string(),
                agent_run_id: agent_sid.to_string(),
                parent_call_id: req.linkage.as_ref().and_then(|l| l.parent_call_id.clone()),
                turn_id: req.turn_id,
                round_index: req.round,
                part_id: None,
                event_id: None,
                call_id: None,
                kind: "llm_request".to_string(),
                name: req.model,
                started_at_ms: req.ts_ms,
                first_token_ms: None,
                reasoning_elapsed_ms: None,
                ended_at_ms: None,
                duration_ms: None,
                switch_ms: 0,
                approval_wait_ms: 0,
                status: "in_progress".to_string(),
                error_kind: None,
                error_message: None,
                http_status: None,
                retry_attempt: 0,
                backoff_ms: 0,
                target_resource: None,
                args_hash: None,
                result_hash: None,
                repaired_args: false,
                truncated: false,
                result_bytes: None,
                is_repeat_failure: false,
                utilization: None,
                stop_reason: None,
                tokens_in: 0,
                tokens_out: 0,
                tokens_cached: 0,
                detail_json: None,
            };
            apply_span(tx, &span)
        }
        TelemetryWriteCmd::RoundResponse { resp, .. } => {
            let updated = tx.execute(
                "UPDATE eval_round_deltas SET
                     ttft_ms = ?1,
                     reasoning_elapsed_ms = ?2,
                     elapsed_ms = ?3,
                     tokens_in = ?4,
                     tokens_cached = ?5,
                     tokens_out = ?6,
                     used_tokens = ?7,
                     ctx_window = ?8,
                     utilization = ?9,
                     finish_reason = ?10,
                     provider_model = ?11,
                     provider_response_id = ?12,
                     response_msg_blob = ?13
                 WHERE session_id = ?14
                   AND turn_id = ?15
                   AND round_index = ?16
                   AND request_id = ?17",
                params![
                    resp.ttft_ms.map(|v| v as i64),
                    resp.reasoning_elapsed_ms as i64,
                    resp.elapsed_ms as i64,
                    i64::from(resp.tokens.prompt),
                    i64::from(resp.tokens.cached),
                    i64::from(resp.tokens.completion),
                    i64::from(resp.used_tokens),
                    i64::from(resp.ctx_window),
                    f64::from(resp.utilization),
                    resp.finish_reason,
                    resp.provider_model,
                    resp.provider_response_id,
                    resp.response_msg_blob,
                    resp.session_id,
                    resp.turn_id as i64,
                    i64::from(resp.round),
                    resp.request_id as i64,
                ],
            )?;
            if updated == 0 {
                // Keep standalone `on_model_response` records (e.g. when `on_request` was skipped).
                let fallback_seq = resp.request_id.max(1).saturating_add(1_000_000_000);
                tx.execute(
                    "INSERT INTO eval_round_deltas (
                         session_id, eval_seq, turn_id, round_index, request_id, cache_epoch,
                         provider, model, context_bundle_sha256, options_json,
                         total_non_sys_msgs, prefix_keep, messages_delta_blob,
                         ttft_ms, reasoning_elapsed_ms, elapsed_ms,
                         tokens_in, tokens_cached, tokens_out,
                         used_tokens, ctx_window, utilization, finish_reason,
                         provider_model, provider_response_id, response_msg_blob, created_at_ms
                     ) VALUES (
                         ?1, ?2, ?3, ?4, ?5, 0, '', '', '', '{}', 0, 0, X'',
                         ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19
                     )
                     ON CONFLICT(session_id, eval_seq) DO UPDATE SET
                         ttft_ms = excluded.ttft_ms,
                         reasoning_elapsed_ms = excluded.reasoning_elapsed_ms,
                         elapsed_ms = excluded.elapsed_ms,
                         tokens_in = excluded.tokens_in,
                         tokens_cached = excluded.tokens_cached,
                         tokens_out = excluded.tokens_out,
                         used_tokens = excluded.used_tokens,
                         ctx_window = excluded.ctx_window,
                         utilization = excluded.utilization,
                         finish_reason = excluded.finish_reason,
                         provider_model = excluded.provider_model,
                         provider_response_id = excluded.provider_response_id,
                         response_msg_blob = excluded.response_msg_blob",
                    params![
                        resp.session_id,
                        fallback_seq as i64,
                        resp.turn_id as i64,
                        i64::from(resp.round),
                        resp.request_id as i64,
                        resp.ttft_ms.map(|v| v as i64),
                        resp.reasoning_elapsed_ms as i64,
                        resp.elapsed_ms as i64,
                        i64::from(resp.tokens.prompt),
                        i64::from(resp.tokens.cached),
                        i64::from(resp.tokens.completion),
                        i64::from(resp.used_tokens),
                        i64::from(resp.ctx_window),
                        f64::from(resp.utilization),
                        resp.finish_reason,
                        resp.provider_model,
                        resp.provider_response_id,
                        resp.response_msg_blob,
                        resp.ts_ms as i64,
                    ],
                )?;
            }
            let (root_sid, agent_sid) = resp
                .linkage
                .as_ref()
                .map(|l| l.resolve(&resp.session_id))
                .unwrap_or((resp.session_id.as_str(), resp.session_id.as_str()));
            let llm_span = SpanWrite {
                span_id: format!(
                    "llm:{}:{}:{}:{}",
                    resp.session_id, resp.turn_id, resp.round, resp.request_id
                ),
                parent_span_id: resp.linkage.as_ref().and_then(|l| l.parent_span_id.clone()),
                root_session_id: root_sid.to_string(),
                agent_run_id: agent_sid.to_string(),
                parent_call_id: resp.linkage.as_ref().and_then(|l| l.parent_call_id.clone()),
                turn_id: resp.turn_id,
                round_index: resp.round,
                part_id: None,
                event_id: None,
                call_id: None,
                kind: "llm_request".to_string(),
                name: resp.provider_model.unwrap_or_default(),
                started_at_ms: resp.ts_ms.saturating_sub(resp.elapsed_ms),
                first_token_ms: resp.ttft_ms,
                reasoning_elapsed_ms: Some(resp.reasoning_elapsed_ms),
                ended_at_ms: Some(resp.ts_ms),
                duration_ms: Some(resp.elapsed_ms),
                switch_ms: 0,
                approval_wait_ms: 0,
                status: "ok".to_string(),
                error_kind: None,
                error_message: None,
                http_status: None,
                retry_attempt: 0,
                backoff_ms: 0,
                target_resource: None,
                args_hash: None,
                result_hash: None,
                repaired_args: false,
                truncated: false,
                result_bytes: None,
                is_repeat_failure: false,
                utilization: Some(resp.utilization),
                stop_reason: Some(resp.finish_reason),
                tokens_in: resp.tokens.prompt,
                tokens_out: resp.tokens.completion,
                tokens_cached: resp.tokens.cached,
                detail_json: None,
            };
            apply_span(tx, &llm_span)
        }
        TelemetryWriteCmd::RoundAttempt { seq, attempt } => {
            let (root_sid, agent_sid) = attempt
                .linkage
                .as_ref()
                .map(|l| l.resolve(&attempt.session_id))
                .unwrap_or((attempt.session_id.as_str(), attempt.session_id.as_str()));
            let parent_span_id = format!(
                "llm:{}:{}:{}:{}",
                attempt.session_id, attempt.turn_id, attempt.round, attempt.request_id
            );
            let span = SpanWrite {
                span_id: format!(
                    "llm_att:{}:{}:{}:{}:{}:{}",
                    attempt.session_id,
                    attempt.turn_id,
                    attempt.round,
                    attempt.request_id,
                    attempt.retry_attempt,
                    seq
                ),
                parent_span_id: Some(parent_span_id.clone()),
                root_session_id: root_sid.to_string(),
                agent_run_id: agent_sid.to_string(),
                parent_call_id: attempt
                    .linkage
                    .as_ref()
                    .and_then(|l| l.parent_call_id.clone()),
                turn_id: attempt.turn_id,
                round_index: attempt.round,
                part_id: None,
                event_id: None,
                call_id: None,
                kind: "llm_request".to_string(),
                name: attempt.model.clone(),
                started_at_ms: attempt
                    .ts_ms
                    .saturating_sub(attempt.duration_ms.unwrap_or(0)),
                first_token_ms: None,
                reasoning_elapsed_ms: None,
                ended_at_ms: Some(attempt.ts_ms),
                duration_ms: attempt.duration_ms,
                switch_ms: 0,
                approval_wait_ms: 0,
                status: attempt.status.clone(),
                error_kind: attempt.error_kind.clone(),
                error_message: attempt.error_message.clone(),
                http_status: attempt.http_status,
                retry_attempt: attempt.retry_attempt,
                backoff_ms: attempt.backoff_ms,
                target_resource: None,
                args_hash: None,
                result_hash: None,
                repaired_args: false,
                truncated: false,
                result_bytes: None,
                is_repeat_failure: false,
                utilization: None,
                stop_reason: None,
                tokens_in: 0,
                tokens_out: 0,
                tokens_cached: 0,
                detail_json: attempt.detail_json.clone(),
            };
            apply_span(tx, &span)?;
            if matches!(attempt.status.as_str(), "error" | "timeout" | "cancelled") {
                let parent_update = SpanWrite {
                    span_id: parent_span_id,
                    parent_span_id: attempt
                        .linkage
                        .as_ref()
                        .and_then(|l| l.parent_span_id.clone()),
                    root_session_id: root_sid.to_string(),
                    agent_run_id: agent_sid.to_string(),
                    parent_call_id: attempt
                        .linkage
                        .as_ref()
                        .and_then(|l| l.parent_call_id.clone()),
                    turn_id: attempt.turn_id,
                    round_index: attempt.round,
                    part_id: None,
                    event_id: None,
                    call_id: None,
                    kind: "llm_request".to_string(),
                    name: attempt.model,
                    started_at_ms: attempt
                        .ts_ms
                        .saturating_sub(attempt.duration_ms.unwrap_or(0)),
                    first_token_ms: None,
                    reasoning_elapsed_ms: None,
                    ended_at_ms: Some(attempt.ts_ms),
                    duration_ms: attempt.duration_ms,
                    switch_ms: 0,
                    approval_wait_ms: 0,
                    status: attempt.status,
                    error_kind: attempt.error_kind,
                    error_message: attempt.error_message,
                    http_status: attempt.http_status,
                    retry_attempt: attempt.retry_attempt,
                    backoff_ms: attempt.backoff_ms,
                    target_resource: None,
                    args_hash: None,
                    result_hash: None,
                    repaired_args: false,
                    truncated: false,
                    result_bytes: None,
                    is_repeat_failure: false,
                    utilization: None,
                    stop_reason: None,
                    tokens_in: 0,
                    tokens_out: 0,
                    tokens_cached: 0,
                    detail_json: None,
                };
                apply_span(tx, &parent_update)?;
            }
            Ok(())
        }
        TelemetryWriteCmd::ModelSwitch {
            session_id, record, ..
        } => {
            tx.execute(
                "INSERT INTO model_switches (
                     session_id, provider, model, reasoning_effort, status,
                     requested_at, applied_at, message_id, wait_ms,
                     context_window, max_tokens, thinking_budget
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    session_id,
                    record.provider,
                    record.model,
                    record.reasoning_effort,
                    record.status,
                    record.requested_at as i64,
                    record.applied_at.map(|v| v as i64),
                    record.message_id,
                    record.wait_ms.map(|v| v as i64),
                    record.context_window.map(i64::from),
                    record.max_tokens.map(i64::from),
                    record.thinking_budget.map(i64::from),
                ],
            )?;
            Ok(())
        }
        TelemetryWriteCmd::SessionTelemetry {
            session_id,
            payload_json,
            rev,
            updated_at_ms,
            ..
        } => {
            tx.execute(
                "INSERT INTO session_telemetry_kv (session_id, payload_json, rev, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(session_id) DO UPDATE SET
                     payload_json = excluded.payload_json,
                     rev = excluded.rev,
                     updated_at_ms = excluded.updated_at_ms",
                params![session_id, payload_json, rev as i64, updated_at_ms as i64],
            )?;
            Ok(())
        }
        TelemetryWriteCmd::ProviderActivityUpsert {
            entity_kind,
            entity_id,
            last_used_at,
            created_at,
            use_count,
            ..
        } => {
            tx.execute(
                "INSERT INTO provider_activity (entity_kind, entity_id, last_used_at, created_at, use_count)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(entity_kind, entity_id) DO UPDATE SET
                     last_used_at = MAX(excluded.last_used_at, provider_activity.last_used_at),
                     created_at = MAX(excluded.created_at, provider_activity.created_at),
                     use_count = MAX(excluded.use_count, provider_activity.use_count)",
                params![entity_kind, entity_id, last_used_at, created_at, use_count],
            )?;
            Ok(())
        }
        TelemetryWriteCmd::ProviderActivityRename {
            entity_kind,
            old_id,
            new_id,
            ..
        } => {
            if let Ok((last_used_at, created_at, use_count)) = tx.query_row(
                "SELECT last_used_at, created_at, use_count FROM provider_activity
                 WHERE entity_kind = ?1 AND entity_id = ?2",
                params![entity_kind, old_id],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            ) {
                tx.execute(
                    "DELETE FROM provider_activity WHERE entity_kind = ?1 AND entity_id = ?2",
                    params![entity_kind, old_id],
                )?;
                tx.execute(
                    "INSERT INTO provider_activity (entity_kind, entity_id, last_used_at, created_at, use_count)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(entity_kind, entity_id) DO UPDATE SET
                         last_used_at = MAX(excluded.last_used_at, provider_activity.last_used_at),
                         created_at = MAX(excluded.created_at, provider_activity.created_at),
                         use_count = MAX(excluded.use_count, provider_activity.use_count)",
                    params![entity_kind, new_id, last_used_at, created_at, use_count],
                )?;
            }
            Ok(())
        }
        TelemetryWriteCmd::ProviderActivityRemove {
            entity_kind,
            entity_id,
            ..
        } => {
            tx.execute(
                "DELETE FROM provider_activity WHERE entity_kind = ?1 AND entity_id = ?2",
                params![entity_kind, entity_id],
            )?;
            Ok(())
        }
        TelemetryWriteCmd::DeleteSession { session_id, .. } => {
            tx.execute(
                "DELETE FROM trace_errors_fts WHERE root_session_id = ?1",
                params![session_id],
            )?;
            tx.execute(
                "DELETE FROM trace_spans WHERE root_session_id = ?1",
                params![session_id],
            )?;
            tx.execute(
                "DELETE FROM eval_round_deltas WHERE session_id = ?1",
                params![session_id],
            )?;
            tx.execute(
                "DELETE FROM model_switches WHERE session_id = ?1",
                params![session_id],
            )?;
            tx.execute(
                "DELETE FROM session_telemetry_kv WHERE session_id = ?1",
                params![session_id],
            )?;
            Ok(())
        }
        TelemetryWriteCmd::MarkRewound {
            session_id,
            from_turn_id,
            ..
        } => {
            tx.execute(
                "UPDATE trace_spans SET rewound = 1
                 WHERE root_session_id = ?1 AND turn_id >= ?2",
                params![session_id, from_turn_id as i64],
            )?;
            tx.execute(
                "UPDATE eval_round_deltas SET rewound = 1
                 WHERE session_id = ?1 AND turn_id >= ?2",
                params![session_id, from_turn_id as i64],
            )?;
            Ok(())
        }
        TelemetryWriteCmd::SetMeta { key, value, .. } => {
            tx.execute(
                "INSERT INTO telemetry_meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )?;
            Ok(())
        }
        TelemetryWriteCmd::Flush { .. }
        | TelemetryWriteCmd::Prune { .. }
        | TelemetryWriteCmd::ShrinkMemory => Ok(()),
    }
}

fn drain_freelist_bounded(conn: &Connection, force_after_delete: bool) {
    let mut freelist: i64 = conn
        .query_row("PRAGMA freelist_count;", [], |row| row.get(0))
        .unwrap_or(0);
    if !force_after_delete && freelist < TELEMETRY_VACUUM_FREELIST_THRESHOLD {
        return;
    }
    for _ in 0..TELEMETRY_VACUUM_MAX_BATCHES {
        if freelist <= 0 {
            break;
        }
        let Ok(freed) =
            super::sqlite_engine::run_incremental_vacuum(conn, TELEMETRY_VACUUM_BATCH_PAGES)
        else {
            break;
        };
        if freed == 0 {
            break;
        }
        let next: i64 = conn
            .query_row("PRAGMA freelist_count;", [], |row| row.get(0))
            .unwrap_or(0);
        if next >= freelist {
            break;
        }
        freelist = next;
    }
}

fn prune_conn(
    db_path: &Path,
    conn: &mut Connection,
    max_age_ms: u64,
    eval_max_age_ms: u64,
    eval_max_bytes: Option<u64>,
) -> Result<usize, rusqlite::Error> {
    let now = now_ms().max(0);
    let cutoff = now.saturating_sub(i64::try_from(max_age_ms).unwrap_or(i64::MAX));
    let eval_cutoff = now.saturating_sub(i64::try_from(eval_max_age_ms).unwrap_or(i64::MAX));
    let mut expired_eval_owners: Vec<String>;
    let mut removed = 0usize;
    {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        expired_eval_owners = {
            let mut stmt = tx.prepare(
                "SELECT session_id, eval_seq FROM eval_round_deltas WHERE created_at_ms < ?1",
            )?;
            let rows = stmt.query_map(params![eval_cutoff], |row| {
                Ok(format!(
                    "{}:{}",
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?
                ))
            })?;
            rows.flatten().collect()
        };
        removed += tx.execute(
            "DELETE FROM trace_errors_fts
             WHERE span_id IN (SELECT span_id FROM trace_spans WHERE started_at_ms < ?1)",
            params![cutoff],
        )?;
        removed += tx.execute(
            "DELETE FROM trace_spans WHERE started_at_ms < ?1",
            params![cutoff],
        )?;
        removed += tx.execute(
            "DELETE FROM eval_round_deltas WHERE created_at_ms < ?1",
            params![eval_cutoff],
        )?;
        removed += tx.execute(
            "DELETE FROM model_switches WHERE requested_at < ?1",
            params![cutoff],
        )?;
        // Enforce byte cap on remaining `eval_round_deltas` rows (oldest first).
        if let Some(max_bytes) = eval_max_bytes {
            let max_i64 = i64::try_from(max_bytes).unwrap_or(i64::MAX);
            let mut total_bytes: i64 = tx
                .query_row(
                    "SELECT COALESCE(SUM(COALESCE(LENGTH(messages_delta_blob), 0) + COALESCE(LENGTH(response_msg_blob), 0)), 0)
                     FROM eval_round_deltas",
                    [],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            if total_bytes > max_i64 {
                let mut overflow_ids: Vec<i64> = Vec::new();
                {
                    let mut stmt = tx.prepare(
                        "SELECT id, session_id, eval_seq,
                                COALESCE(LENGTH(messages_delta_blob), 0) + COALESCE(LENGTH(response_msg_blob), 0)
                         FROM eval_round_deltas
                         ORDER BY created_at_ms ASC, id ASC",
                    )?;
                    let mut rows = stmt.query([])?;
                    while total_bytes > max_i64 {
                        let Some(row) = rows.next()? else {
                            break;
                        };
                        let id: i64 = row.get(0)?;
                        let sid: String = row.get(1)?;
                        let eval_seq: i64 = row.get(2)?;
                        let row_bytes: i64 = row.get(3)?;
                        overflow_ids.push(id);
                        expired_eval_owners.push(format!("{sid}:{eval_seq}"));
                        total_bytes = total_bytes.saturating_sub(row_bytes);
                    }
                }
                if !overflow_ids.is_empty() {
                    let mut del = tx.prepare("DELETE FROM eval_round_deltas WHERE id = ?1")?;
                    for id in overflow_ids {
                        removed += del.execute(params![id])?;
                    }
                }
            }
        }
        tx.commit()?;
    }
    if !expired_eval_owners.is_empty() {
        if let Some(data_dir) = db_path.parent() {
            if let Ok(blobs) =
                super::blob_store::GlobalBlobStore::open_shared(data_dir.join("blobs"))
            {
                for owner in &expired_eval_owners {
                    let _ = blobs.release_owner_refs("eval_delta", owner);
                }
            }
        }
    }
    // Even when `removed == 0`, keep draining large existing freelists so file size shrinks.
    drain_freelist_bounded(conn, removed > 0);
    Ok(removed)
}

fn flush_batch(
    db_path: &Path,
    conn: &mut Connection,
    batch: &mut Vec<TelemetryWriteCmd>,
    committed_seq: &AtomicU64,
    flush_acks: &mut Vec<SyncSender<()>>,
    prune_reqs: &mut Vec<(u64, u64, Option<u64>, SyncSender<usize>)>,
) {
    let mut max_seq = committed_seq.load(Ordering::Relaxed);
    if !batch.is_empty() {
        let start = batch.drain(..).collect::<Vec<_>>();
        match conn.transaction_with_behavior(TransactionBehavior::Immediate) {
            Ok(tx) => {
                let mut ok = true;
                for cmd in start {
                    if let Some(seq) = cmd.seq() {
                        max_seq = max_seq.max(seq);
                    }
                    if let Err(error) = apply_command(&tx, cmd) {
                        tracing::warn!(
                            target: "jeikcode::telemetry_db",
                            %error,
                            "telemetry batch command failed"
                        );
                        ok = false;
                    }
                }
                if ok {
                    if let Err(error) = tx.commit() {
                        tracing::warn!(
                            target: "jeikcode::telemetry_db",
                            %error,
                            "telemetry batch commit failed"
                        );
                    }
                } else {
                    // Best-effort commit of any succeeding statements inside the batch.
                    let _ = tx.commit();
                }
            }
            Err(error) => {
                for cmd in start {
                    if let Some(seq) = cmd.seq() {
                        max_seq = max_seq.max(seq);
                    }
                }
                tracing::warn!(
                    target: "jeikcode::telemetry_db",
                    %error,
                    "failed to begin immediate telemetry transaction"
                );
            }
        }
        committed_seq.store(max_seq, Ordering::Release);
    }

    for (max_age_ms, eval_max_age_ms, eval_max_bytes, ack) in prune_reqs.drain(..) {
        let removed = prune_conn(db_path, conn, max_age_ms, eval_max_age_ms, eval_max_bytes)
            .unwrap_or_else(|error| {
                tracing::warn!(
                    target: "jeikcode::telemetry_db",
                    %error,
                    "telemetry TTL prune failed"
                );
                0
            });
        let _ = ack.send(removed);
    }
    for ack in flush_acks.drain(..) {
        let _ = ack.send(());
    }
}

fn run_writer_loop(
    db_path: PathBuf,
    rx: mpsc::Receiver<TelemetryWriteCmd>,
    committed_seq: Arc<AtomicU64>,
) {
    let mut conn = match open_writer_conn(&db_path) {
        Ok(c) => c,
        Err(error) => {
            tracing::warn!(
                target: "jeikcode::telemetry_db",
                path = %db_path.display(),
                %error,
                "failed to open telemetry.db; writer thread exiting fail-open"
            );
            for cmd in rx {
                if let Some(seq) = cmd.seq() {
                    committed_seq.store(seq, Ordering::Release);
                }
                match cmd {
                    TelemetryWriteCmd::Flush { ack } => {
                        let _ = ack.send(());
                    }
                    TelemetryWriteCmd::Prune { ack, .. } => {
                        let _ = ack.send(0);
                    }
                    _ => {}
                }
            }
            return;
        }
    };

    let mut batch: Vec<TelemetryWriteCmd> = Vec::with_capacity(MAX_BATCH_SIZE);
    let mut flush_acks: Vec<SyncSender<()>> = Vec::new();
    let mut prune_reqs: Vec<(u64, u64, Option<u64>, SyncSender<usize>)> = Vec::new();
    let mut shrink_requested = false;
    let mut last_prune = Instant::now();

    loop {
        let first = match rx.recv() {
            Ok(cmd) => cmd,
            Err(_) => break,
        };
        let mut commit_now = false;
        match first {
            TelemetryWriteCmd::Flush { ack } => {
                flush_acks.push(ack);
                commit_now = true;
            }
            TelemetryWriteCmd::Prune {
                max_age_ms,
                eval_max_age_ms,
                eval_max_bytes,
                ack,
            } => {
                prune_reqs.push((max_age_ms, eval_max_age_ms, eval_max_bytes, ack));
                commit_now = true;
            }
            TelemetryWriteCmd::ShrinkMemory => {
                shrink_requested = true;
                commit_now = true;
            }
            other => batch.push(other),
        }

        if !commit_now {
            let deadline = Instant::now() + BATCH_WINDOW;
            while batch.len() < MAX_BATCH_SIZE {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                match rx.recv_timeout(rem) {
                    Ok(TelemetryWriteCmd::Flush { ack }) => {
                        flush_acks.push(ack);
                        break;
                    }
                    Ok(TelemetryWriteCmd::Prune {
                        max_age_ms,
                        eval_max_age_ms,
                        eval_max_bytes,
                        ack,
                    }) => {
                        prune_reqs.push((max_age_ms, eval_max_age_ms, eval_max_bytes, ack));
                        break;
                    }
                    Ok(TelemetryWriteCmd::ShrinkMemory) => {
                        shrink_requested = true;
                        break;
                    }
                    Ok(other) => batch.push(other),
                    Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        }

        flush_batch(
            &db_path,
            &mut conn,
            &mut batch,
            &committed_seq,
            &mut flush_acks,
            &mut prune_reqs,
        );

        if shrink_requested && batch.is_empty() {
            shrink_requested = false;
            let _ = conn.execute_batch("PRAGMA shrink_memory;");
            unsafe {
                rusqlite::ffi::sqlite3_db_release_memory(conn.handle());
            }
        }

        if last_prune.elapsed() >= AUTO_PRUNE_INTERVAL {
            last_prune = Instant::now();
            if !telemetry_prune_disabled() {
                let _ = prune_conn(
                    &db_path,
                    &mut conn,
                    DEFAULT_TELEMETRY_TTL_MS,
                    DEFAULT_EVAL_ROUND_DELTA_TTL_MS,
                    Some(DEFAULT_EVAL_ROUND_DELTA_MAX_BYTES),
                );
            }
        }
    }
}

impl TelemetryDb {
    /// Open or create a dedicated `telemetry.db` writer actor at `db_path`.
    pub fn open(db_path: impl Into<PathBuf>) -> std::io::Result<Self> {
        let db_path = db_path.into();
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let (tx, rx) = mpsc::sync_channel(WRITER_QUEUE_CAPACITY);
        let committed_seq = Arc::new(AtomicU64::new(0));
        let worker_path = db_path.clone();
        let worker_committed = Arc::clone(&committed_seq);
        std::thread::Builder::new()
            .name("jeikcode-telemetry-writer".into())
            .spawn(move || run_writer_loop(worker_path, rx, worker_committed))?;
        Ok(Self {
            db_path,
            tx,
            enqueued_seq: AtomicU64::new(0),
            committed_seq,
            dropped_writes: AtomicU64::new(0),
        })
    }

    /// Return a cached process-wide actor handle for `db_path`.
    pub fn open_shared(db_path: impl Into<PathBuf>) -> std::io::Result<Arc<Self>> {
        let key = db_path.into();
        let cache = SHARED_TELEMETRY_DBS.get_or_init(|| Mutex::new(HashMap::new()));
        let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = map.get(&key) {
            return Ok(Arc::clone(existing));
        }
        let db = Arc::new(Self::open(&key)?);
        map.insert(key, Arc::clone(&db));
        Ok(db)
    }

    /// Open the default `$JEIKCODE_HOME/data/telemetry.db` shared actor.
    pub fn open_default() -> std::io::Result<Arc<Self>> {
        Self::open_shared(crate::paths::config_dir().join("data").join("telemetry.db"))
    }

    /// Open the shared actor mapped to a `SessionManager` bucket root.
    pub fn for_sessions_root(root: &Path) -> std::io::Result<Arc<Self>> {
        Self::open_shared(default_telemetry_db_path_for(root))
    }

    /// Remove a cached handle (useful in tests on Windows before tempdir cleanup).
    pub fn drop_shared(db_path: &Path) {
        if let Some(cache) = SHARED_TELEMETRY_DBS.get() {
            let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(db_path);
        }
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    fn next_seq(&self) -> u64 {
        self.enqueued_seq.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn send_nonblocking(&self, cmd: TelemetryWriteCmd) {
        if let Err(err) = self.tx.try_send(cmd) {
            let dropped = self.dropped_writes.fetch_add(1, Ordering::Relaxed) + 1;
            if dropped == 1 || dropped % DROP_WARN_EVERY == 0 {
                tracing::warn!(
                    target: "jeikcode::telemetry_db",
                    dropped,
                    reason = ?err,
                    "telemetry write dropped (fail-open)"
                );
            }
        }
    }

    /// Block until all previously enqueued commands have been committed.
    pub fn flush(&self) {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        if self
            .tx
            .send(TelemetryWriteCmd::Flush { ack: ack_tx })
            .is_ok()
        {
            let _ = ack_rx.recv();
        }
    }

    /// Fast read-your-own-writes fence: a single atomic compare when idle.
    pub fn flush_if_dirty(&self) {
        let enqueued = self.enqueued_seq.load(Ordering::Acquire);
        let committed = self.committed_seq.load(Ordering::Acquire);
        if enqueued > committed {
            self.flush();
        }
    }

    /// Non-blocking idle memory trim for the dedicated `telemetry.db` writer connection.
    pub fn try_shrink_memory(&self) {
        let _ = self.tx.try_send(TelemetryWriteCmd::ShrinkMemory);
    }

    /// Run TTL pruning synchronously via the writer actor using the same cutoff for
    /// spans, model switches, and `eval_round_deltas`, returning deleted row count.
    pub fn prune_older_than(&self, max_age_ms: u64) -> usize {
        self.prune_with_eval_ttl(max_age_ms, max_age_ms)
    }

    /// Run TTL pruning with separate cutoffs for general telemetry rows and heavy
    /// `eval_round_deltas` replay rows (without a byte cap).
    pub fn prune_with_eval_ttl(&self, max_age_ms: u64, eval_max_age_ms: u64) -> usize {
        self.prune_with_eval_limits(max_age_ms, eval_max_age_ms, None)
    }

    /// Run TTL pruning with separate cutoffs plus an optional `eval_round_deltas` byte cap.
    pub fn prune_with_eval_limits(
        &self,
        max_age_ms: u64,
        eval_max_age_ms: u64,
        eval_max_bytes: Option<u64>,
    ) -> usize {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        if self
            .tx
            .send(TelemetryWriteCmd::Prune {
                max_age_ms,
                eval_max_age_ms,
                eval_max_bytes,
                ack: ack_tx,
            })
            .is_err()
        {
            return 0;
        }
        ack_rx.recv().unwrap_or(0)
    }

    /// Run default automatic pruning (14d spans/switches, 2d & 64 MiB cap on
    /// `eval_round_deltas`) unless paused via `JEIKCODE_TELEMETRY_DISABLE_PRUNE=1`.
    pub fn prune_default_if_enabled(&self) -> usize {
        if telemetry_prune_disabled() {
            return 0;
        }
        self.prune_with_eval_limits(
            DEFAULT_TELEMETRY_TTL_MS,
            DEFAULT_EVAL_ROUND_DELTA_TTL_MS,
            Some(DEFAULT_EVAL_ROUND_DELTA_MAX_BYTES),
        )
    }

    pub fn record_span(&self, span: SpanWrite) {
        let seq = self.next_seq();
        self.send_nonblocking(TelemetryWriteCmd::Span {
            seq,
            span: Box::new(span),
        });
    }

    pub fn record_tool_metric(&self, session_id: &str, record: &ToolMetricRecord) {
        self.record_tool_metric_linked(session_id, None, record);
    }

    pub fn record_tool_metric_linked(
        &self,
        session_id: &str,
        linkage: Option<&SpanLinkage>,
        record: &ToolMetricRecord,
    ) {
        let seq = self.next_seq();
        self.send_nonblocking(TelemetryWriteCmd::ToolMetric {
            seq,
            session_id: session_id.to_string(),
            linkage: linkage.cloned(),
            record: Box::new(record.clone()),
        });
    }

    fn blobs_store(&self) -> Option<Arc<super::blob_store::GlobalBlobStore>> {
        self.db_path.parent().and_then(|data| {
            super::blob_store::GlobalBlobStore::open_shared(data.join("blobs")).ok()
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_eval_round_request(
        &self,
        session_id: &str,
        seq_no: u64,
        ts_ms: u64,
        turn_id: u64,
        round: u32,
        request_id: u64,
        cache_epoch: u64,
        provider: &str,
        model: &str,
        context_bundle_sha256: &str,
        options: &ChatOptions,
        total_non_sys_msgs: usize,
        prefix_keep: usize,
        messages_delta: &[Message],
    ) {
        self.record_eval_round_request_with_budget(
            session_id,
            seq_no,
            ts_ms,
            turn_id,
            round,
            request_id,
            cache_epoch,
            provider,
            model,
            context_bundle_sha256,
            options,
            None,
            total_non_sys_msgs,
            prefix_keep,
            messages_delta,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_eval_round_request_with_budget(
        &self,
        session_id: &str,
        seq_no: u64,
        ts_ms: u64,
        turn_id: u64,
        round: u32,
        request_id: u64,
        cache_epoch: u64,
        provider: &str,
        model: &str,
        context_bundle_sha256: &str,
        options: &ChatOptions,
        thinking_budget: Option<u32>,
        total_non_sys_msgs: usize,
        prefix_keep: usize,
        messages_delta: &[Message],
    ) {
        self.record_eval_round_request_linked(
            session_id,
            None,
            seq_no,
            ts_ms,
            turn_id,
            round,
            request_id,
            cache_epoch,
            provider,
            model,
            context_bundle_sha256,
            options,
            thinking_budget,
            total_non_sys_msgs,
            prefix_keep,
            messages_delta,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_eval_round_request_linked(
        &self,
        session_id: &str,
        linkage: Option<&SpanLinkage>,
        seq_no: u64,
        ts_ms: u64,
        turn_id: u64,
        round: u32,
        request_id: u64,
        cache_epoch: u64,
        provider: &str,
        model: &str,
        context_bundle_sha256: &str,
        options: &ChatOptions,
        thinking_budget: Option<u32>,
        total_non_sys_msgs: usize,
        prefix_keep: usize,
        messages_delta: &[Message],
    ) {
        let options_json = match thinking_budget {
            Some(budget) => match serde_json::to_value(options) {
                Ok(mut val) => {
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("thinking_budget".to_string(), serde_json::json!(budget));
                    }
                    match serde_json::to_string(&val) {
                        Ok(s) => s,
                        Err(_) => return,
                    }
                }
                Err(_) => return,
            },
            None => match serde_json::to_string(options) {
                Ok(s) => s,
                Err(_) => return,
            },
        };
        let blobs = self.blobs_store();
        let dehydrated_delta = blobs
            .as_ref()
            .map(|s| s.dehydrate_messages_images(messages_delta));
        if let Some(store) = &blobs {
            let owner = format!("{session_id}:{seq_no}");
            let slice = dehydrated_delta.as_deref().unwrap_or(messages_delta);
            store.record_image_refs_from_messages("eval_delta", &owner, slice);
        }
        let delta_ref = dehydrated_delta.as_deref().unwrap_or(messages_delta);
        let Ok(delta_json) = serde_json::to_vec(delta_ref) else {
            return;
        };
        let messages_delta_blob = compress_zstd_bytes(&delta_json);
        let seq = self.next_seq();
        self.send_nonblocking(TelemetryWriteCmd::RoundRequest {
            seq,
            req: Box::new(RoundRequestWrite {
                session_id: session_id.to_string(),
                linkage: linkage.cloned(),
                seq: seq_no,
                ts_ms,
                turn_id,
                round,
                request_id,
                cache_epoch,
                provider: provider.to_string(),
                model: model.to_string(),
                context_bundle_sha256: context_bundle_sha256.to_string(),
                options_json,
                total_non_sys_msgs,
                prefix_keep,
                messages_delta_blob,
            }),
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_eval_round_response(
        &self,
        session_id: &str,
        ts_ms: u64,
        turn_id: u64,
        round: u32,
        request_id: u64,
        ttft_ms: Option<u64>,
        reasoning_elapsed_ms: u64,
        elapsed_ms: u64,
        tokens: TokenUsage,
        used_tokens: u32,
        ctx_window: u32,
        utilization: f32,
        finish_reason: &str,
        provider_model: Option<&str>,
        provider_response_id: Option<&str>,
        assistant_message: &Message,
    ) {
        self.record_eval_round_response_linked(
            session_id,
            None,
            ts_ms,
            turn_id,
            round,
            request_id,
            ttft_ms,
            reasoning_elapsed_ms,
            elapsed_ms,
            tokens,
            used_tokens,
            ctx_window,
            utilization,
            finish_reason,
            provider_model,
            provider_response_id,
            assistant_message,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_eval_round_response_linked(
        &self,
        session_id: &str,
        linkage: Option<&SpanLinkage>,
        ts_ms: u64,
        turn_id: u64,
        round: u32,
        request_id: u64,
        ttft_ms: Option<u64>,
        reasoning_elapsed_ms: u64,
        elapsed_ms: u64,
        tokens: TokenUsage,
        used_tokens: u32,
        ctx_window: u32,
        utilization: f32,
        finish_reason: &str,
        provider_model: Option<&str>,
        provider_response_id: Option<&str>,
        assistant_message: &Message,
    ) {
        let blobs = self.blobs_store();
        let dehydrated_msg = blobs
            .as_ref()
            .map(|s| s.dehydrate_messages_images(std::slice::from_ref(assistant_message)));
        let msg_ref = dehydrated_msg
            .as_deref()
            .and_then(|slice| slice.first())
            .unwrap_or(assistant_message);
        let Ok(msg_json) = serde_json::to_vec(msg_ref) else {
            return;
        };
        let response_msg_blob = compress_zstd_bytes(&msg_json);
        let seq = self.next_seq();
        self.send_nonblocking(TelemetryWriteCmd::RoundResponse {
            seq,
            resp: Box::new(RoundResponseWrite {
                session_id: session_id.to_string(),
                linkage: linkage.cloned(),
                ts_ms,
                turn_id,
                round,
                request_id,
                ttft_ms,
                reasoning_elapsed_ms,
                elapsed_ms,
                tokens,
                used_tokens,
                ctx_window,
                utilization,
                finish_reason: finish_reason.to_string(),
                provider_model: provider_model.map(str::to_string),
                provider_response_id: provider_response_id.map(str::to_string),
                response_msg_blob,
            }),
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_llm_attempt(
        &self,
        session_id: &str,
        linkage: Option<&SpanLinkage>,
        turn_id: u64,
        round: u32,
        request_id: u64,
        model: &str,
        status: &str,
        http_status: Option<i64>,
        retry_attempt: u32,
        backoff_ms: u64,
        duration_ms: Option<u64>,
        error_kind: Option<String>,
        error_message: Option<String>,
        detail_json: Option<String>,
    ) {
        let seq = self.next_seq();
        self.send_nonblocking(TelemetryWriteCmd::RoundAttempt {
            seq,
            attempt: Box::new(RoundAttemptWrite {
                session_id: session_id.to_string(),
                linkage: linkage.cloned(),
                ts_ms: now_ms_u64(),
                turn_id,
                round,
                request_id,
                model: model.to_string(),
                status: status.to_string(),
                http_status,
                retry_attempt,
                backoff_ms,
                duration_ms,
                error_kind,
                error_message,
                detail_json,
            }),
        });
    }

    pub fn record_trace_event(&self, session_id: &str, record: &TraceRecord) {
        self.record_trace_event_linked(session_id, None, record);
    }

    pub fn record_trace_event_linked(
        &self,
        session_id: &str,
        linkage: Option<&SpanLinkage>,
        record: &TraceRecord,
    ) {
        let Ok(detail_json) = serde_json::to_string(record) else {
            return;
        };
        let mut duration_ms = 0u64;
        let mut utilization: Option<f32> = None;
        let mut http_status: Option<i64> = None;
        let mut retry_attempt: u32 = 0;
        let mut error_kind: Option<String> = None;
        let pre_seq = matches!(
            record,
            TraceRecord::Compaction { .. } | TraceRecord::CompactionEvent { .. }
        )
        .then(|| self.next_seq());
        let (span_id, kind, name, ts_ms, turn_id, round, event_id, stop_reason, status, err_msg) =
            match record {
                TraceRecord::Compaction {
                    ts_ms,
                    turn_id,
                    round,
                    epoch_after,
                    trigger,
                    stage,
                    summary_ms,
                    commit_ms,
                    suppressed_reason,
                    committed,
                    ..
                } => {
                    duration_ms = summary_ms
                        .unwrap_or(0)
                        .saturating_add(commit_ms.unwrap_or(0));
                    utilization = match trigger {
                        jeikcode_kernel::message::CompactTrigger::Auto { utilization } => {
                            Some(*utilization)
                        }
                        _ => None,
                    };
                    let span_name = stage
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("compaction");
                    let status = if *committed == Some(false) {
                        if suppressed_reason.is_some() {
                            "suppressed"
                        } else {
                            "skipped"
                        }
                    } else {
                        "ok"
                    };
                    let seq = pre_seq.unwrap_or(0);
                    (
                        format!("compact:{session_id}:{epoch_after}:{ts_ms}:{seq}"),
                        "compaction",
                        span_name,
                        *ts_ms,
                        turn_id.unwrap_or(0),
                        round.unwrap_or(0),
                        None,
                        None,
                        status,
                        suppressed_reason.clone(),
                    )
                }
                TraceRecord::CompactionEvent {
                    ts_ms,
                    turn_id,
                    round,
                    lifecycle,
                    status: raw_status,
                    duration_ms: ev_dur,
                    used_tokens,
                    ctx_window,
                    reason,
                    error_message,
                    ..
                } => {
                    duration_ms = ev_dur.unwrap_or(0);
                    if let (Some(u), Some(w)) = (*used_tokens, *ctx_window) {
                        if w > 0 {
                            utilization = Some(u as f32 / w as f32);
                        }
                    }
                    let norm_status = match raw_status.as_str() {
                        "succeeded" | "ok" | "ready" | "consumed" | "restored" | "saved" => "ok",
                        "timed_out" | "timeout" => "timeout",
                        "failed" | "error" => "error",
                        other => other,
                    };
                    if norm_status == "error" || norm_status == "timeout" {
                        error_kind = Some(
                            reason
                                .as_deref()
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("compaction_{norm_status}")),
                        );
                    }
                    let seq = pre_seq.unwrap_or(0);
                    (
                        format!("compact_ev:{session_id}:{lifecycle}:{ts_ms}:{seq}"),
                        "compaction_event",
                        lifecycle.as_str(),
                        *ts_ms,
                        turn_id.unwrap_or(0),
                        round.unwrap_or(0),
                        None,
                        None,
                        norm_status,
                        error_message.clone(),
                    )
                }
                TraceRecord::SystemNotice {
                    ts_ms,
                    turn_id,
                    round,
                    event_id,
                    kind: notice_kind,
                    severity,
                    text,
                    ..
                } => {
                    use jeikcode_kernel::event::{NoticeKind, NoticeSeverity};
                    let is_err = matches!(severity, NoticeSeverity::Error);
                    http_status = parse_http_status_from_text(text);
                    retry_attempt = parse_retry_attempt_from_text(text);
                    let status = if is_err {
                        error_kind = Some(match notice_kind {
                            NoticeKind::Timeout => "timeout".to_string(),
                            NoticeKind::RateLimit => "rate_limit".to_string(),
                            _ => "notice_error".to_string(),
                        });
                        "error"
                    } else if matches!(notice_kind, NoticeKind::RateLimit) {
                        error_kind = Some("rate_limit".to_string());
                        "warning"
                    } else if matches!(notice_kind, NoticeKind::Timeout) {
                        error_kind = Some("timeout".to_string());
                        "timeout"
                    } else if matches!(notice_kind, NoticeKind::Retry) {
                        error_kind = Some("retry".to_string());
                        "ok"
                    } else {
                        "ok"
                    };
                    let captured_msg = (is_err
                        || matches!(
                            notice_kind,
                            NoticeKind::Retry | NoticeKind::RateLimit | NoticeKind::Timeout
                        ))
                    .then(|| text.clone());
                    (
                        format!("notice:{session_id}:{event_id}:{ts_ms}"),
                        "system_notice",
                        event_id.as_str(),
                        *ts_ms,
                        *turn_id,
                        *round,
                        Some(event_id.clone()),
                        None,
                        status,
                        captured_msg,
                    )
                }
                TraceRecord::TurnComplete {
                    ts_ms,
                    turn_id,
                    round,
                    stop_reason,
                    ..
                } => {
                    let norm_status = match stop_reason.as_str() {
                        "stopped" => "ok",
                        "cancelled" => {
                            error_kind = Some("cancelled".to_string());
                            "cancelled"
                        }
                        "timeout" => {
                            error_kind = Some("timeout".to_string());
                            "timeout"
                        }
                        "provider_error" | "prompt_rejected" => {
                            error_kind = Some(stop_reason.clone());
                            "error"
                        }
                        "rate_limited" | "max_rounds" | "max_continuations" | "repeat_loop"
                        | "tool_loop_detected" | "policy_denied" => {
                            error_kind = Some(stop_reason.clone());
                            "warning"
                        }
                        _ => "ok",
                    };
                    (
                        format!("turn:{session_id}:{turn_id}:{ts_ms}"),
                        "turn_complete",
                        stop_reason.as_str(),
                        *ts_ms,
                        *turn_id,
                        *round,
                        None,
                        Some(stop_reason.clone()),
                        norm_status,
                        None,
                    )
                }
                TraceRecord::RoundRequest { .. } | TraceRecord::RoundResponse { .. } => return,
            };
        let (root_sid, agent_sid) = linkage
            .map(|l| l.resolve(session_id))
            .unwrap_or((session_id, session_id));
        let seq = pre_seq.unwrap_or_else(|| self.next_seq());
        self.send_nonblocking(TelemetryWriteCmd::Span {
            seq,
            span: Box::new(SpanWrite {
                span_id,
                parent_span_id: linkage.and_then(|l| l.parent_span_id.clone()),
                root_session_id: root_sid.to_string(),
                agent_run_id: agent_sid.to_string(),
                parent_call_id: linkage.and_then(|l| l.parent_call_id.clone()),
                turn_id,
                round_index: round,
                part_id: None,
                event_id,
                call_id: None,
                kind: kind.to_string(),
                name: name.to_string(),
                started_at_ms: ts_ms,
                first_token_ms: None,
                reasoning_elapsed_ms: None,
                ended_at_ms: Some(ts_ms.saturating_add(duration_ms)),
                duration_ms: Some(duration_ms),
                switch_ms: 0,
                approval_wait_ms: 0,
                status: status.to_string(),
                error_kind,
                error_message: err_msg,
                http_status,
                retry_attempt,
                backoff_ms: 0,
                target_resource: None,
                args_hash: None,
                result_hash: None,
                repaired_args: false,
                truncated: false,
                result_bytes: None,
                is_repeat_failure: false,
                utilization,
                stop_reason,
                tokens_in: 0,
                tokens_out: 0,
                tokens_cached: 0,
                detail_json: Some(detail_json),
            }),
        });
    }

    pub fn record_model_switch(&self, session_id: &str, record: &ModelSwitchRecord) {
        let seq = self.next_seq();
        self.send_nonblocking(TelemetryWriteCmd::ModelSwitch {
            seq,
            session_id: session_id.to_string(),
            record: Box::new(record.clone()),
        });
    }

    pub fn record_named_event(
        &self,
        root_session_id: &str,
        kind: &str,
        name: &str,
        status: &str,
        duration_ms: u64,
        approval_wait_ms: u64,
        call_id: Option<String>,
        error_message: Option<String>,
        detail: serde_json::Value,
    ) {
        self.record_named_event_ctx(
            root_session_id,
            None,
            None,
            0,
            0,
            kind,
            name,
            status,
            duration_ms,
            approval_wait_ms,
            call_id,
            error_message,
            detail,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_named_event_ctx(
        &self,
        root_session_id: &str,
        agent_run_id: Option<&str>,
        parent_call_id: Option<&str>,
        turn_id: u64,
        round_index: u32,
        kind: &str,
        name: &str,
        status: &str,
        duration_ms: u64,
        approval_wait_ms: u64,
        call_id: Option<String>,
        error_message: Option<String>,
        detail: serde_json::Value,
    ) {
        let ts_ms = now_ms_u64();
        let seq = self.next_seq();
        let detail_json = serde_json::to_string(&detail).ok();
        let error_kind = matches!(
            status,
            "cancelled" | "timeout" | "failed" | "error" | "deny" | "timed_out"
        )
        .then(|| kind.to_string());
        self.record_span(SpanWrite {
            span_id: format!("{kind}:{root_session_id}:{name}:{ts_ms}:{seq}"),
            parent_span_id: None,
            root_session_id: root_session_id.to_string(),
            agent_run_id: agent_run_id.unwrap_or(root_session_id).to_string(),
            parent_call_id: parent_call_id.map(str::to_string),
            turn_id,
            round_index,
            part_id: None,
            event_id: None,
            call_id,
            kind: kind.to_string(),
            name: name.to_string(),
            started_at_ms: ts_ms,
            first_token_ms: None,
            reasoning_elapsed_ms: None,
            ended_at_ms: Some(ts_ms.saturating_add(duration_ms)),
            duration_ms: Some(duration_ms),
            switch_ms: 0,
            approval_wait_ms,
            status: status.to_string(),
            error_kind,
            error_message,
            http_status: None,
            retry_attempt: 0,
            backoff_ms: 0,
            target_resource: None,
            args_hash: None,
            result_hash: None,
            repaired_args: false,
            truncated: false,
            result_bytes: None,
            is_repeat_failure: false,
            utilization: None,
            stop_reason: None,
            tokens_in: 0,
            tokens_out: 0,
            tokens_cached: 0,
            detail_json,
        });
    }

    pub fn upsert_session_telemetry(
        &self,
        session_id: &str,
        payload_json: String,
        rev: u64,
        updated_at_ms: u64,
    ) {
        let seq = self.next_seq();
        self.send_nonblocking(TelemetryWriteCmd::SessionTelemetry {
            seq,
            session_id: session_id.to_string(),
            payload_json,
            rev,
            updated_at_ms,
        });
    }

    pub fn upsert_provider_activity(
        &self,
        entity_kind: &str,
        entity_id: &str,
        last_used_at: i64,
        created_at: i64,
        use_count: i64,
    ) {
        let seq = self.next_seq();
        self.send_nonblocking(TelemetryWriteCmd::ProviderActivityUpsert {
            seq,
            entity_kind: entity_kind.to_string(),
            entity_id: entity_id.to_string(),
            last_used_at,
            created_at,
            use_count: use_count.max(0),
        });
    }

    pub fn rename_provider_activity(&self, entity_kind: &str, old_id: &str, new_id: &str) {
        let seq = self.next_seq();
        self.send_nonblocking(TelemetryWriteCmd::ProviderActivityRename {
            seq,
            entity_kind: entity_kind.to_string(),
            old_id: old_id.to_string(),
            new_id: new_id.to_string(),
        });
    }

    pub fn remove_provider_activity(&self, entity_kind: &str, entity_id: &str) {
        let seq = self.next_seq();
        self.send_nonblocking(TelemetryWriteCmd::ProviderActivityRemove {
            seq,
            entity_kind: entity_kind.to_string(),
            entity_id: entity_id.to_string(),
        });
    }

    pub fn delete_session(&self, session_id: &str) {
        if session_id.trim().is_empty() {
            return;
        }
        let seq = self.next_seq();
        self.send_nonblocking(TelemetryWriteCmd::DeleteSession {
            seq,
            session_id: session_id.to_string(),
        });
    }

    pub fn mark_rewound(&self, session_id: &str, from_turn_id: u64) {
        if session_id.trim().is_empty() {
            return;
        }
        let seq = self.next_seq();
        self.send_nonblocking(TelemetryWriteCmd::MarkRewound {
            seq,
            session_id: session_id.to_string(),
            from_turn_id,
        });
    }

    pub fn set_meta_value(&self, key: &str, value: &str) {
        let seq = self.next_seq();
        self.send_nonblocking(TelemetryWriteCmd::SetMeta {
            seq,
            key: key.to_string(),
            value: value.to_string(),
        });
    }

    pub fn get_meta_value(&self, key: &str) -> Option<String> {
        self.flush_if_dirty();
        let conn = self.open_reader().ok()?;
        conn.query_row(
            "SELECT value FROM telemetry_meta WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .ok()
    }

    /// Return `(updated_at_ms, rev)` for `session_telemetry_kv` without parsing full JSON.
    pub fn session_telemetry_revision(&self, session_id: &str) -> Option<(u64, u64)> {
        self.flush_if_dirty();
        let conn = self.open_reader().ok()?;
        conn.query_row(
            "SELECT updated_at_ms, rev FROM session_telemetry_kv WHERE session_id = ?1",
            params![session_id],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?.max(0) as u64,
                    row.get::<_, i64>(1)?.max(0) as u64,
                ))
            },
        )
        .ok()
    }

    fn open_reader(&self) -> Result<Connection, rusqlite::Error> {
        let conn = Connection::open_with_flags(
            &self.db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.execute_batch("PRAGMA busy_timeout = 5000; PRAGMA cache_size = -1024;")?;
        Ok(conn)
    }

    pub fn read_trace_spans(&self, root_session_id: &str) -> Vec<TraceSpanRow> {
        self.flush_if_dirty();
        let Ok(conn) = self.open_reader() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT span_id, parent_span_id, root_session_id, agent_run_id, parent_call_id,
                    turn_id, round_index, call_id, event_id, kind, name,
                    started_at_ms, first_token_ms, reasoning_elapsed_ms, ended_at_ms,
                    duration_ms, switch_ms, approval_wait_ms, status, error_kind,
                    error_message, target_resource, repaired_args, truncated,
                    result_bytes, detail_json
             FROM trace_spans
             WHERE root_session_id = ?1
             ORDER BY turn_id ASC, started_at_ms ASC, span_id ASC",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![root_session_id], |row| {
            Ok(TraceSpanRow {
                span_id: row.get(0)?,
                parent_span_id: row.get(1)?,
                root_session_id: row.get(2)?,
                agent_run_id: row.get(3)?,
                parent_call_id: row.get(4)?,
                turn_id: row.get::<_, i64>(5)?.max(0) as u64,
                round_index: row.get::<_, i64>(6)?.max(0) as u32,
                call_id: row.get(7)?,
                event_id: row.get(8)?,
                kind: row.get(9)?,
                name: row.get(10)?,
                started_at_ms: row.get::<_, i64>(11)?.max(0) as u64,
                first_token_ms: row.get::<_, Option<i64>>(12)?.map(|v| v.max(0) as u64),
                reasoning_elapsed_ms: row.get::<_, Option<i64>>(13)?.map(|v| v.max(0) as u64),
                ended_at_ms: row.get::<_, Option<i64>>(14)?.map(|v| v.max(0) as u64),
                duration_ms: row.get::<_, Option<i64>>(15)?.map(|v| v.max(0) as u64),
                switch_ms: row.get::<_, Option<i64>>(16)?.unwrap_or(0).max(0) as u64,
                approval_wait_ms: row.get::<_, Option<i64>>(17)?.unwrap_or(0).max(0) as u64,
                status: row.get(18)?,
                error_kind: row.get(19)?,
                error_message: row.get(20)?,
                target_resource: row.get(21)?,
                repaired_args: row.get::<_, i64>(22)? != 0,
                truncated: row.get::<_, i64>(23)? != 0,
                result_bytes: row.get::<_, Option<i64>>(24)?.map(|v| v.max(0) as usize),
                detail_json: row.get(25)?,
            })
        }) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    /// Detect repeated identical-target failures inside a turn using `idx_spans_loop`.
    pub fn detect_repeat_failures(
        &self,
        root_session_id: &str,
        min_repeats: usize,
    ) -> Vec<LoopSuspect> {
        self.flush_if_dirty();
        let Ok(conn) = self.open_reader() else {
            return Vec::new();
        };
        let threshold = min_repeats.max(2) as i64;
        let Ok(mut stmt) = conn.prepare(
            "SELECT turn_id, name, target_resource, result_hash, COUNT(*) AS cnt
             FROM trace_spans
             WHERE root_session_id = ?1
               AND status IN ('error', 'incomplete')
               AND target_resource IS NOT NULL
               AND result_hash IS NOT NULL
             GROUP BY turn_id, name, target_resource, result_hash
             HAVING cnt >= ?2
             ORDER BY cnt DESC, turn_id ASC",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![root_session_id, threshold], |row| {
            Ok(LoopSuspect {
                turn_id: row.get::<_, i64>(0)?.max(0) as u64,
                name: row.get(1)?,
                target_resource: row.get(2)?,
                result_hash: row.get(3)?,
                repeat_count: row.get::<_, i64>(4)?.max(0) as usize,
            })
        }) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    /// Full-text search across indexed trace errors (`trace_errors_fts`).
    pub fn search_trace_errors(&self, query: &str, limit: usize) -> Vec<TraceErrorHit> {
        let trimmed = query.trim();
        if trimmed.is_empty() || limit == 0 {
            return Vec::new();
        }
        self.flush_if_dirty();
        let Ok(conn) = self.open_reader() else {
            return Vec::new();
        };
        let run = |fts_query: &str| -> Result<Vec<TraceErrorHit>, rusqlite::Error> {
            let mut stmt = conn.prepare(
                "SELECT span_id, root_session_id, error_kind, name, error_message
                 FROM trace_errors_fts
                 WHERE trace_errors_fts MATCH ?1
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![fts_query, limit as i64], |row| {
                Ok(TraceErrorHit {
                    span_id: row.get(0)?,
                    root_session_id: row.get(1)?,
                    error_kind: row.get(2)?,
                    name: row.get(3)?,
                    error_message: row.get(4)?,
                })
            })?;
            Ok(rows.flatten().collect())
        };
        if let Ok(hits) = run(trimmed) {
            return hits;
        }
        let escaped = format!("\"{}\"", trimmed.replace('"', "\"\""));
        run(&escaped).unwrap_or_default()
    }

    pub fn read_tool_metrics_events(&self, session_id: &str) -> Vec<ToolMetricRecord> {
        self.flush_if_dirty();
        let Ok(conn) = self.open_reader() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT call_id, name, started_at_ms, ended_at_ms, duration_ms, switch_ms,
                    status, approval_wait_ms, repaired_args, target_resource,
                    result_bytes, truncated, turn_id, round_index, detail_json, error_message
             FROM trace_spans
             WHERE root_session_id = ?1 AND kind = 'tool_call' AND call_id IS NOT NULL
             ORDER BY started_at_ms ASC, span_id ASC",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![session_id], |row| {
            let detail: Option<String> = row.get(14)?;
            let meta = detail
                .as_deref()
                .and_then(|s| serde_json::from_str::<ToolDetailMeta>(s).ok());
            let status_str: String = row.get(6)?;
            let approval_wait = row.get::<_, Option<i64>>(7)?.unwrap_or(0).max(0) as u64;
            let turn_id = row.get::<_, i64>(12)?.max(0) as u64;
            let round = row.get::<_, i64>(13)?.max(0) as u32;
            Ok(ToolMetricRecord {
                v: meta.as_ref().map(|m| m.v).unwrap_or(TOOL_METRIC_VERSION),
                call_id: row.get(0)?,
                name: row.get(1)?,
                started_at: row.get::<_, i64>(2)?.max(0) as u64,
                finished_at: row.get::<_, Option<i64>>(3)?.map(|v| v.max(0) as u64),
                duration_ms: row.get::<_, Option<i64>>(4)?.map(|v| v.max(0) as u64),
                switch_ms: row.get::<_, Option<i64>>(5)?.unwrap_or(0).max(0) as u64,
                status: span_status_to_tool_status(&status_str),
                approval_wait_ms: (approval_wait > 0).then_some(approval_wait),
                repaired_args: (row.get::<_, i64>(8)? != 0).then_some(true),
                target_hint: row.get(9)?,
                result_bytes: row.get::<_, Option<i64>>(10)?.map(|v| v.max(0) as usize),
                truncated: (row.get::<_, i64>(11)? != 0).then_some(true),
                turn_id: (turn_id > 0).then_some(turn_id),
                round: (round > 0).then_some(round),
                task_id: meta.as_ref().and_then(|m| m.task_id.clone()),
                background_kind: meta.as_ref().and_then(|m| m.background_kind),
                error_message: row.get(15)?,
            })
        }) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    pub fn read_model_switches(&self, session_id: &str) -> Vec<ModelSwitchRecord> {
        self.flush_if_dirty();
        let Ok(conn) = self.open_reader() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT provider, model, reasoning_effort, status, requested_at,
                    applied_at, message_id, wait_ms,
                    context_window, max_tokens, thinking_budget
             FROM model_switches
             WHERE session_id = ?1
             ORDER BY id ASC",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![session_id], |row| {
            Ok(ModelSwitchRecord {
                v: super::model_switch_log::MODEL_SWITCH_VERSION,
                provider: row.get(0)?,
                model: row.get(1)?,
                reasoning_effort: row.get(2)?,
                status: row.get(3)?,
                requested_at: row.get::<_, i64>(4)?.max(0) as u64,
                applied_at: row.get::<_, Option<i64>>(5)?.map(|v| v.max(0) as u64),
                message_id: row.get(6)?,
                wait_ms: row.get::<_, Option<i64>>(7)?.map(|v| v.max(0) as u64),
                context_window: row.get::<_, Option<i64>>(8)?.map(|v| v.max(0) as u32),
                max_tokens: row.get::<_, Option<i64>>(9)?.map(|v| v.max(0) as u32),
                thinking_budget: row.get::<_, Option<i64>>(10)?.map(|v| v.max(0) as u32),
            })
        }) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    pub fn read_session_telemetry(&self, session_id: &str) -> Option<SessionTelemetry> {
        self.flush_if_dirty();
        let conn = self.open_reader().ok()?;
        let payload: String = conn
            .query_row(
                "SELECT payload_json FROM session_telemetry_kv WHERE session_id = ?1",
                params![session_id],
                |row| row.get(0),
            )
            .ok()?;
        serde_json::from_str::<SessionTelemetry>(&payload).ok()
    }

    pub fn read_all_provider_activity(&self) -> Vec<ProviderActivityRow> {
        self.flush_if_dirty();
        let Ok(conn) = self.open_reader() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT entity_kind, entity_id, last_used_at, created_at, use_count
             FROM provider_activity",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |row| {
            Ok(ProviderActivityRow {
                entity_kind: row.get(0)?,
                entity_id: row.get(1)?,
                last_used_at: row.get(2)?,
                created_at: row.get(3)?,
                use_count: row.get::<_, i64>(4)?.max(0),
            })
        }) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    pub fn read_eval_round_deltas(&self, session_id: &str) -> Vec<EvalRoundDeltaRow> {
        self.flush_if_dirty();
        let Ok(conn) = self.open_reader() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT eval_seq, turn_id, round_index, request_id, cache_epoch,
                    provider, model, context_bundle_sha256, options_json,
                    total_non_sys_msgs, prefix_keep, messages_delta_blob,
                    ttft_ms, reasoning_elapsed_ms, elapsed_ms,
                    tokens_in, tokens_cached, tokens_out,
                    used_tokens, ctx_window, utilization, finish_reason,
                    provider_model, provider_response_id, response_msg_blob, created_at_ms
             FROM eval_round_deltas
             WHERE session_id = ?1
             ORDER BY eval_seq ASC",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![session_id], |row| {
            Ok(EvalRoundDeltaRow {
                seq: row.get::<_, i64>(0)?.max(0) as u64,
                turn_id: row.get::<_, i64>(1)?.max(0) as u64,
                round_index: row.get::<_, i64>(2)?.max(0) as u32,
                request_id: row.get::<_, i64>(3)?.max(0) as u64,
                cache_epoch: row.get::<_, i64>(4)?.max(0) as u64,
                provider: row.get(5)?,
                model: row.get(6)?,
                context_bundle_sha256: row.get(7)?,
                options_json: row.get(8)?,
                total_non_sys_msgs: row.get::<_, i64>(9)?.max(0) as usize,
                prefix_keep: row.get::<_, i64>(10)?.max(0) as usize,
                messages_delta_blob: row.get(11)?,
                ttft_ms: row.get::<_, Option<i64>>(12)?.map(|v| v.max(0) as u64),
                reasoning_elapsed_ms: row.get::<_, Option<i64>>(13)?.map(|v| v.max(0) as u64),
                elapsed_ms: row.get::<_, Option<i64>>(14)?.map(|v| v.max(0) as u64),
                tokens_in: row.get::<_, Option<i64>>(15)?.unwrap_or(0).max(0) as u32,
                tokens_cached: row.get::<_, Option<i64>>(16)?.unwrap_or(0).max(0) as u32,
                tokens_out: row.get::<_, Option<i64>>(17)?.unwrap_or(0).max(0) as u32,
                used_tokens: row.get::<_, Option<i64>>(18)?.unwrap_or(0).max(0) as u32,
                ctx_window: row.get::<_, Option<i64>>(19)?.unwrap_or(0).max(0) as u32,
                utilization: row.get::<_, Option<f64>>(20)?.map(|v| v as f32),
                finish_reason: row.get(21)?,
                provider_model: row.get(22)?,
                provider_response_id: row.get(23)?,
                response_msg_blob: row.get(24)?,
                created_at_ms: row.get::<_, i64>(25)?.max(0) as u64,
            })
        }) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    /// Reconstruct chronological [`TraceRecord`] entries from `eval_round_deltas` + `trace_spans`.
    pub fn read_trace_records(&self, session_id: &str) -> Vec<TraceRecord> {
        let deltas = self.read_eval_round_deltas(session_id);
        let spans = self.read_trace_spans(session_id);
        let blobs = self.blobs_store();
        let mut keyed: Vec<(u64, u8, TraceRecord)> = Vec::new();

        for row in deltas {
            if !row.context_bundle_sha256.is_empty() {
                if let Ok(raw_delta) = decompress_zstd_bytes(&row.messages_delta_blob) {
                    if let (Ok(options), Ok(mut messages_delta)) = (
                        serde_json::from_str::<ChatOptions>(&row.options_json),
                        serde_json::from_slice::<Vec<Message>>(&raw_delta),
                    ) {
                        if let Some(store) = &blobs {
                            store.hydrate_messages_images(&mut messages_delta);
                        }
                        keyed.push((
                            row.created_at_ms,
                            0,
                            TraceRecord::RoundRequest {
                                v: EVAL_TRACE_VERSION,
                                seq: row.seq,
                                ts_ms: row.created_at_ms,
                                turn_id: row.turn_id,
                                round: row.round_index,
                                request_id: row.request_id,
                                cache_epoch: row.cache_epoch,
                                provider: row.provider,
                                model: row.model,
                                context_hash: row.context_bundle_sha256,
                                options,
                                total_non_system_messages: row.total_non_sys_msgs,
                                prefix_keep: row.prefix_keep,
                                messages_delta,
                            },
                        ));
                    }
                }
            }
            if let Some(blob) = row.response_msg_blob {
                if let Ok(raw_msg) = decompress_zstd_bytes(&blob) {
                    if let Ok(mut assistant_message) = serde_json::from_slice::<Message>(&raw_msg) {
                        if let Some(store) = &blobs {
                            store.hydrate_image_contents(&mut assistant_message.images);
                        }
                        let resp_ts = row
                            .created_at_ms
                            .saturating_add(row.elapsed_ms.unwrap_or(0));
                        keyed.push((
                            resp_ts,
                            1,
                            TraceRecord::RoundResponse {
                                v: EVAL_TRACE_VERSION,
                                ts_ms: resp_ts,
                                turn_id: row.turn_id,
                                round: row.round_index,
                                request_id: row.request_id,
                                ttft_ms: row.ttft_ms,
                                reasoning_elapsed_ms: row.reasoning_elapsed_ms.unwrap_or(0),
                                elapsed_ms: row.elapsed_ms.unwrap_or(0),
                                tokens: TokenUsage {
                                    prompt: row.tokens_in,
                                    cached: row.tokens_cached,
                                    completion: row.tokens_out,
                                },
                                used_tokens: row.used_tokens,
                                ctx_window: row.ctx_window,
                                utilization: row.utilization.unwrap_or(0.0),
                                finish_reason: row.finish_reason.unwrap_or_default(),
                                provider_model: row.provider_model,
                                provider_response_id: row.provider_response_id,
                                assistant_message,
                            },
                        ));
                    }
                }
            }
        }

        for span in spans {
            if !matches!(
                span.kind.as_str(),
                "compaction" | "compaction_event" | "system_notice" | "turn_complete"
            ) {
                continue;
            }
            if let Some(detail) = span.detail_json {
                if let Ok(record) = serde_json::from_str::<TraceRecord>(&detail) {
                    keyed.push((span.started_at_ms, 2, record));
                }
            }
        }

        keyed.sort_by_key(|(ts, ord, _)| (*ts, *ord));
        keyed.into_iter().map(|(_, _, rec)| rec).collect()
    }
}

fn now_ms_u64() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn parse_http_status_from_text(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    for i in 0..bytes.len().saturating_sub(2) {
        if bytes[i].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
            && bytes[i + 2].is_ascii_digit()
        {
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_digit();
            let next_ok = i + 3 == bytes.len() || !bytes[i + 3].is_ascii_digit();
            if prev_ok && next_ok {
                if let Ok(code) = text[i..i + 3].parse::<i64>() {
                    if matches!(code, 400..=499 | 500..=599) {
                        return Some(code);
                    }
                }
            }
        }
    }
    None
}

fn parse_retry_attempt_from_text(text: &str) -> u32 {
    let lower = text.to_ascii_lowercase();
    for marker in ["retry #", "attempt #", "attempt ", "retry ", "#"] {
        if let Some(pos) = lower.find(marker) {
            let tail = &lower[pos + marker.len()..];
            let digits: String = tail
                .chars()
                .skip_while(|c| *c == ' ')
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(n) = digits.parse::<u32>() {
                if n > 0 && n <= 100 {
                    return n;
                }
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::blob_store::{BlobKind, GlobalBlobStore};
    use jeikcode_kernel::message::{MessageMeta, Role};
    use jeikcode_kernel::provider::ToolChoice;
    use jeikcode_kernel::tool::ToolCall;

    #[test]
    fn micro_batch_spans_loop_detection_fts_and_ttl_prune() {
        let dir = tempfile::tempdir().unwrap();
        let db = TelemetryDb::open(dir.path().join("telemetry.db")).unwrap();

        for i in 1..=3 {
            let mut rec = ToolMetricRecord::running(format!("c{i}"), "edit", 1_000 + i, 20);
            rec.target_hint = Some("src/main.rs".into());
            rec.turn_id = Some(1);
            rec.round = Some(i as u32);
            db.record_tool_metric("s-loop", &rec);
            let done = rec.finished(ToolMetricStatus::Error, 1_100 + i, 100);
            db.record_tool_metric("s-loop", &done);
        }

        db.record_span(SpanWrite {
            span_id: "err-1".into(),
            parent_span_id: None,
            root_session_id: "s-loop".into(),
            agent_run_id: "s-loop".into(),
            parent_call_id: None,
            turn_id: 1,
            round_index: 4,
            part_id: None,
            event_id: None,
            call_id: None,
            kind: "llm_retry".into(),
            name: "openai".into(),
            started_at_ms: now_ms().max(0) as u64,
            first_token_ms: None,
            reasoning_elapsed_ms: None,
            ended_at_ms: None,
            duration_ms: Some(250),
            switch_ms: 0,
            approval_wait_ms: 0,
            status: "error".into(),
            error_kind: Some("rate_limit_429".into()),
            error_message: Some("upstream quota exhausted retry".into()),
            http_status: Some(429),
            retry_attempt: 1,
            backoff_ms: 500,
            target_resource: None,
            args_hash: None,
            result_hash: None,
            repaired_args: false,
            truncated: false,
            result_bytes: None,
            is_repeat_failure: false,
            utilization: None,
            stop_reason: None,
            tokens_in: 0,
            tokens_out: 0,
            tokens_cached: 0,
            detail_json: None,
        });

        let metrics = db.read_tool_metrics_events("s-loop");
        assert_eq!(metrics.len(), 3);
        assert!(metrics.iter().all(|m| m.status == ToolMetricStatus::Error));

        let suspects = db.detect_repeat_failures("s-loop", 3);
        assert_eq!(suspects.len(), 1);
        assert_eq!(suspects[0].target_resource, "src/main.rs");
        assert_eq!(suspects[0].repeat_count, 3);

        let hits = db.search_trace_errors("quota exhausted", 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].span_id, "err-1");

        // Verify 14-day TTL drops old tool spans (started at ~1000ms) while keeping fresh err-1.
        let removed = db.prune_older_than(DEFAULT_TELEMETRY_TTL_MS);
        assert!(removed >= 3);
        let remaining_spans = db.read_trace_spans("s-loop");
        assert_eq!(remaining_spans.len(), 1);
        assert_eq!(remaining_spans[0].span_id, "err-1");
    }

    #[test]
    fn eval_round_deltas_reconstruct_losslessly_with_blob_store() {
        let dir = tempfile::tempdir().unwrap();
        let db = TelemetryDb::open(dir.path().join("telemetry.db")).unwrap();
        let blobs = GlobalBlobStore::open(dir.path().join("blobs")).unwrap();

        let bundle_payload = serde_json::json!({
            "v": 1,
            "context_hash": "placeholder",
            "created_at_ms": 1,
            "system_messages": [Message::system("You are helpful.")],
            "tools": [],
        });
        let bundle_bytes = serde_json::to_vec(&bundle_payload).unwrap();
        let bundle_sha = blobs
            .put_typed(
                &bundle_bytes,
                BlobKind::EvalBundle,
                Some("application/json"),
            )
            .unwrap();

        let opts = ChatOptions {
            max_tokens: Some(2048),
            tool_choice: ToolChoice::Auto,
            ..Default::default()
        };
        let u1 = Message::user("Hello");
        let a1 = Message::assistant(
            "Calling tool",
            vec![ToolCall {
                id: "call-1".into(),
                name: "read".into(),
                arguments: r#"{"path":"a.rs"}"#.into(),
            }],
        );
        let t1 = Message::tool_result("call-1", "fn main() {}", false);

        db.record_eval_round_request(
            "s-eval",
            1,
            100,
            1,
            1,
            1,
            0,
            "openai",
            "gpt-test",
            &bundle_sha,
            &opts,
            1,
            0,
            std::slice::from_ref(&u1),
        );
        db.record_eval_round_request(
            "s-eval",
            2,
            200,
            1,
            2,
            2,
            0,
            "openai",
            "gpt-test",
            &bundle_sha,
            &opts,
            3,
            1,
            &[a1.clone(), t1.clone()],
        );
        let mut resp = Message::assistant("Done", vec![]);
        resp.meta = Some(MessageMeta {
            turn_id: 1,
            round: 2,
            request_id: 2,
            ..Default::default()
        });
        db.record_eval_round_response(
            "s-eval",
            250,
            1,
            2,
            2,
            Some(45),
            12,
            100,
            TokenUsage {
                prompt: 100,
                cached: 60,
                completion: 20,
            },
            100,
            4096,
            0.024,
            "stop",
            Some("gpt-test"),
            Some("resp-1"),
            &resp,
        );

        let records = db.read_trace_records("s-eval");
        assert_eq!(records.len(), 3);
        let mut non_sys = Vec::new();
        let mut last_bundle = String::new();
        for rec in &records {
            if let TraceRecord::RoundRequest {
                prefix_keep,
                messages_delta,
                context_hash,
                ..
            } = rec
            {
                let keep = (*prefix_keep).min(non_sys.len());
                non_sys.truncate(keep);
                non_sys.extend(messages_delta.clone());
                last_bundle = context_hash.clone();
            }
        }
        assert_eq!(last_bundle, bundle_sha);
        assert_eq!(non_sys, vec![u1, a1, t1]);
        assert!(blobs.get_bytes(&bundle_sha).unwrap().is_some());
        assert_eq!(non_sys[0].role, Role::User);
    }

    #[test]
    fn delete_session_mark_rewound_and_prune_release_eval_delta_refs() {
        use base64::Engine as _;
        let dir = tempfile::tempdir().unwrap();
        let db = TelemetryDb::open(dir.path().join("telemetry.db")).unwrap();
        let blobs = GlobalBlobStore::open_shared(dir.path().join("blobs")).unwrap();

        let raw_png = vec![0x89, 0x50, 0x4E, 0x47, 1, 3, 5, 7];
        let b64 = base64::engine::general_purpose::STANDARD.encode(&raw_png);
        let img_sha = sha256_hex(&raw_png);
        let mut msg = Message::user("eval img");
        msg.images.push(jeikcode_kernel::message::ImageContent::new(
            "image/png",
            &b64,
        ));

        let opts = ChatOptions::default();
        db.record_eval_round_request(
            "s-rw",
            1,
            1_000,
            1,
            1,
            1,
            0,
            "openai",
            "gpt-test",
            "",
            &opts,
            1,
            0,
            std::slice::from_ref(&msg),
        );
        db.record_eval_round_request(
            "s-rw",
            2,
            now_ms().max(0) as u64,
            2,
            1,
            2,
            0,
            "openai",
            "gpt-test",
            "",
            &opts,
            1,
            0,
            &[Message::user("turn 2")],
        );
        db.record_model_switch(
            "s-rw",
            &ModelSwitchRecord {
                v: 1,
                provider: "openai".into(),
                model: "gpt-test".into(),
                reasoning_effort: None,
                status: "applied".into(),
                requested_at: now_ms().max(0) as u64,
                applied_at: None,
                message_id: None,
                wait_ms: None,
                context_window: None,
                max_tokens: None,
                thinking_budget: None,
            },
        );
        db.upsert_session_telemetry("s-rw", "{}".into(), 3, 5_000);
        assert_eq!(db.session_telemetry_revision("s-rw"), Some((5_000, 3)));
        db.set_meta_value("provider_activity_initialized", "1");
        assert_eq!(
            db.get_meta_value("provider_activity_initialized")
                .as_deref(),
            Some("1")
        );

        db.mark_rewound("s-rw", 2);
        db.flush_if_dirty();
        {
            let conn = db.open_reader().unwrap();
            let rewound_t1: i64 = conn
                .query_row(
                    "SELECT rewound FROM eval_round_deltas WHERE session_id = 's-rw' AND eval_seq = 1",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            let rewound_t2: i64 = conn
                .query_row(
                    "SELECT rewound FROM eval_round_deltas WHERE session_id = 's-rw' AND eval_seq = 2",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(rewound_t1, 0);
            assert_eq!(rewound_t2, 1);
        }

        // Expiring eval_seq=1 releases its `eval_delta` blob_ref and unpins the image.
        let removed = db.prune_older_than(DEFAULT_TELEMETRY_TTL_MS);
        assert!(removed >= 1);
        let pinned_after_prune: i64 = {
            let conn = Connection::open(dir.path().join("blobs").join("meta.db")).unwrap();
            conn.query_row(
                "SELECT pinned FROM blobs_meta WHERE sha256 = ?1",
                params![img_sha],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(pinned_after_prune, 0);

        db.delete_session("s-rw");
        assert!(db.read_eval_round_deltas("s-rw").is_empty());
        assert!(db.read_model_switches("s-rw").is_empty());
        assert_eq!(db.session_telemetry_revision("s-rw"), None);
        drop(blobs);
    }

    #[test]
    fn records_compaction_tiers_lifecycle_notice_metadata_and_named_events() {
        let dir = tempfile::tempdir().unwrap();
        let db = TelemetryDb::open(dir.path().join("telemetry.db")).unwrap();

        db.record_trace_event(
            "s-events",
            &TraceRecord::Compaction {
                v: 1,
                ts_ms: 1000,
                turn_id: Some(3),
                round: Some(2),
                epoch_before: 1,
                epoch_after: 2,
                trigger: jeikcode_kernel::message::CompactTrigger::Auto { utilization: 0.77 },
                removed: 0,
                bytes_before: 1000,
                bytes_after: 600,
                notice_text: "folded".to_string(),
                strategy: Some("precompute".to_string()),
                stage: Some("tier1_cold_fold".to_string()),
                summary_mode: None,
                fold_reason: Some("ColdCache".to_string()),
                cache_warm: Some(false),
                summary_ms: None,
                commit_ms: Some(167),
                held_hit: Some(false),
                held_wait_ms: None,
                max_watermark_takeover: Some(false),
                suppressed_reason: None,
                held_discard_reason: None,
                summary_tokens_in: None,
                summary_tokens_out: None,
                summary_cache_read: None,
                summary_nudged: None,
                summary_degenerate: None,
                lookahead_skipped_fold: None,
                intra_turn_step_split: None,
                committed: Some(true),
            },
        );
        for _ in 0..2 {
            db.record_trace_event(
                "s-events",
                &TraceRecord::CompactionEvent {
                    v: 1,
                    ts_ms: 2000,
                    turn_id: Some(3),
                    round: Some(2),
                    epoch_before: Some(1),
                    epoch_after: Some(1),
                    lifecycle: "precompute_finished".to_string(),
                    status: "timed_out".to_string(),
                    strategy: Some("precompute".to_string()),
                    stage: None,
                    duration_ms: Some(180_000),
                    timeout_secs: Some(180),
                    used_tokens: Some(800_000),
                    ctx_window: Some(1_000_000),
                    reason: Some("timed_out".to_string()),
                    error_message: None,
                    detail: None,
                },
            );
        }
        db.record_trace_event(
            "s-events",
            &TraceRecord::SystemNotice {
                v: 1,
                ts_ms: 3000,
                turn_id: 3,
                round: 2,
                request_id: 9,
                event_id: "retry:1".to_string(),
                kind: jeikcode_kernel::event::NoticeKind::Retry,
                severity: jeikcode_kernel::event::NoticeSeverity::Warning,
                status: jeikcode_kernel::event::NoticeStatus::Active,
                revision: 1,
                text: "HTTP 429 rate limited, retry #3".to_string(),
            },
        );
        db.record_named_event(
            "s-events",
            "permission",
            "run_command",
            "allow_once",
            420,
            420,
            Some("c1".to_string()),
            None,
            serde_json::json!({ "source": "interactive" }),
        );
        db.record_named_event(
            "s-events",
            "steer",
            "submit",
            "applied",
            0,
            0,
            None,
            None,
            serde_json::json!({ "text_preview": "switch direction" }),
        );
        db.record_named_event(
            "s-events",
            "cancel",
            "turn_cancel",
            "cancelled",
            0,
            0,
            None,
            None,
            serde_json::json!({ "phase": "waiting_approval" }),
        );
        db.record_named_event(
            "terminal:t1",
            "pty_input",
            "t1",
            "sent",
            0,
            0,
            None,
            None,
            serde_json::json!({ "input": "git status", "raw_log_persisted": false }),
        );
        db.flush();

        let conn = db.open_reader().unwrap();
        let (name, dur, util, detail): (String, i64, f64, String) = conn
            .query_row(
                "SELECT name, duration_ms, utilization, detail_json FROM trace_spans WHERE root_session_id = 's-events' AND kind = 'compaction'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(name, "tier1_cold_fold");
        assert_eq!(dur, 167);
        assert!((util - 0.77).abs() < 0.01);
        assert!(detail.contains("\"fold_reason\":\"ColdCache\""));

        let ev_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM trace_spans WHERE root_session_id = 's-events' AND kind = 'compaction_event' AND status = 'timeout' AND duration_ms = 180000",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ev_count, 2);

        let (http, retry): (Option<i64>, i64) = conn
            .query_row(
                "SELECT http_status, retry_attempt FROM trace_spans WHERE root_session_id = 's-events' AND kind = 'system_notice'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(http, Some(429));
        assert_eq!(retry, 3);

        for kind in ["permission", "steer", "cancel"] {
            let cnt: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM trace_spans WHERE root_session_id = 's-events' AND kind = ?1",
                    params![kind],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(cnt, 1, "missing span for kind={kind}");
        }
        let pty_cnt: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM trace_spans WHERE root_session_id = 'terminal:t1' AND kind = 'pty_input'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pty_cnt, 1);
    }

    #[test]
    #[serial_test::serial]
    fn eval_round_deltas_prune_at_2d_keeping_spans_and_honoring_disable_env() {
        let dir = tempfile::tempdir().unwrap();
        let db = TelemetryDb::open(dir.path().join("telemetry.db")).unwrap();
        db.flush();
        let now = now_ms().max(0);
        let three_days_ago = now - (3 * 24 * 3600 * 1000);
        let one_day_ago = now - (24 * 3600 * 1000);

        db.record_span(SpanWrite {
            span_id: "span-3d".to_string(),
            parent_span_id: None,
            root_session_id: "s-ttl".to_string(),
            agent_run_id: "s-ttl".to_string(),
            parent_call_id: None,
            turn_id: 1,
            round_index: 1,
            part_id: None,
            event_id: None,
            call_id: None,
            kind: "compaction".to_string(),
            name: "tier1_cold_fold".to_string(),
            started_at_ms: three_days_ago as u64,
            first_token_ms: None,
            reasoning_elapsed_ms: None,
            ended_at_ms: Some(three_days_ago as u64),
            duration_ms: Some(100),
            switch_ms: 0,
            approval_wait_ms: 0,
            status: "ok".to_string(),
            error_kind: None,
            error_message: None,
            http_status: None,
            retry_attempt: 0,
            backoff_ms: 0,
            target_resource: None,
            args_hash: None,
            result_hash: None,
            repaired_args: false,
            truncated: false,
            result_bytes: None,
            is_repeat_failure: false,
            utilization: Some(0.5),
            stop_reason: None,
            tokens_in: 0,
            tokens_out: 0,
            tokens_cached: 0,
            detail_json: None,
        });
        db.flush_if_dirty();
        {
            let conn = Connection::open(dir.path().join("telemetry.db")).unwrap();
            conn.execute(
                "INSERT INTO eval_round_deltas (
                    session_id, eval_seq, turn_id, round_index, request_id, cache_epoch,
                    provider, model, context_bundle_sha256, options_json,
                    total_non_sys_msgs, prefix_keep, messages_delta_blob,
                    rewound, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?2, 0, 'p', 'm', 'sha', '{}', 1, 0, X'01', 0, ?5)",
                params!["s-ttl", 1, 1, 1, three_days_ago],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO eval_round_deltas (
                    session_id, eval_seq, turn_id, round_index, request_id, cache_epoch,
                    provider, model, context_bundle_sha256, options_json,
                    total_non_sys_msgs, prefix_keep, messages_delta_blob,
                    rewound, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?2, 0, 'p', 'm', 'sha', '{}', 1, 0, X'02', 0, ?5)",
                params!["s-ttl", 2, 2, 1, one_day_ago],
            )
            .unwrap();
        }

        // Disable env var pauses automatic pruning completely.
        std::env::set_var(TELEMETRY_DISABLE_PRUNE_ENV, "1");
        assert!(telemetry_prune_disabled());
        assert_eq!(db.prune_default_if_enabled(), 0);
        std::env::remove_var(TELEMETRY_DISABLE_PRUNE_ENV);
        assert!(!telemetry_prune_disabled());

        // Default auto-prune drops 3d eval_round_deltas while preserving 1d delta and 3d trace_spans.
        let removed = db.prune_default_if_enabled();
        assert_eq!(removed, 1);
        let conn = db.open_reader().unwrap();
        let deltas_left: Vec<i64> = conn
            .prepare("SELECT eval_seq FROM eval_round_deltas WHERE session_id = 's-ttl' ORDER BY eval_seq")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(deltas_left, vec![2]);
        let spans_left: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM trace_spans WHERE span_id = 'span-3d'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(spans_left, 1);
    }

    #[test]
    fn drain_freelist_bounded_reclaims_pages_even_without_deletes() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("freelist.db");
        let conn = open_writer_conn(&db_path).unwrap();
        conn.execute(
            "INSERT INTO eval_round_deltas (
                session_id, eval_seq, turn_id, round_index, request_id, cache_epoch,
                provider, model, context_bundle_sha256, options_json,
                total_non_sys_msgs, prefix_keep, messages_delta_blob,
                rewound, created_at_ms
             ) VALUES ('s-fl', 1, 1, 1, 1, 0, 'p', 'm', 'sha', '{}', 1, 0, zeroblob(5242880), 0, ?1)",
            params![now_ms().max(0)],
        )
        .unwrap();
        conn.execute(
            "DELETE FROM eval_round_deltas WHERE session_id = 's-fl'",
            [],
        )
        .unwrap();
        let freelist_before: i64 = conn
            .query_row("PRAGMA freelist_count;", [], |r| r.get(0))
            .unwrap();
        assert!(
            freelist_before >= TELEMETRY_VACUUM_FREELIST_THRESHOLD,
            "expected large freelist, got {freelist_before}"
        );
        drain_freelist_bounded(&conn, false);
        let freelist_after: i64 = conn
            .query_row("PRAGMA freelist_count;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            freelist_after, 0,
            "freelist must drain fully (not 1 page per batch): before={freelist_before}, after={freelist_after}"
        );
    }

    #[test]
    fn eval_round_deltas_byte_cap_prunes_oldest_rows_first() {
        let dir = tempfile::tempdir().unwrap();
        let db = TelemetryDb::open(dir.path().join("telemetry.db")).unwrap();
        db.flush();
        let now = now_ms().max(0);
        {
            let conn = Connection::open(dir.path().join("telemetry.db")).unwrap();
            for (seq, age_secs) in [(1_i64, 300_i64), (2, 200), (3, 100)] {
                conn.execute(
                    "INSERT INTO eval_round_deltas (
                        session_id, eval_seq, turn_id, round_index, request_id, cache_epoch,
                        provider, model, context_bundle_sha256, options_json,
                        total_non_sys_msgs, prefix_keep, messages_delta_blob,
                        rewound, created_at_ms
                     ) VALUES ('s-cap', ?1, ?1, 1, ?1, 0, 'p', 'm', 'sha', '{}', 1, 0, zeroblob(1000), 0, ?2)",
                    params![seq, now - age_secs * 1000],
                )
                .unwrap();
            }
        }
        let removed = db.prune_with_eval_limits(
            DEFAULT_TELEMETRY_TTL_MS,
            DEFAULT_EVAL_ROUND_DELTA_TTL_MS,
            Some(1500),
        );
        assert_eq!(removed, 2);
        let conn = db.open_reader().unwrap();
        let remaining: Vec<i64> = conn
            .prepare("SELECT eval_seq FROM eval_round_deltas WHERE session_id = 's-cap' ORDER BY eval_seq")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(remaining, vec![3]);
    }
}
