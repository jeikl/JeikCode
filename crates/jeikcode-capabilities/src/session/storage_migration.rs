//! Stage 5C smooth legacy-to-SQLite migration, POSIX `.tar.zst` archival, and one-click rollback.
//!
//! Safety guarantees:
//! - Staging isolation: migrations write strictly into `data/.migrate-staging/` and rollbacks
//!   extract strictly into `data/.rollback-staging/`. Interrupted staging dirs are wiped on
//!   startup so partial states can never corrupt live data.
//! - Zero external `tar` binary or extra crate dependency: writes standard POSIX ustar archives
//!   (with GNU `././@LongLink` headers for paths > 100 bytes) piped directly into `zstd`.
//! - Never touches human configs, `desktop-settings.json`, or `schedules/` during archive/rollback.
//! - Rollback gracefully shuts down `ShardedSqliteEngine` handles before moving files (Windows)
//!   and persists `done: false` + `dismissed: true` so the user is never re-prompted.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::blob_store::{GlobalBlobStore, IMAGE_BLOB_REF_PREFIX};
use super::manager::{validate_session_id, SessionManager, SessionMeta};
use super::now_ms;
use super::sqlite_engine::{
    active_storage_engine_mode, parse_requested_shard_count, recommended_shard_count,
    ShardedSqliteEngine, StorageEngineMode, DEFAULT_SHARD_COUNT,
};
use super::sqlite_repo::{
    NewTimelineItem, NewTimelinePart, SqliteSessionStore, SqliteSessionSummary,
};

// Keep `state/queues` and `session-compat` out of `ARCHIVE_DIRS`: both are still active
// disk paths in SQLite mode (offline queued steers and provider compat cache).
const ARCHIVE_DIRS: &[&str] = &["sessions", "session-inputs", "session-partials", "eval"];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageMigrationPref {
    #[serde(default)]
    pub dismissed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewSessionDoneMarker {
    pub done: bool,
    pub migrated_at_ms: u64,
    pub source_sessions: u64,
    pub shard_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_file: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StorageMigrationProgress {
    pub phase: String,
    pub percent: u8,
    #[serde(default)]
    pub percent_exact: f32,
    #[serde(default)]
    pub current: u64,
    #[serde(default)]
    pub total: u64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub busy: bool,
    pub reset_client_cache: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StorageStatusSnapshot {
    pub mode: String,
    pub runtime_ready: bool,
    pub shard_count: usize,
    pub legacy_session_count: u64,
    pub legacy_total_bytes: u64,
    #[serde(default)]
    pub scanning: bool,
    #[serde(default)]
    pub scan_done: bool,
    #[serde(default)]
    pub has_legacy_files: bool,
    pub estimated_seconds_min: u64,
    pub estimated_seconds_max: u64,
    pub dismissed: bool,
    pub archive_file: Option<String>,
    pub archive_bytes: u64,
    pub migrated_at_ms: Option<u64>,
    pub progress: StorageMigrationProgress,
}

#[derive(Default)]
struct LegacyScanSlot {
    running: AtomicBool,
    done: AtomicBool,
    has_files: AtomicBool,
    session_count: AtomicU64,
    total_bytes: AtomicU64,
}

static PROGRESS_STATE: OnceLock<Mutex<StorageMigrationProgress>> = OnceLock::new();
static MIGRATION_BUSY: AtomicBool = AtomicBool::new(false);
static LEGACY_SCAN_STATES: OnceLock<Mutex<HashMap<PathBuf, Arc<LegacyScanSlot>>>> = OnceLock::new();

fn scan_slot_for(home: &Path) -> Arc<LegacyScanSlot> {
    let map = LEGACY_SCAN_STATES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(
        guard
            .entry(home.to_path_buf())
            .or_insert_with(|| Arc::new(LegacyScanSlot::default())),
    )
}

fn reset_legacy_scan_state(home: &Path) {
    if let Some(map) = LEGACY_SCAN_STATES.get() {
        if let Ok(mut guard) = map.lock() {
            guard.remove(home);
        }
    }
}

fn has_any_legacy_session_meta(home: &Path) -> bool {
    let sessions_dir = home.join("sessions");
    let Ok(buckets) = fs::read_dir(&sessions_dir) else {
        return false;
    };
    for bucket in buckets.flatten() {
        let bpath = bucket.path();
        if !bpath.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&bpath) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().ends_with(".meta") {
                return true;
            }
        }
    }
    false
}

/// Kick off a non-blocking background scan of `sessions/` once per `home`.
/// Updates atomic counters continuously so HTTP status polls stay sub-millisecond.
fn ensure_legacy_scan_started(home: &Path) -> Arc<LegacyScanSlot> {
    let slot = scan_slot_for(home);
    if slot.done.load(Ordering::Acquire) {
        return slot;
    }
    if slot
        .running
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        slot.has_files
            .store(has_any_legacy_session_meta(home), Ordering::Release);
        slot.session_count.store(0, Ordering::Release);
        slot.total_bytes.store(0, Ordering::Release);
        let home_owned = home.to_path_buf();
        let slot_bg = Arc::clone(&slot);
        let spawned = std::thread::Builder::new()
            .name("jeikcode-legacy-scan".into())
            .spawn(move || {
                scan_legacy_stats_into(&home_owned, &slot_bg);
                slot_bg.done.store(true, Ordering::Release);
                slot_bg.running.store(false, Ordering::Release);
            });
        if spawned.is_err() {
            scan_legacy_stats_into(home, &slot);
            slot.done.store(true, Ordering::Release);
            slot.running.store(false, Ordering::Release);
        }
    }
    slot
}

fn wait_for_legacy_scan(home: &Path) -> (u64, u64) {
    let slot = ensure_legacy_scan_started(home);
    while slot.running.load(Ordering::Acquire) && !slot.done.load(Ordering::Acquire) {
        let count = slot.session_count.load(Ordering::Acquire);
        set_progress_detail(
            "scan",
            2.0,
            count,
            0,
            "Scanning legacy sessions",
            true,
            None,
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    (
        slot.session_count.load(Ordering::Acquire),
        slot.total_bytes.load(Ordering::Acquire),
    )
}

fn progress_cell() -> &'static Mutex<StorageMigrationProgress> {
    PROGRESS_STATE.get_or_init(|| {
        Mutex::new(StorageMigrationProgress {
            phase: "idle".into(),
            percent: 0,
            percent_exact: 0.0,
            current: 0,
            total: 0,
            message: String::new(),
            error: None,
            busy: false,
            reset_client_cache: false,
        })
    })
}

/// Atomically claim the single in-process migration/rollback slot.
pub fn try_begin_migration_operation(phase: &str, percent: u8, message: &str) -> bool {
    if MIGRATION_BUSY
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    if let Ok(mut guard) = progress_cell().lock() {
        guard.phase = phase.to_string();
        guard.percent = percent;
        guard.percent_exact = percent as f32;
        guard.current = 0;
        guard.total = 0;
        guard.message = message.to_string();
        guard.busy = true;
        guard.error = None;
    }
    true
}

pub fn set_progress(phase: &str, percent: u8, message: &str, busy: bool, error: Option<String>) {
    set_progress_detail(phase, percent as f32, 0, 0, message, busy, error);
}

pub fn set_progress_detail(
    phase: &str,
    percent_exact: f32,
    current: u64,
    total: u64,
    message: &str,
    busy: bool,
    error: Option<String>,
) {
    let clamped = if percent_exact.is_finite() {
        percent_exact.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let rounded = clamped.round() as u8;
    MIGRATION_BUSY.store(busy, Ordering::Release);
    if let Ok(mut guard) = progress_cell().lock() {
        guard.phase = phase.to_string();
        guard.percent = rounded;
        guard.percent_exact = clamped;
        guard.current = current;
        guard.total = total;
        guard.message = message.to_string();
        guard.busy = busy;
        guard.error = error;
    }
}

pub fn mark_reset_client_cache() {
    if let Ok(mut guard) = progress_cell().lock() {
        guard.reset_client_cache = true;
    }
}

pub fn take_reset_client_cache() -> bool {
    progress_cell()
        .lock()
        .map(|mut g| {
            let v = g.reset_client_cache;
            g.reset_client_cache = false;
            v
        })
        .unwrap_or(false)
}

pub fn current_progress() -> StorageMigrationProgress {
    progress_cell()
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

pub fn is_migration_busy() -> bool {
    MIGRATION_BUSY.load(Ordering::Acquire) || progress_cell().lock().is_ok_and(|g| g.busy)
}

/// Marker file written while a storage migration or rollback is actively running,
/// allowing the desktop shell to detect busy state in sub-millisecond time without HTTP auth.
pub fn migration_busy_marker_path(home: &Path) -> PathBuf {
    home.join("data").join(".migration-busy")
}

/// RAII guard that publishes the current daemon PID to `data/.migration-busy`
/// and deletes it automatically on normal completion, error, or panic unwind.
pub struct MigrationBusyMarkerGuard {
    path: PathBuf,
}

impl MigrationBusyMarkerGuard {
    pub fn acquire(home: &Path) -> Self {
        let path = migration_busy_marker_path(home);
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let pid = std::process::id().to_string();
        let _ = write_atomic(&path, pid.as_bytes());
        Self { path }
    }
}

impl Drop for MigrationBusyMarkerGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn pref_path(home: &Path) -> PathBuf {
    home.join("data").join("storage-migration-pref.json")
}

fn done_marker_path(home: &Path) -> PathBuf {
    home.join("data").join("new_session_done")
}

fn read_pref(home: &Path) -> StorageMigrationPref {
    fs::read(pref_path(home))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn set_migration_dismissed(home: &Path, dismissed: bool) -> io::Result<()> {
    let path = pref_path(home);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes =
        serde_json::to_vec_pretty(&StorageMigrationPref { dismissed }).map_err(io::Error::other)?;
    write_atomic(&path, &bytes)
}

fn read_done_marker(home: &Path) -> Option<NewSessionDoneMarker> {
    let bytes = fs::read(done_marker_path(home)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_done_marker(home: &Path, marker: &NewSessionDoneMarker) -> io::Result<()> {
    let path = done_marker_path(home);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(marker).map_err(io::Error::other)?;
    write_atomic(&path, &bytes)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = path.with_file_name(format!(".{name}.{}.{seq}.tmp", std::process::id()));
    {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    #[cfg(windows)]
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(path);
        let res = fs::rename(&tmp, path);
        if res.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        return res;
    }
    #[cfg(not(windows))]
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// Remove interrupted `.migrate-staging`, `.rollback-staging`, and stale `.migration-busy` markers on startup.
pub fn cleanup_interrupted_staging(home: &Path) {
    for rel in [".migrate-staging", ".rollback-staging", ".migration-busy"] {
        let path = home.join("data").join(rel);
        if !path.exists() {
            continue;
        }
        if path.is_dir() {
            let _ = fs::remove_dir_all(&path);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
}

fn latest_archive_info(home: &Path) -> Option<(String, u64)> {
    let dir = home.join("data").join("archive");
    let entries = fs::read_dir(&dir).ok()?;
    let mut best: Option<(std::time::SystemTime, String, u64)> = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("legacy-sessions-") || !name.ends_with(".tar.zst") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(b, _, _)| mtime > *b) {
            best = Some((mtime, name, meta.len()));
        }
    }
    best.map(|(_, name, len)| (name, len))
}

fn scan_legacy_stats_into(home: &Path, slot: &LegacyScanSlot) {
    let sessions_dir = home.join("sessions");
    let mut session_count = 0u64;
    let mut total_bytes = 0u64;
    let mut seen_files = 0u64;
    if let Ok(buckets) = fs::read_dir(&sessions_dir) {
        for bucket in buckets.flatten() {
            let bpath = bucket.path();
            if !bpath.is_dir() {
                continue;
            }
            if let Ok(entries) = fs::read_dir(&bpath) {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    let name_str = name.to_string_lossy();
                    if let Ok(meta) = entry.metadata() {
                        if meta.is_file() {
                            total_bytes = total_bytes.saturating_add(meta.len());
                            seen_files = seen_files.saturating_add(1);
                            if name_str.ends_with(".meta") {
                                session_count = session_count.saturating_add(1);
                                slot.has_files.store(true, Ordering::Release);
                            }
                            if seen_files % 32 == 0 {
                                slot.session_count.store(session_count, Ordering::Release);
                                slot.total_bytes.store(total_bytes, Ordering::Release);
                            }
                        }
                    }
                }
            }
            slot.session_count.store(session_count, Ordering::Release);
            slot.total_bytes.store(total_bytes, Ordering::Release);
        }
    }
    slot.session_count.store(session_count, Ordering::Release);
    slot.total_bytes.store(total_bytes, Ordering::Release);
}

pub fn collect_storage_status(home: &Path) -> StorageStatusSnapshot {
    let mode = active_storage_engine_mode(home);
    let marker = read_done_marker(home);
    let pref = read_pref(home);
    let (legacy_session_count, legacy_total_bytes, scanning, scan_done, has_legacy_files) =
        if mode == StorageEngineMode::Legacy {
            let slot = ensure_legacy_scan_started(home);
            let sessions = slot.session_count.load(Ordering::Acquire);
            let bytes = slot.total_bytes.load(Ordering::Acquire);
            let scanning = slot.running.load(Ordering::Acquire);
            let scan_done = slot.done.load(Ordering::Acquire);
            let has_files = slot.has_files.load(Ordering::Acquire) || sessions > 0;
            (sessions, bytes, scanning, scan_done, has_files)
        } else {
            (0, 0, false, true, false)
        };
    let est_mb = (legacy_total_bytes / (1024 * 1024)).max(1);
    let estimated_seconds_min = (est_mb / 80).max(5);
    let estimated_seconds_max = (est_mb / 30).max(estimated_seconds_min + 5);
    let archive = latest_archive_info(home);
    let shard_count = marker
        .as_ref()
        .map(|m| m.shard_count)
        .filter(|&n| n > 0)
        .or_else(parse_requested_shard_count)
        .unwrap_or_else(recommended_shard_count);
    StorageStatusSnapshot {
        mode: match mode {
            StorageEngineMode::Legacy => "legacy".into(),
            StorageEngineMode::Sqlite => "sqlite".into(),
        },
        runtime_ready: true,
        shard_count,
        legacy_session_count,
        legacy_total_bytes,
        scanning,
        scan_done,
        has_legacy_files,
        estimated_seconds_min,
        estimated_seconds_max,
        dismissed: pref.dismissed,
        archive_file: archive.as_ref().map(|(name, _)| name.clone()),
        archive_bytes: archive.as_ref().map(|(_, bytes)| *bytes).unwrap_or(0),
        migrated_at_ms: marker.as_ref().map(|m| m.migrated_at_ms),
        progress: current_progress(),
    }
}

pub fn clean_legacy_archives(home: &Path) -> io::Result<u64> {
    let dir = home.join("data").join("archive");
    let mut freed = 0u64;
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("legacy-sessions-") || !name.ends_with(".tar.zst") {
                continue;
            }
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            if fs::remove_file(entry.path()).is_ok() {
                freed = freed.saturating_add(len);
            }
        }
    }
    Ok(freed)
}

/// Migrate all legacy sessions into `data/.migrate-staging/`, verify with `quick_check`,
/// atomically swap into `data/`, mark `new_session_done`, and archive legacy dirs to `.tar.zst`.
pub fn execute_legacy_to_sqlite_migration(home: &Path) -> io::Result<NewSessionDoneMarker> {
    let data_dir = home.join("data");
    let staging = data_dir.join(".migrate-staging");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)?;

    let _ = wait_for_legacy_scan(home);

    set_progress_detail(
        "scan",
        4.0,
        0,
        0,
        "Migrating telemetry and media bundles",
        true,
        None,
    );
    // Run Stage 4B synchronously before archiving/deleting `sessions/` and `eval/` so telemetry,
    // model switches, tool metrics, traces, and eval bundles are never stranded inside `.tar.zst`.
    for pass in 0..64 {
        let report =
            super::legacy_migrate::run_legacy_data_migration_with_progress(home, |done, total| {
                if pass == 0 && total > 0 {
                    let pct = 4.0 + 10.0 * (done as f32 / total as f32);
                    set_progress_detail(
                        "scan",
                        pct,
                        done,
                        total,
                        "Migrating telemetry and media bundles",
                        true,
                        None,
                    );
                }
            });
        let progressed = report.provider_activity_rows > 0
            || report.telemetry_kv_migrated > 0
            || report.tool_metrics_migrated > 0
            || report.model_switches_migrated > 0
            || report.trace_sessions_migrated > 0
            || report.eval_bundles_migrated > 0
            || report.snapshots_dehydrated > 0
            || report.displays_dehydrated > 0
            || report.inputs_dehydrated > 0;
        if !report.has_more_images || !progressed {
            break;
        }
    }

    set_progress_detail("scan", 14.0, 0, 0, "Preparing session import", true, None);
    let shard_count = parse_requested_shard_count().unwrap_or_else(recommended_shard_count);
    let engine = std::sync::Arc::new(ShardedSqliteEngine::open(&staging, Some(shard_count))?);
    let blobs = GlobalBlobStore::open_shared(data_dir.join("blobs"))?;
    let store = SqliteSessionStore::new(
        std::sync::Arc::clone(&engine),
        std::sync::Arc::clone(&blobs),
    );

    let sessions_root = home.join("sessions");
    let mut session_targets: Vec<(String, PathBuf, String)> = Vec::new();
    if let Ok(buckets) = fs::read_dir(&sessions_root) {
        for bucket in buckets.flatten() {
            let bpath = bucket.path();
            if !bpath.is_dir() {
                continue;
            }
            let bucket_name = bucket.file_name().to_string_lossy().to_string();
            let Ok(entries) = fs::read_dir(&bpath) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(sid) = name
                    .to_string_lossy()
                    .strip_suffix(".meta")
                    .map(str::to_string)
                else {
                    continue;
                };
                if validate_session_id(&sid).is_err() {
                    continue;
                }
                session_targets.push((bucket_name.clone(), bpath.clone(), sid));
            }
        }
    }
    let total_sessions = session_targets.len() as u64;
    set_progress_detail(
        "import",
        15.0,
        0,
        total_sessions,
        "Importing sessions and images",
        true,
        None,
    );
    let mut imported_sessions = 0u64;
    let mut seen_sessions = 0u64;
    let mut last_import_emit = Instant::now();
    for (bucket_name, bpath, sid) in session_targets {
        seen_sessions = seen_sessions.saturating_add(1);
        let mgr = SessionManager::with_root(&bpath);
        let Ok(meta): Result<SessionMeta, _> = mgr.read_meta(&sid) else {
            if total_sessions > 0
                && (seen_sessions == total_sessions
                    || last_import_emit.elapsed() >= Duration::from_millis(40))
            {
                let pct = 15.0 + 60.0 * (seen_sessions as f32 / total_sessions as f32);
                set_progress_detail(
                    "import",
                    pct,
                    seen_sessions,
                    total_sessions,
                    "Importing sessions and images",
                    true,
                    None,
                );
                last_import_emit = Instant::now();
            }
            continue;
        };
        let created = meta.created_at.max(0) as u64;
        let updated = meta.updated_at.max(0) as u64;
        let summary = SqliteSessionSummary {
            id: sid.clone(),
            shard_id: engine.shard_idx(&sid),
            project_bucket: bucket_name,
            working_dir: meta.working_dir.clone(),
            name: meta.name.clone(),
            origin: format!("{:?}", meta.origin).to_ascii_lowercase(),
            parent_id: meta.parent_session_id.clone(),
            turn_count: u64::from(meta.turn_count).max(meta.turn_stats.len() as u64),
            message_count: u64::from(meta.message_count),
            has_error: false,
            generation: 1,
            created_at_ms: created,
            last_sent_at_ms: updated.max(created),
            updated_at_ms: updated.max(created),
        };
        let meta_json = serde_json::to_string_pretty(&meta).map_err(io::Error::other)?;
        store.upsert_raw_meta_json(
            &summary,
            &meta_json,
            meta.protocol_key.as_deref(),
            meta.parent_call_id.as_deref(),
            meta.preferred_model.as_deref(),
            meta.approval_mode.as_deref(),
        )?;
        if let Ok(snap) = mgr.load_snapshot(&sid) {
            store.save_context_snapshot(&sid, &snap)?;
        }
        let mut wrote_presentation = false;
        for (suffix, doc_kind) in [
            (".ui.json", "presentation"),
            (".jsonl", "transcript"),
            (".display.meta.json", "display_meta"),
            (".images.json", "images"),
            (".request.json", "request"),
            (".rewind.json", "rewind"),
            (".rewind.txn.json", "rewind_txn"),
            (".todo", "todo"),
            (".tasks.json", "tasks"),
            (".precompact.json", "precompact"),
            (".snapshot.inflight", "snapshot_inflight"),
            (".pending_permission.json", "pending_permission"),
        ] {
            let sidecar = bpath.join(format!("{sid}{suffix}"));
            match fs::read(&sidecar) {
                Ok(bytes) => {
                    store.save_session_doc(&sid, doc_kind, &bytes)?;
                    if doc_kind == "presentation" {
                        wrote_presentation = true;
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
        if !wrote_presentation {
            let empty_pres = serde_json::to_vec(&super::presentation::PresentationFile::default())
                .map_err(io::Error::other)?;
            store.save_session_doc(&sid, "presentation", &empty_pres)?;
        }
        let display_path = bpath.join(format!("{sid}.display.jsonl"));
        match fs::read(&display_path) {
            Ok(raw_display) => {
                let (stored_display, changed) =
                    dehydrate_display_bytes_for_migration(&blobs, &sid, &raw_display);
                store.save_session_doc(&sid, "display_log", &stored_display)?;
                if !changed {
                    let idx_path = bpath.join(format!("{sid}.display.idx.jsonl"));
                    match fs::read(&idx_path) {
                        Ok(idx_bytes) => {
                            store.save_session_doc(&sid, "display_index", &idx_bytes)?;
                        }
                        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                        Err(err) => return Err(err),
                    }
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        import_display_rows(&store, &mgr, &sid)?;
        // `append_timeline_item` asynchronously increments `sessions.message_count`;
        // overwrite with the authoritative pre-migration count queued strictly after it.
        store.set_catalog_message_count(&sid, u64::from(meta.message_count))?;
        imported_sessions = imported_sessions.saturating_add(1);
        if total_sessions > 0
            && (seen_sessions == total_sessions
                || seen_sessions == 1
                || last_import_emit.elapsed() >= Duration::from_millis(40))
        {
            let pct = 15.0 + 60.0 * (seen_sessions as f32 / total_sessions as f32);
            set_progress_detail(
                "import",
                pct,
                seen_sessions,
                total_sessions,
                "Importing sessions and images",
                true,
                None,
            );
            last_import_emit = Instant::now();
        }
    }

    // Import legacy `session-inputs/` and `session-partials/` sidecars into `session_docs`.
    for (dir_rel, suffix, doc_kind) in [
        ("session-inputs", ".jsonl", "inputs"),
        ("session-partials", ".partial.json", "partial"),
        ("session-partials", ".interrupted.json", "partial_archived"),
    ] {
        if let Ok(entries) = fs::read_dir(home.join(dir_rel)) {
            for entry in entries.flatten() {
                let fname = entry.file_name().to_string_lossy().to_string();
                let Some(sid) = fname.strip_suffix(suffix) else {
                    continue;
                };
                if validate_session_id(sid).is_err() {
                    continue;
                }
                match fs::read(entry.path()) {
                    Ok(bytes) if !bytes.is_empty() => {
                        let stored = if doc_kind == "inputs" {
                            dehydrate_inputs_bytes_for_migration(&blobs, sid, &bytes)
                        } else {
                            bytes
                        };
                        store.save_session_doc(sid, doc_kind, &stored)?;
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                    Err(err) => return Err(err),
                }
            }
        }
    }

    // Import root machine-state JSON files into `catalog.db.kv_state` (Stage 5B/5C convergence).
    for (rel, ns, key) in [
        ("sidebar-projects.json", "sidebar", "projects"),
        ("git-bindings.json", "git_binding", "bindings"),
        ("git-poll-state.json", "git_poll", "state"),
        ("mcp_trust.json", "mcp_trust", "trust"),
    ] {
        match fs::read_to_string(home.join(rel)) {
            Ok(text) => engine.kv_set(ns, key, &text)?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }

    let total_verify_steps = (1 + shard_count) as u64;
    set_progress_detail(
        "verify",
        75.0,
        0,
        total_verify_steps * 2,
        "Running quick_check verification",
        true,
        None,
    );
    engine.quick_check_all_with_progress(|step, total| {
        let pct = 75.0 + 5.0 * (step as f32 / total.max(1) as f32);
        set_progress_detail(
            "verify",
            pct,
            step as u64,
            (total * 2) as u64,
            "Running quick_check verification",
            true,
            None,
        );
    })?;
    engine.checkpoint_and_optimize_all_with_progress(|step, total| {
        let combined = total + step;
        let combined_total = total * 2;
        let pct = 80.0 + 5.0 * (step as f32 / total.max(1) as f32);
        set_progress_detail(
            "verify",
            pct,
            combined as u64,
            combined_total as u64,
            "Optimizing SQLite shards",
            true,
            None,
        );
    })?;
    engine.graceful_shutdown();
    drop(store);
    drop(engine);

    // Move verified catalog + shards into `data/`.
    let target_shards = data_dir.join("shards");
    if target_shards.exists() {
        let _ = fs::remove_dir_all(&target_shards);
    }
    fs::rename(staging.join("shards"), &target_shards)?;
    for suffix in ["", "-wal", "-shm"] {
        let src = staging.join(format!("catalog.db{suffix}"));
        if src.exists() {
            let dst = data_dir.join(format!("catalog.db{suffix}"));
            let _ = fs::remove_file(&dst);
            fs::rename(src, dst)?;
        }
    }
    let _ = fs::remove_dir_all(&staging);

    let archive_total_bytes = total_dir_bytes(home, ARCHIVE_DIRS);
    set_progress_detail(
        "archive",
        85.0,
        0,
        archive_total_bytes,
        "Archiving legacy files to .tar.zst",
        true,
        None,
    );
    let archive_name = format!("legacy-sessions-{}.tar.zst", now_ms().max(0));
    let archive_dir = data_dir.join("archive");
    fs::create_dir_all(&archive_dir)?;
    let archive_path = archive_dir.join(&archive_name);
    let mut last_arch_emit = Instant::now();
    let archived = create_tar_zst_archive_with_progress(
        home,
        ARCHIVE_DIRS,
        &archive_path,
        |done_b, tot_b| {
            if tot_b > 0
                && (done_b >= tot_b || last_arch_emit.elapsed() >= Duration::from_millis(50))
            {
                let pct = 85.0 + 14.0 * (done_b as f32 / tot_b as f32).min(1.0);
                set_progress_detail(
                    "archive",
                    pct,
                    done_b.min(tot_b),
                    tot_b,
                    "Archiving legacy files to .tar.zst",
                    true,
                    None,
                );
                last_arch_emit = Instant::now();
            }
        },
    )?;

    let marker = NewSessionDoneMarker {
        done: true,
        migrated_at_ms: now_ms().max(0) as u64,
        source_sessions: imported_sessions,
        shard_count,
        archive_file: archived.then_some(archive_name),
    };
    write_done_marker(home, &marker)?;

    // Only delete legacy dirs after the `.tar.zst` archive finished cleanly.
    if archived {
        for rel in ARCHIVE_DIRS {
            let target = home.join(rel);
            if target.is_dir() {
                let _ = fs::remove_dir_all(&target);
            }
        }
    }

    reset_legacy_scan_state(home);
    mark_reset_client_cache();
    set_progress_detail(
        "done",
        100.0,
        imported_sessions,
        imported_sessions,
        "Migration complete",
        false,
        None,
    );
    Ok(marker)
}

fn dehydrate_inputs_bytes_for_migration(blobs: &GlobalBlobStore, sid: &str, raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    for line in raw.split(|&b| b == b'\n') {
        if line.is_empty() {
            continue;
        }
        if let Ok(mut row) = serde_json::from_slice::<super::inputs::SessionInput>(line) {
            let has_inline = row
                .images
                .iter()
                .any(|img| !img.data.is_empty() && !img.data.starts_with(IMAGE_BLOB_REF_PREFIX));
            if has_inline {
                blobs.dehydrate_image_contents(&mut row.images);
                blobs.record_image_refs_from_contents("session", sid, &row.images);
                if let Ok(encoded) = serde_json::to_vec(&row) {
                    out.extend_from_slice(&encoded);
                    out.push(b'\n');
                    continue;
                }
            }
        }
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    out
}

fn hydrate_display_bytes_for_export(blobs: &GlobalBlobStore, raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    for line in raw.split(|&b| b == b'\n') {
        if line.is_empty() {
            continue;
        }
        if let Ok(mut rec) = serde_json::from_slice::<super::display::DisplayRecord>(line) {
            if rec
                .images
                .iter()
                .any(|img| img.data.starts_with(IMAGE_BLOB_REF_PREFIX))
            {
                blobs.hydrate_display_images(&mut rec.images);
                if let Ok(encoded) = serde_json::to_vec(&rec) {
                    out.extend_from_slice(&encoded);
                    out.push(b'\n');
                    continue;
                }
            }
        }
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    out
}

fn hydrate_inputs_bytes_for_export(blobs: &GlobalBlobStore, raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    for line in raw.split(|&b| b == b'\n') {
        if line.is_empty() {
            continue;
        }
        if let Ok(mut row) = serde_json::from_slice::<super::inputs::SessionInput>(line) {
            if row
                .images
                .iter()
                .any(|img| img.data.starts_with(IMAGE_BLOB_REF_PREFIX))
            {
                blobs.hydrate_image_contents(&mut row.images);
                if let Ok(encoded) = serde_json::to_vec(&row) {
                    out.extend_from_slice(&encoded);
                    out.push(b'\n');
                    continue;
                }
            }
        }
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    out
}

fn hydrate_images_sidecar_bytes_for_export(blobs: &GlobalBlobStore, raw: &[u8]) -> Vec<u8> {
    let Ok(mut val) = serde_json::from_slice::<serde_json::Value>(raw) else {
        return raw.to_vec();
    };
    let mut changed = false;
    if let Some(sets) = val.get_mut("sets").and_then(|v| v.as_array_mut()) {
        for set in sets {
            if let Some(imgs) = set.as_array_mut() {
                for img in imgs {
                    let Some(obj) = img.as_object_mut() else {
                        continue;
                    };
                    let Some(data) = obj.get("data").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    if data.starts_with(IMAGE_BLOB_REF_PREFIX) {
                        match blobs.hydrate_image_data(data) {
                            Some(encoded) => {
                                obj.insert("data".into(), serde_json::Value::String(encoded));
                            }
                            None => {
                                obj.insert(
                                    "data".into(),
                                    serde_json::Value::String(
                                        super::blob_store::MISSING_IMAGE_PNG_BASE64.to_string(),
                                    ),
                                );
                                obj.insert("missing".into(), serde_json::Value::Bool(true));
                            }
                        }
                        changed = true;
                    }
                }
            }
        }
    }
    if changed {
        serde_json::to_vec(&val).unwrap_or_else(|_| raw.to_vec())
    } else {
        raw.to_vec()
    }
}

fn hydrate_inflight_snapshot_bytes_for_export(blobs: &GlobalBlobStore, raw: &[u8]) -> Vec<u8> {
    let Ok(mut inflight) = serde_json::from_slice::<super::manager::InflightSnapshot>(raw) else {
        return raw.to_vec();
    };
    let has_blob = inflight.snapshot.messages.iter().any(|m| {
        m.images
            .iter()
            .any(|img| img.data.starts_with(IMAGE_BLOB_REF_PREFIX))
    });
    if !has_blob {
        return raw.to_vec();
    }
    blobs.hydrate_messages_images(&mut inflight.snapshot.messages);
    serde_json::to_vec(&inflight).unwrap_or_else(|_| raw.to_vec())
}

fn dehydrate_display_bytes_for_migration(
    blobs: &GlobalBlobStore,
    sid: &str,
    raw: &[u8],
) -> (Vec<u8>, bool) {
    let mut out = Vec::with_capacity(raw.len());
    let mut changed = false;
    for line in raw.split(|&b| b == b'\n') {
        if line.is_empty() {
            continue;
        }
        if let Ok(mut rec) = serde_json::from_slice::<super::display::DisplayRecord>(line) {
            let before: Vec<String> = rec.images.iter().map(|i| i.data.clone()).collect();
            blobs.dehydrate_display_images(&mut rec.images);
            blobs.record_image_refs_from_display("session", sid, &rec.images);
            let rec_changed = rec
                .images
                .iter()
                .zip(before.iter())
                .any(|(img, prev)| img.data != *prev);
            if rec_changed {
                changed = true;
                if let Ok(encoded) = serde_json::to_vec(&rec) {
                    out.extend_from_slice(&encoded);
                    out.push(b'\n');
                    continue;
                }
            }
        }
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    (out, changed)
}

/// Idempotently backfill residual v2 legacy sidecars (`session-inputs/`, `session-partials/`,
/// sidecar files in `sessions/`, and the 4 root JSON files) into SQLite strictly when absent,
/// so upgrading an already-migrated v2 home never hides or loses pre-v3 files.
pub(crate) fn backfill_residual_v2_to_v3(home: &Path) -> io::Result<()> {
    if active_storage_engine_mode(home) != StorageEngineMode::Sqlite {
        return Ok(());
    }
    let data_dir = home.join("data");
    if !data_dir.join("catalog.db").exists() {
        return Ok(());
    }
    let engine = ShardedSqliteEngine::open_shared(&data_dir)?;
    if engine
        .kv_get("migration", "v3_residue_backfill_done")?
        .as_deref()
        == Some("true")
    {
        return Ok(());
    }
    let store = SqliteSessionStore::open_shared(&data_dir)?;

    // Root machine-state JSONs: only populate when `kv_state` does not yet have a value.
    for (rel, ns, key) in [
        ("sidebar-projects.json", "sidebar", "projects"),
        ("git-bindings.json", "git_binding", "bindings"),
        ("git-poll-state.json", "git_poll", "state"),
        ("mcp_trust.json", "mcp_trust", "trust"),
    ] {
        if engine.kv_get(ns, key)?.is_none() {
            if let Ok(text) = fs::read_to_string(home.join(rel)) {
                if !text.trim().is_empty() {
                    engine.kv_set(ns, key, &text)?;
                }
            }
        }
    }

    // Residual `session-inputs/` and `session-partials/`: insert-only-if-absent.
    for (dir_rel, suffix, doc_kind) in [
        ("session-inputs", ".jsonl", "inputs"),
        ("session-partials", ".partial.json", "partial"),
        ("session-partials", ".interrupted.json", "partial_archived"),
    ] {
        if let Ok(entries) = fs::read_dir(home.join(dir_rel)) {
            for entry in entries.flatten() {
                let fname = entry.file_name().to_string_lossy().to_string();
                let Some(sid) = fname.strip_suffix(suffix) else {
                    continue;
                };
                if validate_session_id(sid).is_err() {
                    continue;
                }
                if store.stat_session_doc(sid, doc_kind)?.is_some() {
                    continue;
                }
                if let Ok(bytes) = fs::read(entry.path()) {
                    if !bytes.is_empty() {
                        store.save_session_doc(sid, doc_kind, &bytes)?;
                    }
                }
            }
        }
    }

    // Residual sidecars inside `sessions/<bucket>/`: insert-only-if-absent for existing SQLite sessions.
    if let Ok(buckets) = fs::read_dir(home.join("sessions")) {
        for bucket in buckets.flatten() {
            let bpath = bucket.path();
            if !bpath.is_dir() {
                continue;
            }
            if let Ok(entries) = fs::read_dir(&bpath) {
                for entry in entries.flatten() {
                    let fname = entry.file_name().to_string_lossy().to_string();
                    let Some((sid, _)) = super::manager::strip_session_suffix(&fname) else {
                        continue;
                    };
                    if validate_session_id(sid).is_err() {
                        continue;
                    }
                    let Some((doc_sid, doc_kind)) =
                        super::sqlite_engine::doc_kind_for_session_path(&bpath, &entry.path())
                    else {
                        continue;
                    };
                    if doc_sid != sid || matches!(doc_kind, "meta" | "snapshot") {
                        continue;
                    }
                    if store.stat_session_meta(sid)?.is_none() {
                        continue;
                    }
                    if store.stat_session_doc(sid, doc_kind)?.is_some() {
                        continue;
                    }
                    if let Ok(bytes) = fs::read(entry.path()) {
                        if !bytes.is_empty() {
                            if doc_kind == "display_log" {
                                let blobs = GlobalBlobStore::open_shared(data_dir.join("blobs"))?;
                                let (stored, _) =
                                    dehydrate_display_bytes_for_migration(&blobs, sid, &bytes);
                                store.save_session_doc(sid, doc_kind, &stored)?;
                                let _ = store.index_display_jsonl_into_timeline(sid, &stored, true);
                                continue;
                            }
                            store.save_session_doc(sid, doc_kind, &bytes)?;
                        }
                    }
                }
            }
        }
    }

    engine.kv_set("migration", "v3_residue_backfill_done", "true")?;
    Ok(())
}

fn import_display_rows(
    store: &SqliteSessionStore,
    mgr: &SessionManager,
    sid: &str,
) -> io::Result<()> {
    use super::repo::TimelineReader as _;
    let Ok(Some((_meta, records))) = mgr.read_display_all(sid) else {
        return Ok(());
    };
    for (idx, rec) in records.into_iter().enumerate() {
        // Namespace `DisplayRecord.id` by `session_id` to match live timeline indexing and
        // avoid shard-wide UNIQUE collisions across forked sessions.
        let item_id = match rec.id {
            Some(raw_id) => format!("{sid}:{raw_id}"),
            None => format!("{sid}-d-{}-{}", rec.turn_id, rec.index.max(idx as u32)),
        };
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
        let mut parts = Vec::new();
        for (pi, img) in rec.images.into_iter().enumerate() {
            if !img.missing && !img.data.is_empty() {
                let (image_base64, blob_sha256) =
                    if let Some(sha) = img.data.strip_prefix(IMAGE_BLOB_REF_PREFIX) {
                        (None, Some(sha.to_string()))
                    } else {
                        (Some(img.data), None)
                    };
                parts.push(NewTimelinePart {
                    part_id: format!("{item_id}-img-{pi}"),
                    part_kind: "image".into(),
                    call_id: None,
                    event_id: None,
                    image_media_type: Some(img.media_type),
                    image_base64,
                    blob_sha256,
                    payload_json: None,
                });
            }
        }
        let tool_args = (!rec.tool_calls.is_empty()).then(|| {
            rec.tool_calls
                .iter()
                .map(|tc| tc.arguments.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        });
        let tool_name = (!rec.tool_calls.is_empty()).then(|| {
            rec.tool_calls
                .iter()
                .map(|tc| tc.name.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        });
        let tool_output_idx = (rec.role == "tool" && !rec.content.is_empty())
            .then(|| rec.content.chars().take(1024).collect::<String>());
        let _ = store.append_timeline_item(&NewTimelineItem {
            id: item_id,
            session_id: sid.to_string(),
            expected_generation: 1,
            turn_id: rec.turn_id,
            role: rec.role,
            item_kind: "message".into(),
            audience: "both".into(),
            synthetic: rec.synthetic,
            is_root_turn: !rec.synthetic && !rec.is_steer,
            client_input_id: None,
            content_text: rec.content,
            reasoning_text: rec.reasoning,
            tool_name,
            tool_args_idx: tool_args,
            tool_output_idx,
            stop_reason: None,
            is_error: rec.is_error,
            elapsed_ms: rec.elapsed_ms,
            notice_kind,
            severity,
            created_at_ms: rec.created_at.unwrap_or(0),
            parts,
        });
    }
    Ok(())
}

fn export_sqlite_sessions_into_staging(data_dir: &Path, staging: &Path) -> io::Result<()> {
    let store = SqliteSessionStore::open_shared(data_dir)?;
    let sessions_staging = staging.join("sessions");

    // Remove sessions explicitly deleted while running on SQLite so they never resurrect.
    let deleted_ids: std::collections::HashSet<String> =
        store.list_deleted_session_ids()?.into_iter().collect();
    if !deleted_ids.is_empty() {
        if sessions_staging.is_dir() {
            if let Ok(buckets) = fs::read_dir(&sessions_staging) {
                for bucket in buckets.flatten() {
                    let bpath = bucket.path();
                    if !bpath.is_dir() {
                        continue;
                    }
                    if let Ok(entries) = fs::read_dir(&bpath) {
                        for entry in entries.flatten() {
                            let fname = entry.file_name().to_string_lossy().to_string();
                            if let Some((sid, _spec)) = super::manager::strip_session_suffix(&fname)
                            {
                                if deleted_ids.contains(sid) {
                                    let _ = fs::remove_file(entry.path());
                                }
                            }
                        }
                    }
                }
            }
        }
        for (dir_rel, suffixes) in [
            ("session-inputs", &[".jsonl"][..]),
            (
                "session-partials",
                &[".partial.json", ".interrupted.json"][..],
            ),
        ] {
            let dir = staging.join(dir_rel);
            if let Ok(entries) = fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let fname = entry.file_name().to_string_lossy().to_string();
                    for suffix in suffixes {
                        if let Some(sid) = fname.strip_suffix(suffix) {
                            if deleted_ids.contains(sid) {
                                let _ = fs::remove_file(entry.path());
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    // Export every active SQLite session losslessly over the extracted archive baseline,
    // re-hydrating `blob:<sha256>` refs so even a binary downgrade to v7.7.0 remains readable.
    let blobs = GlobalBlobStore::open_shared(data_dir.join("blobs"))?;
    let mut exported_sids = std::collections::HashSet::new();
    for (bucket, meta_json) in store.list_all_catalog_metas()? {
        let Ok(meta) = serde_json::from_str::<SessionMeta>(&meta_json) else {
            continue;
        };
        if validate_session_id(&meta.id).is_err() || bucket.is_empty() {
            continue;
        }
        let sid = meta.id.as_str();
        exported_sids.insert(sid.to_string());
        let bucket_dir = sessions_staging.join(&bucket);
        fs::create_dir_all(&bucket_dir)?;
        write_atomic(
            &bucket_dir.join(format!("{sid}.meta")),
            meta_json.as_bytes(),
        )?;
        match store.load_context_snapshot(sid)? {
            Some(snap) => {
                if let Ok(snap_bytes) = serde_json::to_vec(&snap) {
                    write_atomic(&bucket_dir.join(format!("{sid}.snapshot")), &snap_bytes)?;
                }
            }
            None => remove_if_exists(&bucket_dir.join(format!("{sid}.snapshot")))?,
        }
        let mut display_log_hydrated = false;
        for (doc_kind, suffix) in [
            ("presentation", ".ui.json"),
            ("transcript", ".jsonl"),
            ("display_meta", ".display.meta.json"),
            ("display_log", ".display.jsonl"),
            ("display_index", ".display.idx.jsonl"),
            ("images", ".images.json"),
            ("request", ".request.json"),
            ("rewind", ".rewind.json"),
            ("rewind_txn", ".rewind.txn.json"),
            ("todo", ".todo"),
            ("tasks", ".tasks.json"),
            ("precompact", ".precompact.json"),
            ("snapshot_inflight", ".snapshot.inflight"),
            ("pending_permission", ".pending_permission.json"),
        ] {
            let dst = bucket_dir.join(format!("{sid}{suffix}"));
            if doc_kind == "display_index" && display_log_hydrated {
                remove_if_exists(&dst)?;
                continue;
            }
            match store.load_session_doc(sid, doc_kind)? {
                Some(bytes) => {
                    let out = match doc_kind {
                        "display_log" => {
                            let hydrated = hydrate_display_bytes_for_export(&blobs, &bytes);
                            if hydrated != bytes {
                                display_log_hydrated = true;
                            }
                            hydrated
                        }
                        "images" => hydrate_images_sidecar_bytes_for_export(&blobs, &bytes),
                        "snapshot_inflight" => {
                            hydrate_inflight_snapshot_bytes_for_export(&blobs, &bytes)
                        }
                        _ => bytes,
                    };
                    write_atomic(&dst, &out)?;
                }
                None => remove_if_exists(&dst)?,
            }
        }
        for (doc_kind, dir_rel, suffix) in [
            ("inputs", "session-inputs", ".jsonl"),
            ("partial", "session-partials", ".partial.json"),
            ("partial_archived", "session-partials", ".interrupted.json"),
        ] {
            let dst = staging.join(dir_rel).join(format!("{sid}{suffix}"));
            match store.load_session_doc(sid, doc_kind)? {
                Some(bytes) => {
                    if let Some(parent) = dst.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    let out = if doc_kind == "inputs" {
                        hydrate_inputs_bytes_for_export(&blobs, &bytes)
                    } else {
                        bytes
                    };
                    write_atomic(&dst, &out)?;
                }
                None => remove_if_exists(&dst)?,
            }
        }
    }
    // Also export orphan `inputs`/`partial`/`partial_archived` docs for unsaved draft sessions.
    for (doc_kind, dir_rel, suffix) in [
        ("inputs", "session-inputs", ".jsonl"),
        ("partial", "session-partials", ".partial.json"),
        ("partial_archived", "session-partials", ".interrupted.json"),
    ] {
        for sid in store.list_doc_session_ids(doc_kind)? {
            if exported_sids.contains(&sid)
                || deleted_ids.contains(&sid)
                || validate_session_id(&sid).is_err()
            {
                continue;
            }
            if let Some(bytes) = store.load_session_doc(&sid, doc_kind)? {
                let dst = staging.join(dir_rel).join(format!("{sid}{suffix}"));
                if let Some(parent) = dst.parent() {
                    fs::create_dir_all(parent)?;
                }
                let out = if doc_kind == "inputs" {
                    hydrate_inputs_bytes_for_export(&blobs, &bytes)
                } else {
                    bytes
                };
                write_atomic(&dst, &out)?;
            }
        }
    }
    Ok(())
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Restore the latest `.tar.zst` archive (if present) and losslessly overlay every active
/// SQLite session via `data/.rollback-staging/` so post-migration conversations are preserved.
pub fn execute_rollback_to_legacy(home: &Path) -> io::Result<()> {
    let data_dir = home.join("data");
    let has_catalog = data_dir.join("catalog.db").exists();
    let archive_info = latest_archive_info(home);
    if archive_info.is_none() && !has_catalog {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no legacy archive or SQLite catalog found for rollback",
        ));
    }
    let staging = data_dir.join(".rollback-staging");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)?;

    if let Some((ref archive_name, _)) = archive_info {
        let archive_path = data_dir.join("archive").join(archive_name);
        set_progress("rollback", 30, "Extracting legacy archive", true, None);
        extract_tar_zst_archive(&archive_path, &staging)?;
    }

    if has_catalog {
        set_progress(
            "rollback",
            60,
            "Exporting active SQLite sessions",
            true,
            None,
        );
        export_sqlite_sessions_into_staging(&data_dir, &staging)?;
        let engine = ShardedSqliteEngine::open_shared(&data_dir)?;
        for (rel, ns, key) in [
            ("sidebar-projects.json", "sidebar", "projects"),
            ("git-bindings.json", "git_binding", "bindings"),
            ("git-poll-state.json", "git_poll", "state"),
            ("mcp_trust.json", "mcp_trust", "trust"),
        ] {
            if let Some(text) = engine.kv_get(ns, key)? {
                write_atomic(&staging.join(rel), text.as_bytes())?;
            }
        }
    }

    set_progress("rollback", 80, "Stopping SQLite handles", true, None);
    ShardedSqliteEngine::shutdown_shared(&data_dir);

    // Track every rename so any failure before `new_session_done(done: false)` unwinds cleanly.
    struct RenameUndoGuard {
        moves: Vec<(PathBuf, PathBuf)>,
        committed: bool,
    }
    impl RenameUndoGuard {
        fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
            fs::rename(from, to)?;
            self.moves.push((from.to_path_buf(), to.to_path_buf()));
            Ok(())
        }
    }
    impl Drop for RenameUndoGuard {
        fn drop(&mut self) {
            if !self.committed {
                for (orig, relocated) in self.moves.drain(..).rev() {
                    let _ = fs::rename(relocated, orig);
                }
            }
        }
    }

    // Create backup directory and relocate `catalog.db*` BEFORE `shards/` so concurrent readers
    // stop resolving SQLite mode immediately and cannot recreate empty shards mid-rollback.
    let backup_dir = data_dir.join(format!("rollback-backup-{}", now_ms().max(0)));
    fs::create_dir_all(&backup_dir)?;
    let mut undo = RenameUndoGuard {
        moves: Vec::new(),
        committed: false,
    };
    for suffix in ["", "-wal", "-shm"] {
        let cat = data_dir.join(format!("catalog.db{suffix}"));
        if cat.exists() {
            let dst = backup_dir.join(format!("catalog.db{suffix}"));
            undo.rename(&cat, &dst)?;
        }
    }
    let shards = data_dir.join("shards");
    if shards.exists() {
        let dst = backup_dir.join("shards");
        undo.rename(&shards, &dst)?;
    }

    // Move restored root machine-state JSON files back into `home`.
    for rel in [
        "sidebar-projects.json",
        "git-bindings.json",
        "git-poll-state.json",
        "mcp_trust.json",
    ] {
        let src = staging.join(rel);
        if src.is_file() {
            let dst = home.join(rel);
            if dst.exists() {
                let saved = backup_dir.join(format!("pre-rollback-{rel}"));
                undo.rename(&dst, &saved)?;
            }
            undo.rename(&src, &dst)?;
        }
    }

    // Move restored legacy directories back into `home`, preserving any pre-existing residue
    // inside `backup_dir/pre-rollback/` instead of deleting it unconditionally.
    for rel in ARCHIVE_DIRS {
        let src = staging.join(rel);
        if src.exists() {
            let dst = home.join(rel);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            if dst.exists() {
                let saved = backup_dir.join("pre-rollback").join(rel);
                if let Some(parent) = saved.parent() {
                    fs::create_dir_all(parent)?;
                }
                undo.rename(&dst, &saved)?;
            }
            undo.rename(&src, &dst)?;
        }
    }

    write_done_marker(
        home,
        &NewSessionDoneMarker {
            done: false,
            migrated_at_ms: now_ms().max(0) as u64,
            source_sessions: 0,
            shard_count: DEFAULT_SHARD_COUNT,
            archive_file: archive_info.map(|(name, _)| name),
        },
    )?;
    undo.committed = true;
    drop(undo);
    let _ = fs::remove_dir_all(&staging);
    set_migration_dismissed(home, true)?;
    reset_legacy_scan_state(home);
    mark_reset_client_cache();
    set_progress("idle", 100, "Rollback complete", false, None);
    Ok(())
}

// --- Minimal standards-compliant POSIX ustar + GNU LongLink `.tar.zst` archiver ---

fn write_octal(field: &mut [u8], value: u64) {
    let width = field.len() - 1;
    let formatted = format!("{value:0width$o}");
    let bytes = formatted.as_bytes();
    let copy_len = bytes.len().min(width);
    field[..copy_len].copy_from_slice(&bytes[bytes.len() - copy_len..]);
    field[width] = 0;
}

fn build_tar_header(name: &str, size: u64, typeflag: u8) -> [u8; 512] {
    let mut hdr = [0u8; 512];
    let nb = name.as_bytes();
    let copy = nb.len().min(100);
    hdr[..copy].copy_from_slice(&nb[..copy]);
    write_octal(&mut hdr[100..108], 0o644);
    write_octal(&mut hdr[108..116], 0);
    write_octal(&mut hdr[116..124], 0);
    write_octal(&mut hdr[124..136], size);
    write_octal(&mut hdr[136..148], 0);
    hdr[148..156].fill(b' ');
    hdr[156] = typeflag;
    hdr[257..263].copy_from_slice(b"ustar\0");
    hdr[263..265].copy_from_slice(b"00");
    let checksum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
    let chk_str = format!("{checksum:06o}\0 ");
    hdr[148..156].copy_from_slice(chk_str.as_bytes());
    hdr
}

fn write_tar_entry(out: &mut impl Write, rel_path: &str, data: &[u8]) -> io::Result<()> {
    let normalized = rel_path.replace('\\', "/");
    if normalized.len() > 100 {
        let mut long_bytes = normalized.as_bytes().to_vec();
        long_bytes.push(0);
        let long_hdr = build_tar_header("././@LongLink", long_bytes.len() as u64, b'L');
        out.write_all(&long_hdr)?;
        out.write_all(&long_bytes)?;
        let pad = (512 - (long_bytes.len() % 512)) % 512;
        if pad > 0 {
            out.write_all(&vec![0u8; pad])?;
        }
    }
    let hdr = build_tar_header(&normalized, data.len() as u64, b'0');
    out.write_all(&hdr)?;
    out.write_all(data)?;
    let pad = (512 - (data.len() % 512)) % 512;
    if pad > 0 {
        out.write_all(&vec![0u8; pad])?;
    }
    Ok(())
}

fn dir_bytes_recursive(dir: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                total = total.saturating_add(dir_bytes_recursive(&entry.path()));
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

fn total_dir_bytes(home: &Path, rel_dirs: &[&str]) -> u64 {
    rel_dirs
        .iter()
        .map(|rel| home.join(rel))
        .filter(|dir| dir.is_dir())
        .map(|dir| dir_bytes_recursive(&dir))
        .fold(0u64, u64::saturating_add)
}

fn append_dir_to_tar(
    out: &mut impl Write,
    home: &Path,
    dir: &Path,
    count: &mut u64,
    bytes_written: &mut u64,
    total_bytes: u64,
    on_bytes: &mut impl FnMut(u64, u64),
) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = entry.metadata()?;
        if meta.is_dir() {
            append_dir_to_tar(
                out,
                home,
                &path,
                count,
                bytes_written,
                total_bytes,
                on_bytes,
            )?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(home)
                .map_err(io::Error::other)?
                .to_string_lossy()
                .to_string();
            let bytes = fs::read(&path)?;
            write_tar_entry(out, &rel, &bytes)?;
            *count = count.saturating_add(1);
            *bytes_written = bytes_written.saturating_add(bytes.len() as u64);
            on_bytes(*bytes_written, total_bytes);
        }
    }
    Ok(())
}

pub fn create_tar_zst_archive(home: &Path, rel_dirs: &[&str], dest: &Path) -> io::Result<bool> {
    create_tar_zst_archive_with_progress(home, rel_dirs, dest, |_, _| {})
}

pub fn create_tar_zst_archive_with_progress(
    home: &Path,
    rel_dirs: &[&str],
    dest: &Path,
    mut on_bytes: impl FnMut(u64, u64),
) -> io::Result<bool> {
    let total_bytes = total_dir_bytes(home, rel_dirs);
    let tmp = dest.with_extension("tar.zst.tmp");
    let file = File::create(&tmp)?;
    let mut encoder = zstd::stream::Encoder::new(file, 3).map_err(io::Error::other)?;
    let mut count = 0u64;
    let mut bytes_written = 0u64;
    for rel in rel_dirs {
        let dir = home.join(rel);
        if dir.is_dir() {
            append_dir_to_tar(
                &mut encoder,
                home,
                &dir,
                &mut count,
                &mut bytes_written,
                total_bytes,
                &mut on_bytes,
            )?;
        }
    }
    if count == 0 {
        let _ = encoder.finish();
        let _ = fs::remove_file(&tmp);
        return Ok(false);
    }
    on_bytes(total_bytes, total_bytes);
    // Two 512-byte zero blocks mark end-of-archive.
    encoder.write_all(&[0u8; 1024])?;
    let inner = encoder.finish().map_err(io::Error::other)?;
    inner.sync_all()?;
    drop(inner);
    #[cfg(windows)]
    if fs::rename(&tmp, dest).is_err() {
        let _ = fs::remove_file(dest);
        fs::rename(&tmp, dest)?;
    }
    #[cfg(not(windows))]
    fs::rename(&tmp, dest)?;
    Ok(true)
}

fn parse_octal(field: &[u8]) -> u64 {
    let trimmed = std::str::from_utf8(field)
        .unwrap_or("")
        .trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
    u64::from_str_radix(trimmed, 8).unwrap_or(0)
}

fn is_safe_archive_rel(raw: &str) -> bool {
    let p = Path::new(raw);
    !p.is_absolute()
        && p.components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

pub fn extract_tar_zst_archive(archive: &Path, dest: &Path) -> io::Result<()> {
    let file = File::open(archive)?;
    let mut decoder = zstd::stream::Decoder::new(file).map_err(io::Error::other)?;
    let mut hdr = [0u8; 512];
    let mut pending_long_name: Option<String> = None;

    loop {
        match decoder.read_exact(&mut hdr) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        let size = parse_octal(&hdr[124..136]) as usize;
        let typeflag = hdr[156];
        let mut data = vec![0u8; size];
        if size > 0 {
            decoder.read_exact(&mut data)?;
        }
        let pad = (512 - (size % 512)) % 512;
        if pad > 0 {
            let mut skip = [0u8; 512];
            decoder.read_exact(&mut skip[..pad])?;
        }
        if typeflag == b'L' {
            let s = String::from_utf8_lossy(&data)
                .trim_end_matches('\0')
                .to_string();
            pending_long_name = Some(s);
            continue;
        }
        let raw_name = pending_long_name.take().unwrap_or_else(|| {
            let end = hdr[..100].iter().position(|&b| b == 0).unwrap_or(100);
            String::from_utf8_lossy(&hdr[..end]).to_string()
        });
        if typeflag != b'0' && typeflag != 0 {
            continue;
        }
        if !is_safe_archive_rel(&raw_name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsafe archive path: {raw_name}"),
            ));
        }
        let out_path = dest.join(raw_name);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(out_path, data)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    #[test]
    fn migration_archive_and_rollback_roundtrip_preserves_configs() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let bucket = home.join("sessions").join("proj-m");
        fs::create_dir_all(&bucket).unwrap();
        fs::create_dir_all(home.join("schedules")).unwrap();
        fs::write(home.join("desktop-settings.json"), b"{\"theme\":\"dark\"}").unwrap();
        fs::write(home.join("schedules/job.json"), b"{}").unwrap();

        let sid = "33333333-3333-3333-3333-333333333333";
        let sid_del = "44444444-4444-4444-4444-444444444444";
        let sid_new = "55555555-5555-5555-5555-555555555555";
        let mgr = SessionManager::with_root(&bucket);
        let lease = mgr.acquire_lease(sid).unwrap();
        let mut meta = SessionMeta::new(sid, "/repo", 100);
        meta.name = "Live SQLite Session".into();
        meta.user_renamed = true;
        meta.preferred_model = Some("gpt-5".into());
        mgr.write_meta(&meta).unwrap();
        let pres = super::super::presentation::PresentationFile::default();
        mgr.write_presentation(sid, &pres).unwrap();
        let png_b64 =
            base64::engine::general_purpose::STANDARD.encode([0x89, 0x50, 0x4E, 0x47, 1, 2]);
        let mut msg = jeikcode_kernel::message::Message::user("hello");
        msg.images.push(jeikcode_kernel::message::ImageContent::new(
            "image/png",
            &png_b64,
        ));
        mgr.save_snapshot(
            sid,
            &jeikcode_kernel::message::SessionSnapshot::new(vec![msg]),
        )
        .unwrap();
        drop(lease);

        let lease_del = mgr.acquire_lease(sid_del).unwrap();
        let meta_del = SessionMeta::new(sid_del, "/repo", 90);
        mgr.write_meta(&meta_del).unwrap();
        drop(lease_del);

        let marker = execute_legacy_to_sqlite_migration(home).unwrap();
        assert!(marker.done);
        assert_eq!(marker.source_sessions, 2);
        assert_eq!(marker.shard_count, recommended_shard_count());
        assert!(marker.archive_file.is_some());
        assert!(!home.join("sessions").exists());
        assert!(home.join("desktop-settings.json").exists());
        assert!(home.join("schedules/job.json").exists());
        assert_eq!(active_storage_engine_mode(home), StorageEngineMode::Sqlite);

        // Live SessionManager read/write/rename/delete/FTS/catalog operations work on SQLite
        // without recreating `sessions/`.
        let scan = SessionManager::scan_catalog(&home.join("sessions"));
        assert_eq!(scan.entries.len(), 2);
        let live_mgr = SessionManager::with_root(&bucket);
        assert_eq!(live_mgr.list().len(), 2);
        assert_eq!(live_mgr.read_meta(sid).unwrap().name, "Live SQLite Session");
        let loaded_snap = live_mgr.load_snapshot(sid).unwrap();
        assert_eq!(loaded_snap.messages[0].images[0].data, png_b64);
        assert!(live_mgr.read_presentation(sid).is_ok());
        live_mgr.rename(sid, "Renamed In SQLite").unwrap();
        assert_eq!(live_mgr.read_meta(sid).unwrap().name, "Renamed In SQLite");

        let del_lease = live_mgr.acquire_lease(sid_del).unwrap();
        live_mgr.delete(&del_lease).unwrap();
        drop(del_lease);
        assert_eq!(live_mgr.list().len(), 1);

        // Create a brand-new session while running on SQLite and verify live FTS5 indexing.
        let new_lease = live_mgr.acquire_lease(sid_new).unwrap();
        let mut meta_new = SessionMeta::new(sid_new, "/repo", 200);
        meta_new.name = "Created On SQLite".into();
        live_mgr.write_meta(&meta_new).unwrap();
        live_mgr.write_presentation(sid_new, &pres).unwrap();
        let mut msg_new = jeikcode_kernel::message::Message::user("new msg");
        msg_new
            .images
            .push(jeikcode_kernel::message::ImageContent::new(
                "image/png",
                &png_b64,
            ));
        live_mgr
            .save_snapshot(
                sid_new,
                &jeikcode_kernel::message::SessionSnapshot::new(vec![msg_new]),
            )
            .unwrap();
        let rec = super::super::display::DisplayRecord {
            id: Some("live-m1".into()),
            session_id: sid_new.into(),
            turn_id: 1,
            role: "user".into(),
            content: "hello sqlite_live_needle_987".into(),
            created_at: Some(200),
            ..super::super::display::DisplayRecord::default()
        };
        let mut rec_bytes = serde_json::to_vec(&rec).unwrap();
        rec_bytes.push(b'\n');
        live_mgr
            .write_bytes_atomic(
                &live_mgr.display_path(sid_new).unwrap(),
                &rec_bytes,
                "display log",
                1024 * 1024,
            )
            .unwrap();
        drop(new_lease);

        let store = SqliteSessionStore::open_shared(&home.join("data")).unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let hits = store
            .search_timeline_parallel("sqlite_live_needle_987", 10, &cancel)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].session_id, sid_new);
        // Simulate a migrated session missing `presentation` doc: read/resume must not NotFound.
        store.delete_session_doc(sid_new, "presentation").unwrap();
        assert!(live_mgr.read_presentation(sid_new).is_ok());
        live_mgr.write_presentation(sid_new, &pres).unwrap();
        drop(store);

        // Regression for the `f2298bec` split-brain bug: fresh session created via
        // `commit_native_import` followed by `commit_native_runtime_mutation` must stay strictly
        // inside SQLite with zero files written to `sessions/` and zero OwnershipConflict errors.
        let sid_imp = "66666666-6666-6666-6666-666666666666";
        let imp_lease = live_mgr.acquire_lease(sid_imp).unwrap();
        let mut imp_meta = SessionMeta::new(sid_imp, "/repo", 300);
        imp_meta.owner = super::super::manager::StorageOwner::Native;
        imp_meta.name = "Imported Fresh On SQLite".into();
        let imp_snap = jeikcode_kernel::message::SessionSnapshot::new(vec![
            jeikcode_kernel::message::Message::user("first turn"),
        ]);
        live_mgr
            .commit_native_import(&imp_lease, Some(&imp_snap), Some(&pres), &imp_meta)
            .unwrap();
        let imp_snap_2 = jeikcode_kernel::message::SessionSnapshot::new(vec![
            jeikcode_kernel::message::Message::user("first turn"),
            jeikcode_kernel::message::Message::assistant("reply", Vec::new()),
        ]);
        live_mgr
            .commit_native_runtime_mutation(&imp_lease, &imp_snap_2, |_cur, m, _p| {
                m.turn_count = 1;
                m.message_count = 2;
                Ok(())
            })
            .unwrap();
        assert_eq!(live_mgr.read_meta(sid_imp).unwrap().turn_count, 1);
        assert_eq!(live_mgr.load_snapshot(sid_imp).unwrap().messages.len(), 2);
        drop(imp_lease);
        assert!(!home.join("sessions").exists());

        // Long filename (>100 chars) round-trips cleanly via GNU LongLink header.
        let long_rel = format!("eval/{}.json", "a".repeat(120));
        let long_path = home.join(&long_rel);
        fs::create_dir_all(long_path.parent().unwrap()).unwrap();
        fs::write(&long_path, b"long-payload").unwrap();
        let tar_path = home.join("long.tar.zst");
        assert!(create_tar_zst_archive(home, &["eval"], &tar_path).unwrap());
        let unpack = home.join("unpack");
        fs::create_dir_all(&unpack).unwrap();
        extract_tar_zst_archive(&tar_path, &unpack).unwrap();
        assert_eq!(fs::read(unpack.join(&long_rel)).unwrap(), b"long-payload");

        execute_rollback_to_legacy(home).unwrap();
        assert_eq!(active_storage_engine_mode(home), StorageEngineMode::Legacy);
        let legacy_mgr = SessionManager::with_root(&bucket);
        // Renamed pre-migration session retains its SQLite rename.
        assert_eq!(legacy_mgr.read_meta(sid).unwrap().name, "Renamed In SQLite");
        // Brand-new SQLite session is losslessly exported back into legacy files.
        assert_eq!(
            legacy_mgr.read_meta(sid_new).unwrap().name,
            "Created On SQLite"
        );
        assert_eq!(
            legacy_mgr.load_snapshot(sid_new).unwrap().messages[0].images[0].data,
            png_b64
        );
        assert!(bucket.join(format!("{sid_new}.display.jsonl")).exists());
        assert!(legacy_mgr.read_presentation(sid_new).is_ok());
        // Session deleted while on SQLite does not resurrect on rollback.
        assert!(!bucket.join(format!("{sid_del}.meta")).exists());
        assert!(read_pref(home).dismissed);
        assert!(home.join("desktop-settings.json").exists());
        assert!(home.join("schedules/job.json").exists());
    }

    #[test]
    fn migration_busy_marker_guard_and_startup_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let marker = migration_busy_marker_path(home);
        assert!(!marker.exists());
        {
            let _guard = MigrationBusyMarkerGuard::acquire(home);
            assert!(marker.exists());
            let pid_text = fs::read_to_string(&marker).unwrap();
            assert_eq!(pid_text.trim(), std::process::id().to_string());
        }
        assert!(!marker.exists());

        // Simulate a crashed daemon leaving a stale marker and staging dir behind.
        fs::create_dir_all(home.join("data/.migrate-staging")).unwrap();
        fs::write(&marker, b"999999").unwrap();
        cleanup_interrupted_staging(home);
        assert!(!marker.exists());
        assert!(!home.join("data/.migrate-staging").exists());
    }
}
