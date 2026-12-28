//! Stage 4B one-time idempotent migration from legacy sidecars and inline base64 images
//! into `data/telemetry.db` and `data/blobs/` (without switching `sessions.db` yet).
//!
//! Safety guarantees:
//! - Runs once per `LEGACY_MIGRATE_SCHEMA_VERSION` in a delayed background OS thread so
//!   startup latency is unaffected; retries cleanly on the next launch if any session was
//!   actively leased or the per-pass image batch cap was reached.
//! - Uses non-blocking `SessionManager::acquire_lease` for every session touched, skipping
//!   active sessions instead of racing live turns.
//! - Calls `TelemetryDb::flush()` durably before removing any migrated legacy sidecar.
//! - Preserves exact `.display.idx.jsonl` byte offsets via
//!   `SessionManager::dehydrate_display_images_on_disk`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use jeikcode_kernel::message::SessionSnapshot;
use serde::Deserialize;

use super::blob_store::{BlobKind, GlobalBlobStore, IMAGE_BLOB_REF_PREFIX};
use super::eval_trace::TraceRecord;
use super::inputs;
use super::manager::{
    atomic_write, validate_session_id, SessionManager, SessionStoreError, SessionTelemetry,
};
use super::model_switch_log::ModelSwitchRecord;
use super::telemetry_db::TelemetryDb;
use super::tool_metrics::ToolMetricRecord;

/// Bump when adding new legacy import/dehydration steps so upgraded installs run once more.
pub const LEGACY_MIGRATE_SCHEMA_VERSION: u32 = 1;

const STARTUP_DELAY: Duration = Duration::from_secs(30);
const MAX_IMAGE_MIGRATE_SESSIONS_PER_PASS: usize = 200;
const META_VERSION_KEY: &str = "legacy_migrate_schema_version";
const META_PROVIDER_INIT_KEY: &str = "provider_activity_initialized";

static MIGRATE_SPAWNED: AtomicBool = AtomicBool::new(false);
static STAGE4B_RUN_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();

pub(crate) fn acquire_stage4b_lock() -> std::sync::MutexGuard<'static, ()> {
    STAGE4B_RUN_LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn try_acquire_stage4b_lock() -> Option<std::sync::MutexGuard<'static, ()>> {
    STAGE4B_RUN_LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .try_lock()
        .ok()
}

fn migration_taking_over(home: &Path) -> bool {
    #[cfg(feature = "codeintel")]
    {
        if super::storage_migration::is_migration_busy()
            || super::sqlite_engine::active_storage_engine_mode(home)
                == super::sqlite_engine::StorageEngineMode::Sqlite
        {
            return true;
        }
    }
    let _ = home;
    false
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LegacyMigrationReport {
    pub provider_activity_rows: u64,
    pub provider_activity_file_removed: bool,
    pub telemetry_kv_migrated: u64,
    pub tool_metrics_migrated: u64,
    pub model_switches_migrated: u64,
    pub trace_sessions_migrated: u64,
    pub eval_bundles_migrated: u64,
    pub eval_bundles_removed: u64,
    pub snapshots_dehydrated: u64,
    pub displays_dehydrated: u64,
    pub inputs_dehydrated: u64,
    pub sidecars_removed: u64,
    pub skipped_leased: u64,
    pub has_more_images: bool,
}

#[derive(Deserialize)]
struct LegacyActivityRecord {
    #[serde(default)]
    last_used_at: i64,
    #[serde(default)]
    created_at: i64,
}

#[derive(Deserialize, Default)]
struct LegacyProviderActivityFile {
    #[serde(default)]
    accounts: HashMap<String, LegacyActivityRecord>,
    #[serde(default)]
    models: HashMap<String, LegacyActivityRecord>,
}

/// Spawn the one-time Stage 4B background migration thread (idempotent per process).
pub fn spawn_legacy_data_migration(home: PathBuf) {
    if MIGRATE_SPAWNED.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("jeikcode-legacy-migrate".into())
        .spawn(move || {
            std::thread::sleep(STARTUP_DELAY);
            if migration_taking_over(&home) {
                return;
            }
            let Some(_guard) = try_acquire_stage4b_lock() else {
                return;
            };
            if migration_taking_over(&home) {
                return;
            }
            let report = run_legacy_data_migration_inner(&home, false, true, |_, _| {});
            let total_work = report.provider_activity_rows
                + report.telemetry_kv_migrated
                + report.tool_metrics_migrated
                + report.model_switches_migrated
                + report.trace_sessions_migrated
                + report.snapshots_dehydrated
                + report.displays_dehydrated
                + report.inputs_dehydrated
                + report.eval_bundles_removed;
            if total_work > 0 || report.skipped_leased > 0 || report.has_more_images {
                tracing::info!(
                    target: "jeikcode::legacy_migrate",
                    provider_activity_rows = report.provider_activity_rows,
                    telemetry_kv = report.telemetry_kv_migrated,
                    tool_metrics = report.tool_metrics_migrated,
                    model_switches = report.model_switches_migrated,
                    trace_sessions = report.trace_sessions_migrated,
                    eval_bundles_migrated = report.eval_bundles_migrated,
                    eval_bundles_removed = report.eval_bundles_removed,
                    snapshots = report.snapshots_dehydrated,
                    displays = report.displays_dehydrated,
                    inputs = report.inputs_dehydrated,
                    sidecars_removed = report.sidecars_removed,
                    skipped_leased = report.skipped_leased,
                    has_more_images = report.has_more_images,
                    "Stage 4B legacy data migration pass finished"
                );
            }
        });
}

/// Execute one idempotent Stage 4B migration pass against `home`.
pub fn run_legacy_data_migration(home: &Path) -> LegacyMigrationReport {
    run_legacy_data_migration_with_progress(home, |_, _| {})
}

/// Execute one idempotent Stage 4B migration pass against `home`, reporting `(done, total)` sessions.
pub fn run_legacy_data_migration_with_progress(
    home: &Path,
    on_progress: impl FnMut(u64, u64),
) -> LegacyMigrationReport {
    let _guard = acquire_stage4b_lock();
    run_legacy_data_migration_inner(home, false, false, on_progress)
}

/// Execute Stage 4B telemetry/trace/activity migration without rewriting inline images on disk.
/// Caller MUST already hold [`acquire_stage4b_lock`] for the entire cutover so the delayed
/// background Stage 4B thread cannot concurrently mutate `sessions/` or `eval/`.
pub(crate) fn run_legacy_telemetry_migration_unlocked_with_progress(
    home: &Path,
    on_progress: impl FnMut(u64, u64),
) -> LegacyMigrationReport {
    run_legacy_data_migration_inner(home, true, false, on_progress)
}

/// Record `legacy_migrate_schema_version` after a full SQLite cutover commits cleanly.
pub(crate) fn mark_legacy_migrate_done(home: &Path) {
    let db_path = home.join("data").join("telemetry.db");
    if let Ok(db) = TelemetryDb::open_shared(db_path) {
        db.set_meta_value(META_VERSION_KEY, &LEGACY_MIGRATE_SCHEMA_VERSION.to_string());
        db.flush();
    }
}

fn flush_and_remove_sidecars(
    db: &TelemetryDb,
    pending_removals: &mut Vec<(PathBuf, bool)>,
    dirty_since_flush: &mut usize,
    report: &mut LegacyMigrationReport,
) -> bool {
    if *dirty_since_flush > 0 {
        db.flush();
        *dirty_since_flush = 0;
    }
    let mut trace_remove_failed = false;
    for (path, is_trace) in pending_removals.drain(..) {
        if path.is_file() {
            if fs::remove_file(&path).is_ok() {
                report.sidecars_removed = report.sidecars_removed.saturating_add(1);
            } else if is_trace {
                trace_remove_failed = true;
            }
        }
    }
    !trace_remove_failed
}

fn run_legacy_data_migration_inner(
    home: &Path,
    skip_inline_images: bool,
    yield_to_foreground_migration: bool,
    mut on_progress: impl FnMut(u64, u64),
) -> LegacyMigrationReport {
    let mut report = LegacyMigrationReport::default();
    let data_dir = home.join("data");
    let db_path = data_dir.join("telemetry.db");
    let blobs_dir = data_dir.join("blobs");
    let sessions_root = home.join("sessions");
    let inputs_root = home.join("session-inputs");
    let eval_bundles_dir = home.join("eval").join("bundles");
    let activity_path = home.join("provider-activity.json");

    let has_any_legacy = activity_path.exists()
        || sessions_root.is_dir()
        || inputs_root.is_dir()
        || eval_bundles_dir.is_dir();
    if !has_any_legacy {
        return report;
    }

    let Ok(db) = TelemetryDb::open_shared(db_path) else {
        return report;
    };
    let done_version = db
        .get_meta_value(META_VERSION_KEY)
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(0);
    if done_version >= LEGACY_MIGRATE_SCHEMA_VERSION {
        return report;
    }

    let Ok(blobs) = GlobalBlobStore::open_shared(blobs_dir) else {
        return report;
    };

    migrate_provider_activity(&db, &activity_path, &mut report);

    let mut bundle_cache: HashMap<String, String> = HashMap::new();
    let mut remaining_trace_files = false;
    let mut image_budget = if skip_inline_images {
        0
    } else {
        MAX_IMAGE_MIGRATE_SESSIONS_PER_PASS
    };
    let mut pending_removals: Vec<(PathBuf, bool)> = Vec::new();
    let mut dirty_since_flush: usize = 0;
    const FLUSH_BATCH_SIDECARS: usize = 128;

    let mut bucket_targets: Vec<(PathBuf, Vec<String>)> = Vec::new();
    let mut total_sessions = 0u64;
    if let Ok(buckets) = fs::read_dir(&sessions_root) {
        for bucket in buckets.flatten() {
            let bucket_path = bucket.path();
            if !bucket_path.is_dir() {
                continue;
            }
            let session_ids = collect_candidate_session_ids(&bucket_path);
            total_sessions = total_sessions.saturating_add(session_ids.len() as u64);
            bucket_targets.push((bucket_path, session_ids));
        }
    }
    let mut processed_sessions = 0u64;
    if total_sessions > 0 {
        on_progress(0, total_sessions);
    }

    for (bucket_path, session_ids) in bucket_targets {
        if yield_to_foreground_migration && migration_taking_over(home) {
            break;
        }
        let mgr = SessionManager::with_root(&bucket_path);
        for sid in session_ids {
            if yield_to_foreground_migration && migration_taking_over(home) {
                remaining_trace_files = true;
                break;
            }
            processed_sessions = processed_sessions.saturating_add(1);
            let needs_telemetry = bucket_path.join(format!("{sid}.telemetry.json")).is_file();
            let needs_metrics = bucket_path
                .join(format!("{sid}.toolmetrics.jsonl"))
                .is_file();
            let needs_switches = bucket_path
                .join(format!("{sid}.model-switches.jsonl"))
                .is_file();
            let trace_old = bucket_path.join(format!("{sid}.trace.jsonl.old"));
            let trace_cur = bucket_path.join(format!("{sid}.trace.jsonl"));
            let needs_trace = trace_old.is_file() || trace_cur.is_file();
            let snap_path = bucket_path.join(format!("{sid}.snapshot"));
            let disp_path = bucket_path.join(format!("{sid}.display.jsonl"));
            let maybe_snap_img = image_budget > 0 && file_may_have_images(&snap_path);
            let maybe_disp_img = image_budget > 0 && file_may_have_images(&disp_path);

            if !needs_telemetry
                && !needs_metrics
                && !needs_switches
                && !needs_trace
                && !maybe_snap_img
                && !maybe_disp_img
            {
                if processed_sessions % 16 == 0 || processed_sessions == total_sessions {
                    on_progress(processed_sessions, total_sessions);
                }
                continue;
            }

            let _lease = match mgr.acquire_lease(&sid) {
                Ok(lease) => lease,
                Err(SessionStoreError::SessionInUse { .. }) => {
                    report.skipped_leased = report.skipped_leased.saturating_add(1);
                    if needs_trace {
                        remaining_trace_files = true;
                    }
                    on_progress(processed_sessions, total_sessions);
                    continue;
                }
                Err(_) => {
                    if needs_trace {
                        remaining_trace_files = true;
                    }
                    on_progress(processed_sessions, total_sessions);
                    continue;
                }
            };

            if needs_telemetry {
                migrate_session_telemetry(
                    &db,
                    &bucket_path,
                    &sid,
                    &mut pending_removals,
                    &mut dirty_since_flush,
                    &mut report,
                );
            }
            if needs_metrics {
                migrate_tool_metrics(
                    &db,
                    &bucket_path,
                    &sid,
                    &mut pending_removals,
                    &mut dirty_since_flush,
                    &mut report,
                );
            }
            if needs_switches {
                migrate_model_switches(
                    &db,
                    &bucket_path,
                    &sid,
                    &mut pending_removals,
                    &mut dirty_since_flush,
                    &mut report,
                );
            }
            if needs_trace {
                let ok = migrate_trace_files(
                    &db,
                    &blobs,
                    &eval_bundles_dir,
                    &mut bundle_cache,
                    &sid,
                    &trace_old,
                    &trace_cur,
                    &mut pending_removals,
                    &mut dirty_since_flush,
                    &mut report,
                );
                if !ok {
                    remaining_trace_files = true;
                }
            }
            let mut touched_image = false;
            if maybe_snap_img && dehydrate_snapshot_file(&blobs, &snap_path, &sid) {
                report.snapshots_dehydrated = report.snapshots_dehydrated.saturating_add(1);
                touched_image = true;
            }
            if maybe_disp_img {
                if let Ok(true) = mgr.dehydrate_display_images_on_disk(&sid) {
                    report.displays_dehydrated = report.displays_dehydrated.saturating_add(1);
                    touched_image = true;
                }
            }
            if touched_image {
                image_budget = image_budget.saturating_sub(1);
                if image_budget == 0 {
                    report.has_more_images = true;
                }
            }
            if pending_removals.len() >= FLUSH_BATCH_SIDECARS {
                if !flush_and_remove_sidecars(
                    &db,
                    &mut pending_removals,
                    &mut dirty_since_flush,
                    &mut report,
                ) {
                    remaining_trace_files = true;
                }
            }
            on_progress(processed_sessions, total_sessions);
        }
        if !flush_and_remove_sidecars(
            &db,
            &mut pending_removals,
            &mut dirty_since_flush,
            &mut report,
        ) {
            remaining_trace_files = true;
        }
    }

    if inputs_root.is_dir() && image_budget > 0 {
        if let Ok(entries) = fs::read_dir(&inputs_root) {
            for entry in entries.flatten() {
                if image_budget == 0 {
                    report.has_more_images = true;
                    break;
                }
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let name = entry.file_name();
                let Some(sid) = name
                    .to_string_lossy()
                    .strip_suffix(".jsonl")
                    .map(str::to_string)
                else {
                    continue;
                };
                if validate_session_id(&sid).is_err() || !file_may_have_images(&path) {
                    continue;
                }
                if let Ok(true) = inputs::dehydrate_inline_images_in_file(&inputs_root, &sid) {
                    report.inputs_dehydrated = report.inputs_dehydrated.saturating_add(1);
                    image_budget = image_budget.saturating_sub(1);
                }
            }
        }
    }

    if !flush_and_remove_sidecars(
        &db,
        &mut pending_removals,
        &mut dirty_since_flush,
        &mut report,
    ) {
        remaining_trace_files = true;
    }

    if !yield_to_foreground_migration
        && !remaining_trace_files
        && report.skipped_leased == 0
        && eval_bundles_dir.is_dir()
    {
        remove_legacy_eval_bundles(&eval_bundles_dir, &mut report);
    } else if yield_to_foreground_migration
        && !migration_taking_over(home)
        && !remaining_trace_files
        && report.skipped_leased == 0
        && eval_bundles_dir.is_dir()
    {
        remove_legacy_eval_bundles(&eval_bundles_dir, &mut report);
    }

    if dirty_since_flush > 0 {
        db.flush();
    }
    if !skip_inline_images
        && !(yield_to_foreground_migration && migration_taking_over(home))
        && report.skipped_leased == 0
        && !report.has_more_images
        && !remaining_trace_files
    {
        db.set_meta_value(META_VERSION_KEY, &LEGACY_MIGRATE_SCHEMA_VERSION.to_string());
        db.flush();
    }
    report
}

fn migrate_provider_activity(
    db: &TelemetryDb,
    activity_path: &Path,
    report: &mut LegacyMigrationReport,
) {
    if !activity_path.is_file() {
        return;
    }
    let already_init = db.get_meta_value(META_PROVIDER_INIT_KEY).is_some()
        || !db.read_all_provider_activity().is_empty();
    if !already_init {
        let Ok(raw) = fs::read_to_string(activity_path) else {
            return;
        };
        let Ok(parsed) = serde_json::from_str::<LegacyProviderActivityFile>(&raw) else {
            return;
        };
        for (id, rec) in parsed.accounts {
            db.upsert_provider_activity("account", &id, rec.last_used_at, rec.created_at, 0);
            report.provider_activity_rows = report.provider_activity_rows.saturating_add(1);
        }
        for (id, rec) in parsed.models {
            db.upsert_provider_activity("model", &id, rec.last_used_at, rec.created_at, 0);
            report.provider_activity_rows = report.provider_activity_rows.saturating_add(1);
        }
        db.set_meta_value(META_PROVIDER_INIT_KEY, "1");
        db.flush();
    }
    if fs::remove_file(activity_path).is_ok() {
        report.provider_activity_file_removed = true;
    }
}

fn collect_candidate_session_ids(bucket_path: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(bucket_path) else {
        return Vec::new();
    };
    let mut ids = HashSet::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        for suffix in [
            ".telemetry.json",
            ".toolmetrics.jsonl",
            ".model-switches.jsonl",
            ".trace.jsonl.old",
            ".trace.jsonl",
            ".snapshot",
            ".display.jsonl",
        ] {
            if let Some(stem) = name.strip_suffix(suffix) {
                if validate_session_id(stem).is_ok() {
                    ids.insert(stem.to_string());
                }
                break;
            }
        }
    }
    ids.into_iter().collect()
}

fn migrate_session_telemetry(
    db: &TelemetryDb,
    bucket_path: &Path,
    sid: &str,
    pending_removals: &mut Vec<(PathBuf, bool)>,
    dirty_since_flush: &mut usize,
    report: &mut LegacyMigrationReport,
) {
    let path = bucket_path.join(format!("{sid}.telemetry.json"));
    if db.read_session_telemetry(sid).is_none() {
        let Ok(raw) = fs::read_to_string(&path) else {
            return;
        };
        if let Ok(parsed) = serde_json::from_str::<SessionTelemetry>(&raw) {
            db.upsert_session_telemetry(sid, raw, parsed.rev, parsed.updated_at_ms);
            *dirty_since_flush = dirty_since_flush.saturating_add(1);
            report.telemetry_kv_migrated = report.telemetry_kv_migrated.saturating_add(1);
        } else {
            return;
        }
    }
    pending_removals.push((path, false));
}

fn migrate_tool_metrics(
    db: &TelemetryDb,
    bucket_path: &Path,
    sid: &str,
    pending_removals: &mut Vec<(PathBuf, bool)>,
    dirty_since_flush: &mut usize,
    report: &mut LegacyMigrationReport,
) {
    let path = bucket_path.join(format!("{sid}.toolmetrics.jsonl"));
    if db.read_tool_metrics_events(sid).is_empty() {
        let Ok(content) = fs::read_to_string(&path) else {
            return;
        };
        let mut count = 0u64;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(rec) = serde_json::from_str::<ToolMetricRecord>(trimmed) {
                if !rec.call_id.is_empty() {
                    db.record_tool_metric(sid, &rec);
                    count = count.saturating_add(1);
                }
            }
        }
        if count > 0 {
            *dirty_since_flush = dirty_since_flush.saturating_add(1);
            report.tool_metrics_migrated = report.tool_metrics_migrated.saturating_add(count);
        }
    }
    pending_removals.push((path, false));
}

fn migrate_model_switches(
    db: &TelemetryDb,
    bucket_path: &Path,
    sid: &str,
    pending_removals: &mut Vec<(PathBuf, bool)>,
    dirty_since_flush: &mut usize,
    report: &mut LegacyMigrationReport,
) {
    let path = bucket_path.join(format!("{sid}.model-switches.jsonl"));
    if db.read_model_switches(sid).is_empty() {
        let Ok(content) = fs::read_to_string(&path) else {
            return;
        };
        let mut count = 0u64;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(rec) = serde_json::from_str::<ModelSwitchRecord>(trimmed) {
                db.record_model_switch(sid, &rec);
                count = count.saturating_add(1);
            }
        }
        if count > 0 {
            *dirty_since_flush = dirty_since_flush.saturating_add(1);
            report.model_switches_migrated = report.model_switches_migrated.saturating_add(count);
        }
    }
    pending_removals.push((path, false));
}

#[allow(clippy::too_many_arguments)]
fn migrate_trace_files(
    db: &TelemetryDb,
    blobs: &GlobalBlobStore,
    eval_bundles_dir: &Path,
    bundle_cache: &mut HashMap<String, String>,
    sid: &str,
    trace_old: &Path,
    trace_cur: &Path,
    pending_removals: &mut Vec<(PathBuf, bool)>,
    dirty_since_flush: &mut usize,
    report: &mut LegacyMigrationReport,
) -> bool {
    if db.read_trace_records(sid).is_empty() {
        let mut imported = 0u64;
        for candidate in [trace_old, trace_cur] {
            if !candidate.is_file() {
                continue;
            }
            let Ok(content) = fs::read_to_string(candidate) else {
                return false;
            };
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(record) = serde_json::from_str::<TraceRecord>(trimmed) else {
                    continue;
                };
                match record {
                    TraceRecord::RoundRequest {
                        seq,
                        ts_ms,
                        turn_id,
                        round,
                        request_id,
                        cache_epoch,
                        provider,
                        model,
                        context_hash,
                        options,
                        total_non_system_messages,
                        prefix_keep,
                        messages_delta,
                        ..
                    } => {
                        let resolved_hash = resolve_legacy_bundle_sha(
                            blobs,
                            eval_bundles_dir,
                            bundle_cache,
                            &context_hash,
                            report,
                        );
                        db.record_eval_round_request(
                            sid,
                            seq,
                            ts_ms,
                            turn_id,
                            round,
                            request_id,
                            cache_epoch,
                            &provider,
                            &model,
                            &resolved_hash,
                            &options,
                            total_non_system_messages,
                            prefix_keep,
                            &messages_delta,
                        );
                        imported = imported.saturating_add(1);
                    }
                    TraceRecord::RoundResponse {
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
                        ..
                    } => {
                        db.record_eval_round_response(
                            sid,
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
                            &finish_reason,
                            provider_model.as_deref(),
                            provider_response_id.as_deref(),
                            &assistant_message,
                        );
                        imported = imported.saturating_add(1);
                    }
                    other => {
                        db.record_trace_event(sid, &other);
                        imported = imported.saturating_add(1);
                    }
                }
            }
        }
        if imported > 0 {
            *dirty_since_flush = dirty_since_flush.saturating_add(1);
            report.trace_sessions_migrated = report.trace_sessions_migrated.saturating_add(1);
        }
    }
    for candidate in [trace_old, trace_cur] {
        if candidate.is_file() {
            pending_removals.push((candidate.to_path_buf(), true));
        }
    }
    true
}

fn resolve_legacy_bundle_sha(
    blobs: &GlobalBlobStore,
    eval_bundles_dir: &Path,
    bundle_cache: &mut HashMap<String, String>,
    context_hash: &str,
    report: &mut LegacyMigrationReport,
) -> String {
    if context_hash.is_empty() || context_hash.len() == 64 {
        return context_hash.to_string();
    }
    if let Some(cached) = bundle_cache.get(context_hash) {
        return cached.clone();
    }
    if !context_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return context_hash.to_string();
    }
    let path = eval_bundles_dir.join(format!("{context_hash}.json"));
    let Ok(bytes) = fs::read(&path) else {
        return context_hash.to_string();
    };
    if let Ok(sha) = blobs.put_typed(&bytes, BlobKind::EvalBundle, Some("application/json")) {
        bundle_cache.insert(context_hash.to_string(), sha.clone());
        report.eval_bundles_migrated = report.eval_bundles_migrated.saturating_add(1);
        return sha;
    }
    context_hash.to_string()
}

fn file_may_have_images(path: &Path) -> bool {
    use std::io::Read as _;
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    const NEEDLE: &[u8] = b"\"images\":";
    let mut buf = [0u8; 65536];
    let mut carry = Vec::with_capacity(NEEDLE.len());
    loop {
        let Ok(n) = file.read(&mut buf) else {
            return false;
        };
        if n == 0 {
            return false;
        }
        if !carry.is_empty() {
            let take = NEEDLE.len().min(n);
            carry.extend_from_slice(&buf[..take]);
            if carry.windows(NEEDLE.len()).any(|w| w == NEEDLE) {
                return true;
            }
            carry.clear();
        }
        if buf[..n].windows(NEEDLE.len()).any(|w| w == NEEDLE) {
            return true;
        }
        let tail = (NEEDLE.len() - 1).min(n);
        carry.extend_from_slice(&buf[n - tail..n]);
    }
}

fn dehydrate_snapshot_file(blobs: &GlobalBlobStore, snap_path: &Path, sid: &str) -> bool {
    let Ok(bytes) = fs::read(snap_path) else {
        return false;
    };
    let Ok(mut snap) = serde_json::from_slice::<SessionSnapshot>(&bytes) else {
        return false;
    };
    let has_inline = snap.messages.iter().any(|msg| {
        msg.images
            .iter()
            .any(|img| !img.data.is_empty() && !img.data.starts_with(IMAGE_BLOB_REF_PREFIX))
    });
    if !has_inline {
        return false;
    }
    let std::borrow::Cow::Owned(dehydrated) = blobs.dehydrate_messages_images(&snap.messages)
    else {
        return false;
    };
    snap.messages = dehydrated;
    blobs.record_image_refs_from_messages("session", sid, &snap.messages);
    let Ok(out) = serde_json::to_vec(&snap) else {
        return false;
    };
    atomic_write(snap_path, &out).is_ok()
}

fn remove_legacy_eval_bundles(eval_bundles_dir: &Path, report: &mut LegacyMigrationReport) {
    let Ok(entries) = fs::read_dir(eval_bundles_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && fs::remove_file(&path).is_ok() {
            report.eval_bundles_removed = report.eval_bundles_removed.saturating_add(1);
        }
    }
    if let Ok(mut check) = fs::read_dir(eval_bundles_dir) {
        if check.next().is_none() {
            let _ = fs::remove_dir(eval_bundles_dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::repo::TimelineReader as _;
    use base64::Engine as _;
    use jeikcode_kernel::message::{ImageContent, Message};
    use jeikcode_kernel::provider::ChatOptions;

    #[test]
    fn migrates_legacy_telemetry_bundles_and_inline_images_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let bucket = home.join("sessions").join("proj-a");
        let inputs_dir = home.join("session-inputs");
        let eval_dir = home.join("eval").join("bundles");
        fs::create_dir_all(&bucket).unwrap();
        fs::create_dir_all(&inputs_dir).unwrap();
        fs::create_dir_all(&eval_dir).unwrap();

        let sid = "11111111-1111-1111-1111-111111111111";
        let leased_sid = "22222222-2222-2222-2222-222222222222";
        let mgr = SessionManager::with_root(&bucket);
        let active_lease = mgr.acquire_lease(leased_sid).unwrap();

        // 1. Legacy provider-activity.json
        fs::write(
            home.join("provider-activity.json"),
            r#"{"accounts":{"acc1":{"last_used_at":100,"created_at":10}},"models":{"m1":{"last_used_at":200,"created_at":20}}}"#,
        )
        .unwrap();

        // 2. Legacy session telemetry, tool metrics, model switches, and trace + 16-hex bundle
        fs::write(
            bucket.join(format!("{sid}.telemetry.json")),
            r#"{"rev":4,"updated_at_ms":500,"prompt":12,"completion":3,"cached":2}"#,
        )
        .unwrap();
        let tm = ToolMetricRecord::running("c1", "read", 1_000, 5);
        fs::write(
            bucket.join(format!("{sid}.toolmetrics.jsonl")),
            format!("{}\n", serde_json::to_string(&tm).unwrap()),
        )
        .unwrap();
        let ms = ModelSwitchRecord {
            v: 1,
            provider: "openai".into(),
            model: "gpt-test".into(),
            reasoning_effort: None,
            status: "applied".into(),
            requested_at: 2_000,
            applied_at: Some(2_010),
            message_id: Some("m-1".into()),
            wait_ms: Some(10),
            context_window: None,
            max_tokens: None,
            thinking_budget: None,
        };
        fs::write(
            bucket.join(format!("{sid}.model-switches.jsonl")),
            format!("{}\n", serde_json::to_string(&ms).unwrap()),
        )
        .unwrap();
        fs::write(
            eval_dir.join("0123456789abcdef.json"),
            r#"{"v":1,"context_hash":"0123456789abcdef","created_at_ms":1,"system_messages":[],"tools":[]}"#,
        )
        .unwrap();
        let trace_req = TraceRecord::RoundRequest {
            v: 1,
            seq: 1,
            ts_ms: 3_000,
            turn_id: 1,
            round: 1,
            request_id: 1,
            cache_epoch: 0,
            provider: "openai".into(),
            model: "gpt-test".into(),
            context_hash: "0123456789abcdef".into(),
            options: ChatOptions::default(),
            total_non_system_messages: 1,
            prefix_keep: 0,
            messages_delta: vec![Message::user("hi trace")],
        };
        fs::write(
            bucket.join(format!("{sid}.trace.jsonl")),
            format!("{}\n", serde_json::to_string(&trace_req).unwrap()),
        )
        .unwrap();
        // Leased session sidecar must be skipped cleanly.
        fs::write(
            bucket.join(format!("{leased_sid}.telemetry.json")),
            r#"{"rev":1,"updated_at_ms":10}"#,
        )
        .unwrap();

        // 3. Inline base64 images in snapshot, display log, and session-inputs
        let raw_png = vec![0x89, 0x50, 0x4E, 0x47, 7, 7, 7, 7];
        let b64 = base64::engine::general_purpose::STANDARD.encode(&raw_png);
        let mut msg = Message::user("img");
        msg.images.push(ImageContent::new("image/png", &b64));
        let snap = SessionSnapshot::new(vec![msg]);
        fs::write(
            bucket.join(format!("{sid}.snapshot")),
            serde_json::to_vec(&snap).unwrap(),
        )
        .unwrap();
        let disp = crate::session::display::DisplayRecord {
            v: crate::session::display::DISPLAY_VERSION,
            session_id: sid.into(),
            turn_id: 1,
            index: 0,
            seq: 1,
            role: "user".into(),
            content: "img".into(),
            images: vec![crate::session::display::DisplayImage {
                media_type: "image/png".into(),
                data: b64.clone(),
                missing: false,
            }],
            ..Default::default()
        };
        let disp_line = format!("{}\n", serde_json::to_string(&disp).unwrap());
        fs::write(bucket.join(format!("{sid}.display.jsonl")), disp_line).unwrap();
        let meta = crate::session::display::DisplayMeta {
            v: crate::session::display::DISPLAY_VERSION,
            complete: true,
            last_turn_id: 1,
            last_seq: 1,
            completed_turns: vec![1],
            ..Default::default()
        };
        fs::write(
            bucket.join(format!("{sid}.display.meta.json")),
            serde_json::to_vec(&meta).unwrap(),
        )
        .unwrap();
        let input = crate::session::inputs::SessionInput {
            id: "in-1".into(),
            seq: 1,
            session_id: sid.into(),
            delivery: "prompt".into(),
            status: "admitted".into(),
            text: "img".into(),
            images: vec![ImageContent::new("image/png", &b64)],
            ..Default::default()
        };
        fs::write(
            inputs_dir.join(format!("{sid}.jsonl")),
            format!("{}\n", serde_json::to_string(&input).unwrap()),
        )
        .unwrap();

        // First pass skips `leased_sid` so schema version stays pending.
        let r1 = run_legacy_data_migration(home);
        assert_eq!(r1.provider_activity_rows, 2);
        assert!(r1.provider_activity_file_removed);
        assert_eq!(r1.telemetry_kv_migrated, 1);
        assert_eq!(r1.tool_metrics_migrated, 1);
        assert_eq!(r1.model_switches_migrated, 1);
        assert_eq!(r1.trace_sessions_migrated, 1);
        assert_eq!(r1.eval_bundles_migrated, 1);
        assert_eq!(r1.eval_bundles_removed, 0);
        assert_eq!(r1.snapshots_dehydrated, 1);
        assert_eq!(r1.displays_dehydrated, 1);
        assert_eq!(r1.inputs_dehydrated, 1);
        assert_eq!(r1.skipped_leased, 1);
        assert!(bucket.join(format!("{leased_sid}.telemetry.json")).exists());
        assert!(!bucket.join(format!("{sid}.trace.jsonl")).exists());
        assert!(!home.join("provider-activity.json").exists());

        // Dehydrated snapshot/display/input stay lossless when read back.
        let raw_snap = fs::read_to_string(bucket.join(format!("{sid}.snapshot"))).unwrap();
        assert!(raw_snap.contains(IMAGE_BLOB_REF_PREFIX));
        assert!(!raw_snap.contains(&b64));
        assert_eq!(
            mgr.load_snapshot(sid).unwrap().messages[0].images[0].data,
            b64
        );
        assert_eq!(inputs::list(&inputs_dir, sid)[0].images[0].data, b64);
        let (_, disp_rows) = mgr.read_display_all(sid).unwrap().unwrap();
        assert_eq!(disp_rows[0].images[0].data, b64);

        // Second pass after releasing lease completes migration and marks schema done.
        drop(active_lease);
        let r2 = run_legacy_data_migration(home);
        assert_eq!(r2.telemetry_kv_migrated, 1);
        assert_eq!(r2.eval_bundles_removed, 1);
        assert_eq!(r2.skipped_leased, 0);
        let db = TelemetryDb::open_shared(home.join("data").join("telemetry.db")).unwrap();
        assert_eq!(db.get_meta_value(META_VERSION_KEY).as_deref(), Some("1"));
        assert_eq!(db.read_all_provider_activity().len(), 2);
        assert_eq!(db.read_trace_records(sid).len(), 1);
    }
}
