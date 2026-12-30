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

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rayon::prelude::*;
use rusqlite::{params, TransactionBehavior};
use serde::{Deserialize, Serialize};

use super::blob_store::{compress_zstd_bytes, BlobKind, GlobalBlobStore, IMAGE_BLOB_REF_PREFIX};
use super::manager::{validate_session_id, SessionManager, SessionMeta};
use super::now_ms;
use super::sqlite_engine::{
    active_storage_engine_mode, finalize_staging_catalog_conn, finalize_staging_shard_conn,
    normalize_catalog_working_dir, open_staging_catalog_conn, open_staging_shard_conn,
    parse_requested_shard_count, recommended_shard_count, shard_index_for,
    staging_cache_kib_per_shard, ShardedSqliteEngine, StorageEngineMode, SyncDurability,
    DEFAULT_SHARD_COUNT,
};
use super::sqlite_repo::{
    truncate_utf8, SqliteSessionStore, SqliteSessionSummary, MAX_FTS_TOOL_OUTPUT_BYTES,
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

type ProgressHook = std::sync::Arc<dyn Fn(&StorageMigrationProgress) + Send + Sync>;

fn progress_hook_cell() -> &'static Mutex<Option<ProgressHook>> {
    static HOOK: OnceLock<Mutex<Option<ProgressHook>>> = OnceLock::new();
    HOOK.get_or_init(|| Mutex::new(None))
}

/// Register (or clear) a live progress callback fired outside the progress mutex.
/// Used by the one-shot `jeikcode __migrate_storage` child process to stream JSONL updates.
pub fn set_progress_hook(hook: Option<ProgressHook>) {
    if let Ok(mut guard) = progress_hook_cell().lock() {
        *guard = hook;
    }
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
    let snapshot = if let Ok(mut guard) = progress_cell().lock() {
        guard.phase = phase.to_string();
        guard.percent = rounded;
        guard.percent_exact = clamped;
        guard.current = current;
        guard.total = total;
        guard.message = message.to_string();
        guard.busy = busy;
        guard.error = error;
        Some(guard.clone())
    } else {
        None
    };
    if let Some(snap) = snapshot {
        let hook = progress_hook_cell().lock().ok().and_then(|g| g.clone());
        if let Some(cb) = hook {
            cb(&snap);
        }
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

const SESSION_SIDECAR_SUFFIXES: &[(&str, &str)] = &[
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
];

const EXTERNAL_SIDECAR_DIRS: &[(&str, &str, &str)] = &[
    ("session-inputs", ".jsonl", "inputs"),
    ("session-partials", ".partial.json", "partial"),
    ("session-partials", ".interrupted.json", "partial_archived"),
];

const MIGRATION_MIB: u64 = 1024 * 1024;
const MIGRATION_GIB: u64 = 1024 * MIGRATION_MIB;
const SHARD_TX_MAX_SESSIONS: usize = 32;
const SHARD_TX_MAX_TIMELINE_ROWS: usize = 2_000;

struct ByteBudget {
    limit: usize,
    state: Mutex<(usize, bool)>,
    cv: Condvar,
}

impl ByteBudget {
    fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(MIGRATION_MIB as usize),
            state: Mutex::new((0, false)),
            cv: Condvar::new(),
        }
    }

    fn acquire(&self, bytes: usize) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while guard.0 > 0 && guard.0.saturating_add(bytes) > self.limit && !guard.1 {
            guard = self.cv.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        if guard.1 {
            return false;
        }
        guard.0 = guard.0.saturating_add(bytes);
        true
    }

    fn release(&self, bytes: usize) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.0 = guard.0.saturating_sub(bytes);
        self.cv.notify_all();
    }

    fn abort(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.1 = true;
        self.cv.notify_all();
    }
}

struct PreparedDoc {
    doc_kind: &'static str,
    bytes: Vec<u8>,
}

struct PreparedPart {
    part_id: String,
    order: i64,
    part_kind: String,
    call_id: Option<String>,
    event_id: Option<String>,
    blob_sha256: Option<String>,
    payload_json: Option<String>,
}

struct PreparedTimelineRow {
    id: String,
    turn_id: u64,
    role: String,
    synthetic: bool,
    is_root_turn: bool,
    content_text: String,
    reasoning_text: Option<String>,
    tool_name: Option<String>,
    tool_args_idx: Option<String>,
    tool_output_idx: Option<String>,
    is_error: bool,
    elapsed_ms: Option<u64>,
    notice_kind: Option<String>,
    severity: Option<String>,
    created_at_ms: u64,
    parts: Vec<PreparedPart>,
}

struct CatalogRow {
    summary: SqliteSessionSummary,
    shard_idx: usize,
    protocol_key: Option<String>,
    parent_call_id: Option<String>,
    preferred_model: Option<String>,
    approval_mode: Option<String>,
}

struct PreparedSession {
    approx_bytes: usize,
    catalog: CatalogRow,
    meta_json: String,
    cache_epoch: i64,
    turn_counter: i64,
    request_counter: i64,
    snapshot_blob: Option<Vec<u8>>,
    docs: Vec<PreparedDoc>,
    timeline_rows: Vec<PreparedTimelineRow>,
}

enum ShardJob {
    Session(PreparedSession),
    SidecarDoc {
        sid: String,
        doc_kind: &'static str,
        bytes: Vec<u8>,
        approx_bytes: usize,
    },
}

fn migration_byte_budget_for(ram_bytes: u64) -> usize {
    (ram_bytes / 64).clamp(16 * MIGRATION_MIB, 128 * MIGRATION_MIB) as usize
}

fn migration_byte_budget() -> usize {
    let ram = crate::sys_mem::detect_effective_memory_bytes().unwrap_or(4 * MIGRATION_GIB);
    migration_byte_budget_for(ram)
}

fn migration_worker_threads_for(ram_bytes: u64, cores: usize) -> usize {
    let cap = if ram_bytes <= 2 * MIGRATION_GIB {
        2
    } else if ram_bytes <= 4 * MIGRATION_GIB {
        4
    } else {
        12
    };
    cores.clamp(2, cap)
}

fn migration_worker_threads() -> usize {
    let ram = crate::sys_mem::detect_effective_memory_bytes().unwrap_or(4 * MIGRATION_GIB);
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    migration_worker_threads_for(ram, cores)
}

fn archive_zstd_threads_for(ram_bytes: u64, cores: usize) -> u32 {
    let cap = if ram_bytes <= 2 * MIGRATION_GIB {
        1
    } else if ram_bytes <= 4 * MIGRATION_GIB {
        2
    } else {
        8
    };
    cores.clamp(1, cap) as u32
}

fn build_prepared_timeline_rows(
    blobs: &GlobalBlobStore,
    sid: &str,
    records: Vec<super::display::DisplayRecord>,
) -> io::Result<Vec<PreparedTimelineRow>> {
    let mut rows = Vec::with_capacity(records.len());
    for (idx, rec) in records.into_iter().enumerate() {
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
        let mut pinned_shas = Vec::new();
        for (pi, img) in rec.images.into_iter().enumerate() {
            if img.missing || img.data.is_empty() {
                continue;
            }
            let sha = if let Some(existing_sha) = img.data.strip_prefix(IMAGE_BLOB_REF_PREFIX) {
                pinned_shas.push(existing_sha.to_string());
                Some(existing_sha.to_string())
            } else {
                use base64::Engine as _;
                match base64::engine::general_purpose::STANDARD.decode(&img.data) {
                    Ok(raw) => {
                        let digest = blobs.put_typed_pinned(
                            &raw,
                            BlobKind::Image,
                            Some(&img.media_type),
                            true,
                        )?;
                        pinned_shas.push(digest.clone());
                        Some(digest)
                    }
                    Err(_) => continue,
                }
            };
            parts.push(PreparedPart {
                part_id: format!("{item_id}-img-{pi}"),
                order: pi as i64,
                part_kind: "image".into(),
                call_id: None,
                event_id: None,
                blob_sha256: sha,
                payload_json: None,
            });
        }
        if !pinned_shas.is_empty() {
            blobs.record_refs("session", sid, &pinned_shas);
        }
        let tool_args_idx = (!rec.tool_calls.is_empty()).then(|| {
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
        let tool_output_idx = (rec.role == "tool" && !rec.content.is_empty()).then(|| {
            let preview: String = rec.content.chars().take(1024).collect();
            truncate_utf8(&preview, MAX_FTS_TOOL_OUTPUT_BYTES)
        });
        rows.push(PreparedTimelineRow {
            id: item_id,
            turn_id: rec.turn_id,
            role: rec.role,
            synthetic: rec.synthetic,
            is_root_turn: !rec.synthetic && !rec.is_steer,
            content_text: rec.content,
            reasoning_text: rec.reasoning,
            tool_name,
            tool_args_idx,
            tool_output_idx,
            is_error: rec.is_error,
            elapsed_ms: rec.elapsed_ms,
            notice_kind,
            severity,
            created_at_ms: rec.created_at.unwrap_or(0),
            parts,
        });
    }
    Ok(rows)
}

fn prepare_session_for_migration(
    home: &Path,
    blobs: &GlobalBlobStore,
    shard_count: usize,
    bucket_name: &str,
    bpath: &Path,
    sid: &str,
) -> io::Result<Option<PreparedSession>> {
    let mgr = SessionManager::with_root(bpath);
    let Ok(meta): Result<SessionMeta, _> = mgr.read_meta(sid) else {
        return Ok(None);
    };
    let created = meta.created_at.max(0) as u64;
    let updated = meta.updated_at.max(0) as u64;
    let shard_idx = shard_index_for(sid, shard_count);
    let summary = SqliteSessionSummary {
        id: sid.to_string(),
        shard_id: shard_idx,
        project_bucket: bucket_name.to_string(),
        working_dir: normalize_catalog_working_dir(&meta.working_dir),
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
    let mut approx_bytes = meta_json.len().saturating_add(512);

    let (cache_epoch, turn_counter, request_counter, snapshot_blob) = match mgr.load_snapshot(sid) {
        Ok(snap) => {
            let dehydrated = blobs.dehydrate_messages_images(&snap.messages);
            blobs.record_image_refs_from_messages("session", sid, dehydrated.as_ref());
            let payload_json = if matches!(dehydrated, std::borrow::Cow::Owned(_)) {
                let mut cloned = snap.clone();
                cloned.messages = dehydrated.into_owned();
                serde_json::to_vec(&cloned).map_err(io::Error::other)?
            } else {
                serde_json::to_vec(&snap).map_err(io::Error::other)?
            };
            let blob = compress_zstd_bytes(&payload_json);
            approx_bytes = approx_bytes.saturating_add(blob.len());
            (
                snap.cache_epoch as i64,
                snap.turn_counter as i64,
                snap.request_counter as i64,
                Some(blob),
            )
        }
        Err(_) => (0, 0, 0, None),
    };

    let mut docs = Vec::with_capacity(6);
    let mut wrote_presentation = false;
    for &(suffix, doc_kind) in SESSION_SIDECAR_SUFFIXES {
        let sidecar = bpath.join(format!("{sid}{suffix}"));
        match fs::read(&sidecar) {
            Ok(bytes) => {
                approx_bytes = approx_bytes.saturating_add(bytes.len());
                docs.push(PreparedDoc {
                    doc_kind,
                    bytes: compress_zstd_bytes(&bytes),
                });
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
        approx_bytes = approx_bytes.saturating_add(empty_pres.len());
        docs.push(PreparedDoc {
            doc_kind: "presentation",
            bytes: compress_zstd_bytes(&empty_pres),
        });
    }

    let mut timeline_rows = Vec::new();
    let display_path = bpath.join(format!("{sid}.display.jsonl"));
    match fs::read(&display_path) {
        Ok(raw_display) => {
            let display_meta = mgr.read_complete_display_meta(sid).ok().flatten();
            let (stored_display, changed, parsed_records) =
                SessionManager::dehydrate_and_parse_display_bytes(
                    blobs,
                    sid,
                    display_meta.as_ref(),
                    &raw_display,
                );
            approx_bytes = approx_bytes.saturating_add(stored_display.len());
            docs.push(PreparedDoc {
                doc_kind: "display_log",
                bytes: compress_zstd_bytes(&stored_display),
            });
            if !changed {
                let idx_path = bpath.join(format!("{sid}.display.idx.jsonl"));
                match fs::read(&idx_path) {
                    Ok(idx_bytes) => {
                        approx_bytes = approx_bytes.saturating_add(idx_bytes.len());
                        docs.push(PreparedDoc {
                            doc_kind: "display_index",
                            bytes: compress_zstd_bytes(&idx_bytes),
                        });
                    }
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                    Err(err) => return Err(err),
                }
            }
            if let Some(records) = parsed_records {
                timeline_rows = build_prepared_timeline_rows(blobs, sid, records)?;
                for row in &timeline_rows {
                    approx_bytes = approx_bytes
                        .saturating_add(row.content_text.len())
                        .saturating_add(row.reasoning_text.as_ref().map_or(0, String::len))
                        .saturating_add(row.tool_args_idx.as_ref().map_or(0, String::len))
                        .saturating_add(row.tool_output_idx.as_ref().map_or(0, String::len))
                        .saturating_add(row.parts.len() * 128 + 160);
                }
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }

    for &(dir_rel, suffix, doc_kind) in EXTERNAL_SIDECAR_DIRS {
        let sidecar = home.join(dir_rel).join(format!("{sid}{suffix}"));
        match fs::read(&sidecar) {
            Ok(bytes) if !bytes.is_empty() => {
                let stored = if doc_kind == "inputs" {
                    dehydrate_inputs_bytes_for_migration(blobs, sid, &bytes)
                } else {
                    bytes
                };
                approx_bytes = approx_bytes.saturating_add(stored.len());
                docs.push(PreparedDoc {
                    doc_kind,
                    bytes: compress_zstd_bytes(&stored),
                });
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }

    Ok(Some(PreparedSession {
        approx_bytes,
        catalog: CatalogRow {
            summary,
            shard_idx,
            protocol_key: meta.protocol_key,
            parent_call_id: meta.parent_call_id,
            preferred_model: meta.preferred_model,
            approval_mode: meta.approval_mode,
        },
        meta_json,
        cache_epoch,
        turn_counter,
        request_counter,
        snapshot_blob,
        docs,
        timeline_rows,
    }))
}

fn write_prepared_session_tx(
    tx: &rusqlite::Transaction<'_>,
    mut ps: PreparedSession,
    ts_default: i64,
) -> io::Result<CatalogRow> {
    let sid = ps.catalog.summary.id.clone();
    let gen = ps.catalog.summary.generation.max(1) as i64;
    let mut head_updated_at_ms = ps.catalog.summary.updated_at_ms;
    {
        let mut head_stmt = tx
            .prepare_cached(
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
            )
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        head_stmt
            .execute(params![
                sid,
                gen,
                ps.cache_epoch,
                ps.turn_counter,
                ps.request_counter,
                ps.meta_json,
                head_updated_at_ms as i64,
            ])
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
    }

    if let Some(payload_blob) = ps.snapshot_blob {
        let mut snap_stmt = tx
            .prepare_cached(
                "INSERT INTO context_snapshots (
                     session_id, cache_epoch, payload_blob, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(session_id) DO UPDATE SET
                     cache_epoch = excluded.cache_epoch,
                     payload_blob = excluded.payload_blob,
                     updated_at_ms = excluded.updated_at_ms",
            )
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        snap_stmt
            .execute(params![
                sid,
                ps.cache_epoch,
                payload_blob,
                head_updated_at_ms as i64,
            ])
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
    }

    if !ps.docs.is_empty() {
        let mut doc_stmt = tx
            .prepare_cached(
                "INSERT INTO session_docs (
                     session_id, doc_kind, payload_blob, raw_len, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(session_id, doc_kind) DO UPDATE SET
                     payload_blob = excluded.payload_blob,
                     raw_len = excluded.raw_len,
                     updated_at_ms = excluded.updated_at_ms",
            )
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        for doc in ps.docs {
            let raw_len = doc.bytes.len() as i64;
            doc_stmt
                .execute(params![sid, doc.doc_kind, doc.bytes, raw_len, ts_default])
                .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        }
    }

    let mut next_seq: i64 = 1;
    if !ps.timeline_rows.is_empty() {
        let mut tl_stmt = tx
            .prepare_cached(
                "INSERT OR IGNORE INTO timeline_items (
                     id, session_id, seq, turn_id, role, item_kind, audience, synthetic,
                     is_root_turn, client_input_id, content_text, reasoning_text, tool_name,
                     tool_args_idx, tool_output_idx, stop_reason, is_error, elapsed_ms,
                     notice_kind, severity, created_at_ms
                 ) VALUES (
                     ?1, ?2, ?3, ?4, ?5, 'message', 'both', ?6, ?7, NULL, ?8, ?9, ?10, ?11,
                     ?12, NULL, ?13, ?14, ?15, ?16, ?17
                 )",
            )
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        let mut part_stmt = tx
            .prepare_cached(
                "INSERT INTO timeline_parts (
                     part_id, session_id, item_id, part_order, part_kind,
                     call_id, event_id, blob_sha256, payload_json, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        for row in ps.timeline_rows {
            let inserted = tl_stmt
                .execute(params![
                    row.id,
                    sid,
                    next_seq,
                    row.turn_id as i64,
                    row.role,
                    i64::from(row.synthetic),
                    i64::from(row.is_root_turn),
                    row.content_text,
                    row.reasoning_text,
                    row.tool_name,
                    row.tool_args_idx,
                    row.tool_output_idx,
                    i64::from(row.is_error),
                    row.elapsed_ms.map(|v| v as i64),
                    row.notice_kind,
                    row.severity,
                    row.created_at_ms as i64,
                ])
                .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
            if inserted == 0 {
                continue;
            }
            next_seq += 1;
            if row.created_at_ms > head_updated_at_ms {
                head_updated_at_ms = row.created_at_ms;
            }
            if row.is_error {
                ps.catalog.summary.has_error = true;
            }
            if row.role == "user" && row.created_at_ms > ps.catalog.summary.last_sent_at_ms {
                ps.catalog.summary.last_sent_at_ms = row.created_at_ms;
            }
            if row.created_at_ms > ps.catalog.summary.updated_at_ms {
                ps.catalog.summary.updated_at_ms = row.created_at_ms;
            }
            for part in row.parts {
                part_stmt
                    .execute(params![
                        part.part_id,
                        sid,
                        row.id,
                        part.order,
                        part.part_kind,
                        part.call_id,
                        part.event_id,
                        part.blob_sha256,
                        part.payload_json,
                        row.created_at_ms as i64,
                    ])
                    .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
            }
        }
        let mut head_seq_stmt = tx
            .prepare_cached(
                "UPDATE session_heads
                 SET next_seq = ?2, updated_at_ms = MAX(updated_at_ms, ?3)
                 WHERE id = ?1",
            )
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        head_seq_stmt
            .execute(params![sid, next_seq, head_updated_at_ms as i64])
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
    }
    Ok(ps.catalog)
}

fn emit_import_progress(
    completed_sessions: &AtomicU64,
    total_sessions: u64,
    last_emit_ms: &AtomicU64,
    emit_lock: &Mutex<()>,
    started_at: Instant,
    force: bool,
) {
    if total_sessions == 0 {
        return;
    }
    let _guard = if force {
        match emit_lock.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        }
    } else {
        match emit_lock.try_lock() {
            Ok(g) => g,
            Err(_) => return,
        }
    };
    let done = completed_sessions
        .load(Ordering::Acquire)
        .min(total_sessions);
    let elapsed_ms = started_at.elapsed().as_millis() as u64;
    let prev = last_emit_ms.load(Ordering::Relaxed);
    if !force && done < total_sessions && done > 1 && elapsed_ms.saturating_sub(prev) < 40 {
        return;
    }
    last_emit_ms.store(elapsed_ms, Ordering::Relaxed);
    let pct = 15.0 + 60.0 * (done as f32 / total_sessions as f32);
    set_progress_detail(
        "import",
        pct,
        done,
        total_sessions,
        "Importing sessions and images",
        true,
        None,
    );
}

fn run_shard_writer_inner(
    conn: &mut rusqlite::Connection,
    rx: &mpsc::Receiver<ShardJob>,
    budget: &ByteBudget,
    failed: &AtomicBool,
    completed_sessions: &AtomicU64,
    total_sessions: u64,
    last_emit_ms: &AtomicU64,
    emit_lock: &Mutex<()>,
    started_at: Instant,
) -> io::Result<(Vec<CatalogRow>, u64)> {
    let mut catalog_rows = Vec::new();
    let mut imported_count = 0u64;

    while let Ok(first_job) = rx.recv() {
        if failed.load(Ordering::Acquire) {
            let bytes = match &first_job {
                ShardJob::Session(ps) => ps.approx_bytes,
                ShardJob::SidecarDoc { approx_bytes, .. } => *approx_bytes,
            };
            budget.release(bytes);
            continue;
        }
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        let mut batch_sessions = 0usize;
        let mut batch_tl_rows = 0usize;
        let mut current = Some(first_job);
        while let Some(job) = current.take() {
            let ts_now = now_ms().max(0);
            match job {
                ShardJob::Session(ps) => {
                    let approx = ps.approx_bytes;
                    let tl_count = ps.timeline_rows.len();
                    let cat_row = match write_prepared_session_tx(&tx, ps, ts_now) {
                        Ok(row) => row,
                        Err(err) => {
                            budget.release(approx);
                            return Err(err);
                        }
                    };
                    budget.release(approx);
                    catalog_rows.push(cat_row);
                    imported_count = imported_count.saturating_add(1);
                    batch_sessions += 1;
                    batch_tl_rows += tl_count;
                    let done = completed_sessions.fetch_add(1, Ordering::AcqRel) + 1;
                    let force = done == total_sessions || done == 1;
                    emit_import_progress(
                        completed_sessions,
                        total_sessions,
                        last_emit_ms,
                        emit_lock,
                        started_at,
                        force,
                    );
                }
                ShardJob::SidecarDoc {
                    sid,
                    doc_kind,
                    bytes,
                    approx_bytes,
                } => {
                    let raw_len = bytes.len() as i64;
                    let exec_res = (|| -> io::Result<()> {
                        let mut doc_stmt = tx
                            .prepare_cached(
                                "INSERT INTO session_docs (
                                     session_id, doc_kind, payload_blob, raw_len, updated_at_ms
                                 ) VALUES (?1, ?2, ?3, ?4, ?5)
                                 ON CONFLICT(session_id, doc_kind) DO UPDATE SET
                                     payload_blob = excluded.payload_blob,
                                     raw_len = excluded.raw_len,
                                     updated_at_ms = excluded.updated_at_ms",
                            )
                            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
                        doc_stmt
                            .execute(params![sid, doc_kind, bytes, raw_len, ts_now])
                            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
                        Ok(())
                    })();
                    budget.release(approx_bytes);
                    exec_res?;
                }
            }
            if batch_sessions >= SHARD_TX_MAX_SESSIONS
                || batch_tl_rows >= SHARD_TX_MAX_TIMELINE_ROWS
                || failed.load(Ordering::Acquire)
            {
                break;
            }
            current = rx.recv().ok();
        }
        tx.commit()
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
    }
    Ok((catalog_rows, imported_count))
}

fn run_shard_writer(
    mut conn: rusqlite::Connection,
    rx: mpsc::Receiver<ShardJob>,
    budget: &ByteBudget,
    failed: &AtomicBool,
    completed_sessions: &AtomicU64,
    total_sessions: u64,
    last_emit_ms: &AtomicU64,
    emit_lock: &Mutex<()>,
    started_at: Instant,
) -> io::Result<(rusqlite::Connection, Vec<CatalogRow>, u64)> {
    match run_shard_writer_inner(
        &mut conn,
        &rx,
        budget,
        failed,
        completed_sessions,
        total_sessions,
        last_emit_ms,
        emit_lock,
        started_at,
    ) {
        Ok((catalog_rows, imported_count)) => Ok((conn, catalog_rows, imported_count)),
        Err(err) => {
            failed.store(true, Ordering::Release);
            budget.abort();
            // Drain any remaining queued jobs so producers never block on dropped receiver.
            while let Ok(job) = rx.try_recv() {
                let bytes = match &job {
                    ShardJob::Session(ps) => ps.approx_bytes,
                    ShardJob::SidecarDoc { approx_bytes, .. } => *approx_bytes,
                };
                budget.release(bytes);
            }
            Err(err)
        }
    }
}

/// Migrate all legacy sessions into `data/.migrate-staging/`, verify with `quick_check`,
/// atomically swap into `data/`, mark `new_session_done`, and archive legacy dirs to `.tar.zst`.
pub fn execute_legacy_to_sqlite_migration(home: &Path) -> io::Result<NewSessionDoneMarker> {
    let shard_count = parse_requested_shard_count().unwrap_or_else(recommended_shard_count);
    execute_legacy_to_sqlite_migration_with_shards(home, shard_count)
}

/// Execute full legacy-to-SQLite migration targeting an explicit dynamic `shard_count` (`1 | 4 | 8 | 16`).
pub fn execute_legacy_to_sqlite_migration_with_shards(
    home: &Path,
    shard_count: usize,
) -> io::Result<NewSessionDoneMarker> {
    let data_dir = home.join("data");
    let staging = data_dir.join(".migrate-staging");
    let _ = fs::remove_dir_all(&staging);
    let staging_shards = staging.join("shards");
    fs::create_dir_all(&staging_shards)?;

    let _ = wait_for_legacy_scan(home);

    // Serialize against the delayed startup Stage 4B background thread for the entire cutover so
    // it can never rewrite `.snapshot`/`.display.jsonl` or unlink `eval/` files mid-import/archive.
    let _stage4b_guard = super::legacy_migrate::acquire_stage4b_lock();

    set_progress_detail(
        "scan",
        4.0,
        0,
        0,
        "Migrating telemetry and media bundles",
        true,
        None,
    );
    // Run Stage 4B telemetry/trace/activity migration in one batched pass without rewriting
    // inline images back to legacy disk files — the parallel import below dehydrates them once.
    let _ = super::legacy_migrate::run_legacy_telemetry_migration_unlocked_with_progress(
        home,
        |done, total| {
            if total > 0 {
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
        },
    );

    set_progress_detail("scan", 14.0, 0, 0, "Preparing session import", true, None);
    let cache_kib = staging_cache_kib_per_shard(shard_count);
    let durability = SyncDurability::from_env();
    let blobs = GlobalBlobStore::open_shared(data_dir.join("blobs"))?;

    // Open catalog first so invalid `shard_count` fails fast before spawning workers.
    let mut catalog_conn =
        open_staging_catalog_conn(&staging.join("catalog.db"), shard_count, cache_kib)?;
    let mut shard_conns = Vec::with_capacity(shard_count);
    for idx in 0..shard_count {
        let path = staging_shards.join(format!("sessions-{idx:02}.db"));
        shard_conns.push(open_staging_shard_conn(&path, cache_kib)?);
    }

    let sessions_root = home.join("sessions");
    let mut session_targets: Vec<(String, PathBuf, String)> = Vec::new();
    let mut session_ids_set: HashSet<String> = HashSet::new();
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
                session_ids_set.insert(sid.clone());
                session_targets.push((bucket_name.clone(), bpath.clone(), sid));
            }
        }
    }

    // Collect orphan `session-inputs/` and `session-partials/` files whose session has no `.meta`.
    let mut orphan_sidecars: Vec<(String, &'static str, PathBuf)> = Vec::new();
    for &(dir_rel, suffix, doc_kind) in EXTERNAL_SIDECAR_DIRS {
        if let Ok(entries) = fs::read_dir(home.join(dir_rel)) {
            for entry in entries.flatten() {
                let fname = entry.file_name().to_string_lossy().to_string();
                let Some(sid) = fname.strip_suffix(suffix) else {
                    continue;
                };
                if validate_session_id(sid).is_err() || session_ids_set.contains(sid) {
                    continue;
                }
                orphan_sidecars.push((sid.to_string(), doc_kind, entry.path()));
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

    let budget = ByteBudget::new(migration_byte_budget());
    let failed = AtomicBool::new(false);
    let completed_sessions = AtomicU64::new(0);
    let last_emit_ms = AtomicU64::new(0);
    let import_emit_lock = Mutex::new(());
    let started_at = Instant::now();
    let worker_threads = migration_worker_threads();

    let (ready_shards, all_catalog_rows, imported_sessions): (
        Vec<(usize, rusqlite::Connection)>,
        Vec<CatalogRow>,
        u64,
    ) = std::thread::scope(|scope| {
        let mut txs = Vec::with_capacity(shard_count);
        let mut handles = Vec::with_capacity(shard_count);
        for conn in shard_conns {
            let (tx, rx) = mpsc::sync_channel::<ShardJob>(16);
            txs.push(tx);
            let budget_ref = &budget;
            let failed_ref = &failed;
            let completed_ref = &completed_sessions;
            let emit_ref = &last_emit_ms;
            let emit_lock_ref = &import_emit_lock;
            handles.push(scope.spawn(move || {
                run_shard_writer(
                    conn,
                    rx,
                    budget_ref,
                    failed_ref,
                    completed_ref,
                    total_sessions,
                    emit_ref,
                    emit_lock_ref,
                    started_at,
                )
            }));
        }

        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(worker_threads)
            .thread_name(|i| format!("jeikcode-mig-prep-{i}"))
            .build()
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;

        let prep_res: io::Result<()> = pool.install(|| {
            let ses_res = session_targets.par_iter().try_for_each(
                |(bucket_name, bpath, sid)| -> io::Result<()> {
                    if failed.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    let Some(ps) = prepare_session_for_migration(
                        home,
                        &blobs,
                        shard_count,
                        bucket_name,
                        bpath,
                        sid,
                    )?
                    else {
                        let done = completed_sessions.fetch_add(1, Ordering::AcqRel) + 1;
                        emit_import_progress(
                            &completed_sessions,
                            total_sessions,
                            &last_emit_ms,
                            &import_emit_lock,
                            started_at,
                            done == total_sessions || done == 1,
                        );
                        return Ok(());
                    };
                    let shard_idx = ps.catalog.shard_idx;
                    let approx = ps.approx_bytes;
                    if !budget.acquire(approx) {
                        return Ok(());
                    }
                    if txs[shard_idx].send(ShardJob::Session(ps)).is_err() {
                        budget.release(approx);
                        failed.store(true, Ordering::Release);
                        budget.abort();
                    }
                    Ok(())
                },
            );
            if ses_res.is_err() {
                failed.store(true, Ordering::Release);
                budget.abort();
                return ses_res;
            }
            let orphan_res = orphan_sidecars.par_iter().try_for_each(
                |(sid, doc_kind, path)| -> io::Result<()> {
                    if failed.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    match fs::read(path) {
                        Ok(bytes) if !bytes.is_empty() => {
                            let stored = if *doc_kind == "inputs" {
                                dehydrate_inputs_bytes_for_migration(&blobs, sid, &bytes)
                            } else {
                                bytes
                            };
                            let packed = compress_zstd_bytes(&stored);
                            let approx = packed.len().saturating_add(128);
                            if !budget.acquire(approx) {
                                return Ok(());
                            }
                            let shard_idx = shard_index_for(sid, shard_count);
                            if txs[shard_idx]
                                .send(ShardJob::SidecarDoc {
                                    sid: sid.clone(),
                                    doc_kind,
                                    bytes: packed,
                                    approx_bytes: approx,
                                })
                                .is_err()
                            {
                                budget.release(approx);
                                failed.store(true, Ordering::Release);
                                budget.abort();
                            }
                        }
                        Ok(_) => {}
                        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                        Err(err) => return Err(err),
                    }
                    Ok(())
                },
            );
            if orphan_res.is_err() {
                failed.store(true, Ordering::Release);
                budget.abort();
            }
            orphan_res
        });

        drop(txs);

        let mut ready_shards = Vec::with_capacity(shard_count);
        let mut all_catalog_rows = Vec::with_capacity(session_targets.len());
        let mut imported_sessions = 0u64;
        let mut first_err = prep_res.err();
        for (idx, handle) in handles.into_iter().enumerate() {
            match handle.join() {
                Ok(Ok((conn, rows, count))) => {
                    ready_shards.push((idx, conn));
                    all_catalog_rows.extend(rows);
                    imported_sessions = imported_sessions.saturating_add(count);
                }
                Ok(Err(err)) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
                Err(_) => {
                    if first_err.is_none() {
                        first_err = Some(io::Error::new(
                            io::ErrorKind::Other,
                            "shard writer thread panicked",
                        ));
                    }
                }
            }
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok((ready_shards, all_catalog_rows, imported_sessions))
    })?;

    // Every legacy file has been read by now, so `.tar.zst` archiving (with `zstdmt`) can overlap
    // safely with parallel FTS5 `rebuild` + `quick_check` + `checkpoint(TRUNCATE)` on staging.
    let archive_total_bytes = total_dir_bytes(home, ARCHIVE_DIRS);
    let archive_name = format!("legacy-sessions-{}.tar.zst", now_ms().max(0));
    let archive_dir = data_dir.join("archive");
    fs::create_dir_all(&archive_dir)?;
    let archive_path = archive_dir.join(&archive_name);

    let total_verify_steps = (1 + shard_count) as u64;
    let verify_done = AtomicU64::new(0);
    let archive_done = AtomicU64::new(0);
    let combined_emit_ms = AtomicU64::new(0);
    let combined_emit_lock = Mutex::new(());
    let cancel_archive = AtomicBool::new(false);
    let phase_started = Instant::now();

    let emit_combined_progress = |force: bool| {
        let _guard = if force {
            match combined_emit_lock.lock() {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            }
        } else {
            match combined_emit_lock.try_lock() {
                Ok(g) => g,
                Err(_) => return,
            }
        };
        let elapsed_ms = phase_started.elapsed().as_millis() as u64;
        let prev = combined_emit_ms.load(Ordering::Relaxed);
        if !force && elapsed_ms.saturating_sub(prev) < 50 {
            return;
        }
        combined_emit_ms.store(elapsed_ms, Ordering::Relaxed);
        let v_done = verify_done.load(Ordering::Acquire);
        let a_done = archive_done
            .load(Ordering::Acquire)
            .min(archive_total_bytes);
        let v_frac = (v_done as f32 / total_verify_steps.max(1) as f32).min(1.0);
        let a_frac = if archive_total_bytes > 0 {
            (a_done as f32 / archive_total_bytes as f32).min(1.0)
        } else {
            1.0
        };
        let pct = 75.0 + 10.0 * v_frac + 14.0 * a_frac;
        if v_done < total_verify_steps {
            set_progress_detail(
                "verify",
                pct,
                v_done,
                total_verify_steps,
                "Rebuilding search index and verifying shards",
                true,
                None,
            );
        } else {
            set_progress_detail(
                "archive",
                pct,
                a_done,
                archive_total_bytes,
                "Archiving legacy files to .tar.zst",
                true,
                None,
            );
        }
    };
    emit_combined_progress(true);

    let archived = std::thread::scope(|scope| -> io::Result<bool> {
        let archive_handle = {
            let cancel_ref = &cancel_archive;
            let a_done_ref = &archive_done;
            let emit_ref = &emit_combined_progress;
            let path_ref = &archive_path;
            scope.spawn(move || {
                create_tar_zst_archive_with_progress_cancel(
                    home,
                    ARCHIVE_DIRS,
                    path_ref,
                    cancel_ref,
                    |done_b, _tot_b| {
                        a_done_ref.store(done_b, Ordering::Release);
                        emit_ref(false);
                    },
                )
            })
        };

        let mut shard_handles = Vec::with_capacity(ready_shards.len());
        for (_idx, conn) in ready_shards {
            let v_done_ref = &verify_done;
            let emit_ref = &emit_combined_progress;
            let cancel_ref = &cancel_archive;
            shard_handles.push(scope.spawn(move || {
                let res = finalize_staging_shard_conn(&conn, durability);
                drop(conn);
                if res.is_err() {
                    cancel_ref.store(true, Ordering::Release);
                } else {
                    v_done_ref.fetch_add(1, Ordering::AcqRel);
                    emit_ref(true);
                }
                res
            }));
        }

        let catalog_res: io::Result<()> = (|| {
            let tx = catalog_conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
            {
                let mut cat_stmt = tx
                    .prepare_cached(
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
                    )
                    .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
                for row in all_catalog_rows {
                    let s = row.summary;
                    cat_stmt
                        .execute(params![
                            s.id,
                            row.shard_idx as i64,
                            s.project_bucket,
                            s.working_dir,
                            s.name,
                            s.origin,
                            row.protocol_key,
                            s.parent_id,
                            row.parent_call_id,
                            row.preferred_model,
                            row.approval_mode,
                            s.turn_count as i64,
                            s.message_count as i64,
                            i64::from(s.has_error),
                            s.generation.max(1) as i64,
                            s.created_at_ms as i64,
                            s.last_sent_at_ms as i64,
                            s.updated_at_ms as i64,
                        ])
                        .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
                }
            }
            let ts_now = now_ms().max(0);
            {
                let mut kv_stmt = tx
                    .prepare_cached(
                        "INSERT INTO kv_state (namespace, key, value_json, updated_at_ms)
                         VALUES (?1, ?2, ?3, ?4)
                         ON CONFLICT(namespace, key) DO UPDATE SET
                             value_json = excluded.value_json,
                             updated_at_ms = excluded.updated_at_ms",
                    )
                    .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
                for (rel, ns, key) in [
                    ("sidebar-projects.json", "sidebar", "projects"),
                    ("git-bindings.json", "git_binding", "bindings"),
                    ("git-poll-state.json", "git_poll", "state"),
                    ("mcp_trust.json", "mcp_trust", "trust"),
                ] {
                    match fs::read_to_string(home.join(rel)) {
                        Ok(text) => {
                            kv_stmt
                                .execute(params![ns, key, text, ts_now])
                                .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
                        }
                        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                        Err(err) => return Err(err),
                    }
                }
            }
            tx.commit()
                .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
            finalize_staging_catalog_conn(&catalog_conn, durability)
        })();
        drop(catalog_conn);
        if catalog_res.is_err() {
            cancel_archive.store(true, Ordering::Release);
        } else {
            verify_done.fetch_add(1, Ordering::AcqRel);
            emit_combined_progress(true);
        }

        let mut verify_err = catalog_res.err();
        for handle in shard_handles {
            match handle.join() {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    cancel_archive.store(true, Ordering::Release);
                    if verify_err.is_none() {
                        verify_err = Some(err);
                    }
                }
                Err(_) => {
                    cancel_archive.store(true, Ordering::Release);
                    if verify_err.is_none() {
                        verify_err = Some(io::Error::new(
                            io::ErrorKind::Other,
                            "shard finalize thread panicked",
                        ));
                    }
                }
            }
        }

        let archive_res = archive_handle.join().unwrap_or_else(|_| {
            Err(io::Error::new(
                io::ErrorKind::Other,
                "archive thread panicked",
            ))
        });

        if let Some(err) = verify_err {
            let _ = fs::remove_file(&archive_path);
            let _ = fs::remove_file(archive_path.with_extension("tar.zst.tmp"));
            return Err(err);
        }
        archive_res
    })?;

    // Move verified catalog + shards into `data/`.
    let target_shards = data_dir.join("shards");
    if target_shards.exists() {
        let _ = fs::remove_dir_all(&target_shards);
    }
    fs::rename(&staging_shards, &target_shards)?;
    for suffix in ["", "-wal", "-shm"] {
        let src = staging.join(format!("catalog.db{suffix}"));
        let dst = data_dir.join(format!("catalog.db{suffix}"));
        if src.exists() {
            let _ = fs::remove_file(&dst);
            fs::rename(src, dst)?;
        } else if !suffix.is_empty() && dst.exists() {
            // Never pair a freshly swapped `catalog.db` with a stale leftover `-wal`/`-shm`.
            let _ = fs::remove_file(&dst);
        }
    }
    let _ = fs::remove_dir_all(&staging);

    let marker = NewSessionDoneMarker {
        done: true,
        migrated_at_ms: now_ms().max(0) as u64,
        source_sessions: imported_sessions,
        shard_count,
        archive_file: archived.then_some(archive_name),
    };
    write_done_marker(home, &marker)?;
    super::legacy_migrate::mark_legacy_migrate_done(home);

    // Only delete legacy dirs after BOTH verification and `.tar.zst` archiving finished cleanly.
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
    const ZEROS: [u8; 512] = [0u8; 512];
    out.write_all(&hdr)?;
    out.write_all(data)?;
    let pad = (512 - (data.len() % 512)) % 512;
    if pad > 0 {
        out.write_all(&ZEROS[..pad])?;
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

#[allow(clippy::too_many_arguments)]
fn append_dir_to_tar(
    out: &mut impl Write,
    home: &Path,
    dir: &Path,
    cancel: &AtomicBool,
    count: &mut u64,
    bytes_written: &mut u64,
    total_bytes: u64,
    on_bytes: &mut impl FnMut(u64, u64),
) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        if cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "archive cancelled",
            ));
        }
        let entry = entry?;
        let path = entry.path();
        let meta = entry.metadata()?;
        if meta.is_dir() {
            append_dir_to_tar(
                out,
                home,
                &path,
                cancel,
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
    on_bytes: impl FnMut(u64, u64),
) -> io::Result<bool> {
    let never = AtomicBool::new(false);
    create_tar_zst_archive_with_progress_cancel(home, rel_dirs, dest, &never, on_bytes)
}

fn create_tar_zst_archive_with_progress_cancel(
    home: &Path,
    rel_dirs: &[&str],
    dest: &Path,
    cancel: &AtomicBool,
    mut on_bytes: impl FnMut(u64, u64),
) -> io::Result<bool> {
    let total_bytes = total_dir_bytes(home, rel_dirs);
    let tmp = dest.with_extension("tar.zst.tmp");
    let file = File::create(&tmp)?;
    let mut encoder = zstd::stream::Encoder::new(file, 3).map_err(io::Error::other)?;
    let ram = crate::sys_mem::detect_effective_memory_bytes().unwrap_or(4 * MIGRATION_GIB);
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let zstd_threads = archive_zstd_threads_for(ram, cores);
    if zstd_threads > 1 {
        let _ = encoder.multithread(zstd_threads);
    }
    let mut count = 0u64;
    let mut bytes_written = 0u64;
    let walk_res: io::Result<()> = (|| {
        for rel in rel_dirs {
            let dir = home.join(rel);
            if dir.is_dir() {
                append_dir_to_tar(
                    &mut encoder,
                    home,
                    &dir,
                    cancel,
                    &mut count,
                    &mut bytes_written,
                    total_bytes,
                    &mut on_bytes,
                )?;
            }
        }
        Ok(())
    })();
    if let Err(err) = walk_res {
        drop(encoder.finish());
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if count == 0 {
        drop(encoder.finish());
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

    #[test]
    fn parallel_migration_supports_dynamic_shard_counts_and_preserves_fts_and_orphans() {
        use super::super::display::{DisplayMeta, DisplayRecord, DISPLAY_VERSION};
        for shard_count in [1usize, 4, 8] {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path();
            let bucket = home.join("sessions/proj-dyn");
            fs::create_dir_all(&bucket).unwrap();
            let inputs_dir = home.join("session-inputs");
            fs::create_dir_all(&inputs_dir).unwrap();
            let partials_dir = home.join("session-partials");
            fs::create_dir_all(&partials_dir).unwrap();

            let mut expected_rows = 0usize;
            for i in 0..24usize {
                let sid = format!("{:08x}-1111-2222-3333-444444444444", i + 1);
                let mgr = SessionManager::with_root(&bucket);
                let mut meta = SessionMeta::new(&sid, "E:/repo/dyn", 300);
                meta.name = format!("Dynamic Session {i}");
                meta.turn_count = 3;
                meta.message_count = 6;
                mgr.write_meta(&meta).unwrap();

                let mut disp_bytes = Vec::new();
                let mut last_seq = 0u64;
                for m in 0..6u64 {
                    last_seq = m + 1;
                    let rec = DisplayRecord {
                        v: DISPLAY_VERSION,
                        seq: last_seq,
                        id: Some(format!("msg-{m}")),
                        turn_id: (m / 2) + 1,
                        index: m as u32,
                        role: if m % 2 == 0 {
                            "user".into()
                        } else {
                            "assistant".into()
                        },
                        content: format!("dyn_needle_s{shard_count}_{i}_{m}"),
                        is_error: i % 5 == 0 && m == 3,
                        created_at: Some(1_700_000_000_000 + (i as u64) * 1000 + m),
                        ..Default::default()
                    };
                    disp_bytes.extend_from_slice(&serde_json::to_vec(&rec).unwrap());
                    disp_bytes.push(b'\n');
                    expected_rows += 1;
                }
                fs::write(bucket.join(format!("{sid}.display.jsonl")), &disp_bytes).unwrap();
                let dmeta = DisplayMeta {
                    v: DISPLAY_VERSION,
                    complete: true,
                    last_seq,
                    ..Default::default()
                };
                fs::write(
                    bucket.join(format!("{sid}.display.meta.json")),
                    serde_json::to_vec(&dmeta).unwrap(),
                )
                .unwrap();
                // Ensure session-inputs sidecar belonging to a live session is imported too.
                if i == 0 {
                    fs::write(
                        inputs_dir.join(format!("{sid}.jsonl")),
                        b"{\"id\":\"in-1\",\"text\":\"hello\",\"images\":[]}\n",
                    )
                    .unwrap();
                }
            }
            // Orphan sidecar with no `.meta` must still migrate into `session_docs`.
            let orphan_sid = "99999999-aaaa-bbbb-cccc-dddddddddddd";
            fs::write(
                partials_dir.join(format!("{orphan_sid}.partial.json")),
                b"{\"partial\":true}",
            )
            .unwrap();

            let marker = execute_legacy_to_sqlite_migration_with_shards(home, shard_count).unwrap();
            assert_eq!(marker.shard_count, shard_count);
            assert_eq!(marker.source_sessions, 24);
            assert!(!home.join("sessions").exists());
            assert!(marker.archive_file.is_some());

            let store = SqliteSessionStore::open_shared(&home.join("data")).unwrap();
            assert_eq!(store.engine().shard_count(), shard_count);

            let cancel = AtomicBool::new(false);
            let hits = store
                .search_timeline_parallel(&format!("dyn_needle_s{shard_count}_7_3"), 10, &cancel)
                .unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].session_id, "00000008-1111-2222-3333-444444444444");

            // Check FTS5 catalog title search and authoritative `message_count`.
            let title_hits = store
                .search_sessions(None, Some("Dynamic Session 12"), None, 10)
                .unwrap();
            assert_eq!(title_hits.len(), 1);
            assert_eq!(title_hits[0].message_count, 6);

            // Check total timeline rows and verify live FTS trigger was restored cleanly.
            let mut total_tl = 0usize;
            for idx in 0..store.engine().shard_count() {
                let shard = store.engine().shard_at(idx).unwrap();
                let n: i64 = shard
                    .with_reader(|c| {
                        c.query_row("SELECT COUNT(*) FROM timeline_items", [], |r| r.get(0))
                            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))
                    })
                    .unwrap();
                total_tl += n as usize;
                let triggers: i64 = shard
                    .with_reader(|c| {
                        c.query_row(
                            "SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND name IN ('timeline_ai','timeline_ad','timeline_au')",
                            [],
                            |r| r.get(0),
                        )
                        .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))
                    })
                    .unwrap();
                assert_eq!(triggers, 3, "all 3 timeline FTS triggers must be restored");
            }
            assert_eq!(total_tl, expected_rows);

            // Live insert after migration must immediately hit FTS5 via restored `timeline_ai`.
            let live_sid = "00000001-1111-2222-3333-444444444444";
            let _ = store
                .append_timeline_item(&super::super::sqlite_repo::NewTimelineItem {
                    id: format!("{live_sid}:post-mig-live"),
                    session_id: live_sid.into(),
                    expected_generation: 1,
                    turn_id: 99,
                    role: "assistant".into(),
                    item_kind: "message".into(),
                    audience: "both".into(),
                    synthetic: false,
                    is_root_turn: false,
                    client_input_id: None,
                    content_text: "post_migration_trigger_check_42".into(),
                    reasoning_text: None,
                    tool_name: None,
                    tool_args_idx: None,
                    tool_output_idx: None,
                    stop_reason: None,
                    is_error: false,
                    elapsed_ms: None,
                    notice_kind: None,
                    severity: None,
                    created_at_ms: 1_700_000_999_999,
                    parts: Vec::new(),
                })
                .unwrap();
            let post_hits = store
                .search_timeline_parallel("post_migration_trigger_check_42", 10, &cancel)
                .unwrap();
            assert_eq!(post_hits.len(), 1);

            // Orphan sidecar & live-session inputs sidecar both preserved.
            assert!(store
                .load_session_doc(orphan_sid, "partial")
                .unwrap()
                .is_some());
            assert!(store
                .load_session_doc(live_sid, "inputs")
                .unwrap()
                .is_some());

            // `sessions_fts` triggers must also be restored cleanly.
            let cat_triggers: i64 = store
                .engine()
                .catalog
                .with_reader(|c| {
                    c.query_row(
                        "SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND name IN ('sessions_ai','sessions_ad','sessions_au')",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))
                })
                .unwrap();
            assert_eq!(
                cat_triggers, 3,
                "all 3 catalog FTS triggers must be restored"
            );

            ShardedSqliteEngine::shutdown_shared(&home.join("data"));
        }
    }

    #[test]
    #[ignore = "synthetic 1000-session / 150k-row migration benchmark"]
    fn bench_parallel_migration_1000_sessions_8_shards() {
        use super::super::display::{DisplayMeta, DisplayRecord, DISPLAY_VERSION};
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let bucket = home.join("sessions/proj-bench");
        fs::create_dir_all(&bucket).unwrap();
        let pad = "benchmark payload text simulating realistic assistant reply and tool arguments with search tokens ";
        for i in 0..1000usize {
            let sid = format!("{:08x}-bbbb-cccc-dddd-eeeeeeeeeeee", i + 1);
            let mgr = SessionManager::with_root(&bucket);
            let mut meta = SessionMeta::new(&sid, "E:/repo/bench", 300);
            meta.name = format!("Bench Session {i}");
            meta.turn_count = 75;
            meta.message_count = 150;
            mgr.write_meta(&meta).unwrap();

            let mut disp_bytes = Vec::with_capacity(150 * 260);
            let mut last_seq = 0u64;
            for m in 0..150u64 {
                last_seq = m + 1;
                let rec = DisplayRecord {
                    v: DISPLAY_VERSION,
                    seq: last_seq,
                    id: Some(format!("m-{m}")),
                    turn_id: (m / 2) + 1,
                    index: m as u32,
                    role: if m % 2 == 0 {
                        "user".into()
                    } else {
                        "assistant".into()
                    },
                    content: format!("{pad}s{i}_m{m}"),
                    created_at: Some(1_700_000_000_000 + (i as u64) * 1000 + m),
                    ..Default::default()
                };
                disp_bytes.extend_from_slice(&serde_json::to_vec(&rec).unwrap());
                disp_bytes.push(b'\n');
            }
            fs::write(bucket.join(format!("{sid}.display.jsonl")), &disp_bytes).unwrap();
            let dmeta = DisplayMeta {
                v: DISPLAY_VERSION,
                complete: true,
                last_seq,
                ..Default::default()
            };
            fs::write(
                bucket.join(format!("{sid}.display.meta.json")),
                serde_json::to_vec(&dmeta).unwrap(),
            )
            .unwrap();
        }
        let t0 = Instant::now();
        let marker = execute_legacy_to_sqlite_migration_with_shards(home, 8).unwrap();
        let elapsed = t0.elapsed();
        assert_eq!(marker.source_sessions, 1000);
        println!(
            "BENCH_1000x150_8SHARDS elapsed={:.2}s archive={:?}",
            elapsed.as_secs_f64(),
            marker.archive_file
        );
        ShardedSqliteEngine::shutdown_shared(&home.join("data"));
    }
}
