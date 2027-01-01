//! Session persistence + cross-session recall (L1).
//!
//! Two on-disk tiers, both under `$JEIKCODE_HOME/sessions/<project_hash>/` (the SAME
//! bucket scheme production uses, so old `<id>.json` and new sessions coexist):
//! - `<id>.snapshot` — the kernel [`SessionSnapshot`](jeikcode_kernel::message::SessionSnapshot)
//!   (the COMPACTED working set), rewritten every turn → used to RESUME. Lossy over
//!   time (bounded by the context window); NOT the system of record.
//! - `<id>.jsonl` — an append-only, NEVER-compacted, one-record-per-turn RAW transcript
//!   → the ground truth for RECALL (the agent retrieving any past exchange, including
//!   from OTHER sessions of the same project). Compaction shrinks the snapshot; it never
//!   touches the transcript.
//! - `<id>.meta` — fast-listing metadata (name / dirs / timestamps / turn_stats). JSON
//!   content with a `.meta` extension that deliberately AVOIDS production's `*.json`
//!   session glob, so the two schemes share a project dir without the production lister
//!   choking on our files.
//!
//! Everything is driven by EXISTING kernel seams (zero core, zero kernel change): the
//! [`SnapshotHook`] / [`TranscriptHook`] hang off the `turn_complete` terminal hook so
//! they persist HOWEVER a turn ended; `recall` is a normal tool; current-date injection
//! is an append-only tail in `pre_request`. WALL-CLOCK LIVES ONLY HERE — the kernel is
//! deliberately clock-free — so L1 stamps every record via [`now_ms`].

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(feature = "codeintel")]
pub mod blob_store;
pub mod context;
pub mod display;
pub mod eval_trace;
pub mod inputs;
#[cfg(feature = "codeintel")]
pub mod inspect;
pub mod instructions;
pub mod legacy_cleanup;
#[cfg(feature = "codeintel")]
pub mod legacy_migrate;
pub mod manager;
mod model_switch_log;
mod mtime_file;
pub mod partial;
pub mod perf_trace;
pub mod presentation;
pub mod recall;
pub mod repo;
#[cfg(feature = "provider")]
pub mod request_params;
pub mod rewind;
pub mod snapshot;
#[cfg(feature = "codeintel")]
pub mod sqlite_engine;
#[cfg(feature = "codeintel")]
pub mod sqlite_repo;
pub mod status_reminder;
#[cfg(feature = "codeintel")]
pub mod storage_migration;
pub mod task_ledger;
#[cfg(feature = "codeintel")]
pub mod telemetry_db;
pub mod tool_metrics;
pub mod transcript;
mod usage_provider;
pub mod user_wrap;
pub mod view;
#[cfg(feature = "tools")]
pub use crate::tools::write_state::WriteStateHook;
#[cfg(feature = "codeintel")]
pub use blob_store::{
    data_dir_for_sessions_root, default_blobs_dir_for, default_blobs_dir_for_inputs_root,
    default_telemetry_db_path_for, is_valid_sha256, sha256_hex, BlobKind, GlobalBlobStore,
    DEFAULT_BLOBS_MAX_AGE_MS, DEFAULT_BLOBS_MAX_BYTES, DEFAULT_BLOBS_MAX_FILES,
    DEFAULT_BLOBS_PRUNE_INTERVAL_MS, DEFAULT_BLOB_UNPIN_GRACE_MS, IMAGE_BLOB_REF_PREFIX,
    MISSING_IMAGE_PNG_BASE64,
};
pub use context::SessionContextHook;
pub use display::{
    DisplayForkCut, DisplayHook, DisplayImage, DisplayIndexRow, DisplayMeta, DisplayRecord,
    DisplayToolCall, DISPLAY_VERSION,
};
pub use eval_trace::{
    default_bundles_dir_for, evaluate_session_metrics, prune_eval_storage, read_trace_records,
    reconstruct_turn_round_upstream_request, reconstruct_upstream_request, ContextBundle,
    LatencyStats, ReconstructedUpstreamRequest, SessionEvalReport, SessionTraceEndMiddleware,
    SessionTraceHook, SessionTraceStartMiddleware, TraceRecord,
};
pub use inputs::SessionInput;
pub use legacy_cleanup::{
    is_cleanup_due, run_cleanup_with_grace, run_post_upgrade_cleanup_if_due,
    spawn_post_upgrade_cleanup, LegacyCleanupReport, LegacyCleanupState, RetiredEntry, RetiredKind,
    LEGACY_CLEANUP_SCHEMA_VERSION, RETIRED_HOME_ENTRIES,
};
#[cfg(feature = "codeintel")]
pub use legacy_migrate::{
    run_legacy_data_migration, spawn_legacy_data_migration, LegacyMigrationReport,
    LEGACY_MIGRATE_SCHEMA_VERSION,
};
pub use manager::{
    aggregate_session_cost, is_auxiliary_session_artifact, strip_session_suffix,
    validate_session_id, CatalogDiagnostic, CatalogDiagnosticKind, CatalogEntry, CatalogLocation,
    CatalogPresence, CatalogScan, ContextBreakdownStats, DetachedUsageRecorder, ForkInfo,
    ImportInfo, ImportKind, LoadedSession, ModelCostSummary, ModelPricing, ModelUsageStat,
    NativeSessionRepairOutcome, PendingPermission, SessionCostReport, SessionForkChild,
    SessionLease, SessionLineage, SessionManager, SessionMeta, SessionOrigin, SessionResult,
    SessionSidecarSpec, SessionStoreError, SessionTelemetry, StorageOwner, TokenBreakdown,
    TurnOutputBreakdown, TurnStat, SESSION_SIDECAR_SPECS,
};
pub use model_switch_log::{ModelSwitchRecord, MODEL_SWITCH_VERSION};
pub use partial::{PartialStream, PartialToolCall};
pub use presentation::{
    anchor_from_legacy_position, DisplayAnchor, LegacyTurnBoundary, PresentationEntry,
    PresentationFile, PresentationRole,
};
pub use recall::{KeywordIndex, RecallIndex, RecallTool};
pub use repo::{
    BlobStore, DisplayRevision, RevisionToken, SessionFreshnessStamp, SessionRepo, TelemetryRepo,
    TimelineReader, TranscriptFileState,
};
#[cfg(feature = "provider")]
pub use request_params::{
    EffectiveSessionRequest, SessionRequestOverride, SessionRequestSource, SESSION_REQUEST_VERSION,
};
pub use rewind::{
    FileChangeSummary, RewindPoint, WorkspaceCheckpoint, WorkspaceCheckpointError,
    WorkspaceRestoreReceipt,
};
pub use snapshot::{RewindTransactionReceipt, SnapshotHook};
#[cfg(feature = "codeintel")]
pub use sqlite_engine::{
    active_storage_engine_mode, doc_kind_for_session_path, normalize_catalog_working_dir,
    parse_requested_shard_count, recommended_shard_count, shard_index_for,
    sqlite_context_for_bucket, sqlite_data_dir_for_home, sqlite_data_dir_for_sessions_root,
    sqlite_kv_get_for_home, sqlite_kv_set_for_home, sqlite_lock_path, DbHandle,
    ShardedSqliteEngine, StorageEngineMode, SyncDurability, ALLOWED_SHARD_COUNTS,
    DEFAULT_SHARD_COUNT, SQLITE_ENGINE_SCHEMA_VERSION, WAL_WARN_BYTES,
};
#[cfg(feature = "codeintel")]
pub use sqlite_repo::{
    NewTimelineItem, NewTimelinePart, SqliteSessionStore, SqliteSessionSummary, StoredTimelineItem,
    StoredTimelinePart, TimelineSearchHit,
};
pub use status_reminder::{rewrite_session_id_in_text, StatusReminderHook};
#[cfg(feature = "codeintel")]
pub use storage_migration::{
    clean_legacy_archives, cleanup_interrupted_staging, collect_storage_status,
    create_tar_zst_archive, current_progress, execute_legacy_to_sqlite_migration,
    execute_rollback_to_legacy, extract_tar_zst_archive, is_migration_busy,
    mark_reset_client_cache, migration_busy_marker_path, set_migration_dismissed, set_progress,
    take_reset_client_cache, try_begin_migration_operation, MigrationBusyMarkerGuard,
    NewSessionDoneMarker, StorageMigrationPref, StorageMigrationProgress, StorageStatusSnapshot,
};
pub use task_ledger::{
    format_closed_records_as_interrupt_events, read_log_lines_page, read_log_lines_page_if_exists,
    read_log_lines_page_if_exists_streaming, read_log_lines_page_streaming, read_log_tail_bounded,
    read_task_ledger_at, reconcile_daemon_restart_at, record_closed_task_at,
    remove_pending_closure_at, remove_running_task_at, take_pending_closures_at,
    upsert_running_task_at, CloseReason, ClosedTaskRecord, LogPage, PersistedRunningTask,
    PersistedTaskLogRef, SessionTaskLedger,
};
#[cfg(feature = "codeintel")]
pub use telemetry_db::{
    telemetry_prune_disabled, EvalRoundDeltaRow, LoopSuspect, ProviderActivityRow, SpanWrite,
    TelemetryDb, TraceErrorHit, TraceSpanRow, DEFAULT_EVAL_ROUND_DELTA_MAX_BYTES,
    DEFAULT_EVAL_ROUND_DELTA_TTL_MS, DEFAULT_TELEMETRY_TTL_MS, TELEMETRY_DISABLE_PRUNE_ENV,
};
pub use tool_metrics::{ToolMetricRecord, ToolMetricStatus};
pub use transcript::{ToolRecord, TranscriptHook, TurnRecord, UsageRecord};
pub use usage_provider::UsageRecordingProvider;
pub use user_wrap::UserWrapHook;

/// User-facing transcript text: unwrap `user-wrap.md` and drop injected
/// `<system-reminder>` tails. Provider snapshots keep the assembled form.
pub fn user_text_for_display(working_dir: &std::path::Path, text: &str) -> String {
    crate::reminder::strip_injected_reminders_for_display(&UserWrapHook::unwrap_input_for(
        working_dir,
        text,
    ))
}

/// Current wall-clock as epoch MILLISECONDS, UTC. The single L1 time source the
/// persistence hooks stamp records with (the kernel stays clock-free).
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Non-blocking summary of process-wide session caches and shared DB pools.
pub fn memory_stats_json() -> serde_json::Value {
    #[cfg(feature = "codeintel")]
    {
        serde_json::json!({
            "sqlite_engines": sqlite_engine::shared_engines_stats(),
            "blob_stores": blob_store::shared_blob_stores_stats(),
            "telemetry_dbs": telemetry_db::shared_telemetry_dbs_stats(),
            "context_snapshot_cache": sqlite_repo::context_snapshot_cache_stats(),
            "manager_caches": manager::memory_stats_json(),
            "inputs_caches": inputs::cache_stats_json(),
            "mtime_file_cache": mtime_file::cache_stats_json(),
        })
    }
    #[cfg(not(feature = "codeintel"))]
    {
        serde_json::json!({
            "manager_caches": manager::memory_stats_json(),
            "inputs_caches": inputs::cache_stats_json(),
            "mtime_file_cache": mtime_file::cache_stats_json(),
        })
    }
}

/// Reclaim idle session caches, expired inputs caches, SQLite page-cache memory,
/// and oversized idle WAL files without blocking callers.
pub fn sweep_idle_session_caches(snapshot_ttl: std::time::Duration) -> usize {
    #[cfg(feature = "codeintel")]
    {
        const IDLE_WAL_CHECKPOINT_THRESHOLD_BYTES: u64 = 4 * 1024 * 1024;
        let evicted = sqlite_repo::sweep_idle_context_snapshot_cache(snapshot_ttl);
        let inputs_evicted = inputs::sweep_idle_inputs_cache();
        sqlite_engine::shrink_memory_shared_engines();
        sqlite_engine::passive_checkpoint_shared_engines(IDLE_WAL_CHECKPOINT_THRESHOLD_BYTES);
        telemetry_db::shrink_memory_shared_telemetry_dbs();
        evicted.saturating_add(inputs_evicted)
    }
    #[cfg(not(feature = "codeintel"))]
    {
        let _ = snapshot_ttl;
        0
    }
}

/// Close idle SQLite session shard handles (and their OS writer threads) after `idle_ttl`.
pub fn evict_idle_session_shards(idle_ttl: std::time::Duration) -> usize {
    #[cfg(feature = "codeintel")]
    {
        sqlite_engine::evict_idle_shared_engines(idle_ttl)
    }
    #[cfg(not(feature = "codeintel"))]
    {
        let _ = idle_ttl;
        0
    }
}

/// The jeikcode config/data root — delegates to the crate-shared
/// [`crate::paths::config_dir`] (one home for the rule + its documented `sudo`
/// divergence from production).
pub(crate) fn config_dir() -> PathBuf {
    crate::paths::config_dir()
}
