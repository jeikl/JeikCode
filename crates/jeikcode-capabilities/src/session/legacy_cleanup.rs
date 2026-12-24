//! Automatic, version-gated legacy clutter cleanup for `$JEIKCODE_HOME`.
//!
//! Runs once per `(LEGACY_CLEANUP_SCHEMA_VERSION, app_version)` bump in a background
//! thread on startup so upgrades clean retired files, orphan sidecars, zero-byte
//! stale locks, stale `.tmp` leftovers, and orphan `session-inputs/` entries without
//! blocking HTTP/TUI startup or risking active sessions.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::manager::strip_session_suffix;

/// Bump whenever new retired entries or sweep rules are added so already-upgraded
/// installs run the updated cleanup pass automatically on their next launch.
pub const LEGACY_CLEANUP_SCHEMA_VERSION: u32 = 3;

const STATE_REL_PATH: &str = "cache/legacy-cleanup-state.json";
const ORPHAN_GRACE: Duration = Duration::from_secs(24 * 3600);
const STALE_CACHE_TTL: Duration = Duration::from_secs(30 * 24 * 3600);
const NOTIFICATION_BODY_TTL: Duration = Duration::from_secs(60 * 24 * 3600);
const STAGED_DOWNLOAD_TTL: Duration = Duration::from_secs(14 * 24 * 3600);
const STARTUP_DELAY: Duration = Duration::from_secs(5);

static CLEANUP_SPAWNED: AtomicBool = AtomicBool::new(false);
static STATE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetiredKind {
    File,
    Dir,
}

/// Declarative rule for a strictly retired `$JEIKCODE_HOME` entry with zero live readers/writers.
#[derive(Clone, Copy, Debug)]
pub struct RetiredEntry {
    pub rel_path: &'static str,
    pub kind: RetiredKind,
    /// Require the entry (and for directories, every file inside) to be at least this old.
    pub min_age: Duration,
}

/// Single authoritative registry of retired paths removed on upgrade.
/// Never list user configs (`config.toml`, `auth.toml`, `mcp.json`, `hooks.json`,
/// `desktop-settings.json`, `AGENTS.md`, `memory.md`, `preferences/`, `prompts/`,
/// `skills/`, `commands/`, `plugins/`, `schedules/`, `certs/`), `assets/`, or `data/`.
pub const RETIRED_HOME_ENTRIES: &[RetiredEntry] = &[
    RetiredEntry {
        rel_path: "builtin-tools.txt",
        kind: RetiredKind::File,
        min_age: Duration::ZERO,
    },
    RetiredEntry {
        rel_path: ".plugin_bootstrap_v2",
        kind: RetiredKind::File,
        min_age: Duration::ZERO,
    },
    RetiredEntry {
        rel_path: "notify-focus.ps1",
        kind: RetiredKind::File,
        min_age: Duration::ZERO,
    },
    RetiredEntry {
        rel_path: "notify-focus.vbs",
        kind: RetiredKind::File,
        min_age: Duration::ZERO,
    },
    RetiredEntry {
        rel_path: "logs/atomcode.log",
        kind: RetiredKind::File,
        min_age: Duration::ZERO,
    },
    RetiredEntry {
        rel_path: "cache/ssh_exec.py",
        kind: RetiredKind::File,
        min_age: Duration::ZERO,
    },
    RetiredEntry {
        rel_path: "config_teachs.md",
        kind: RetiredKind::File,
        min_age: Duration::ZERO,
    },
    RetiredEntry {
        rel_path: "cli-install.json",
        kind: RetiredKind::File,
        min_age: Duration::ZERO,
    },
    RetiredEntry {
        rel_path: "backups",
        kind: RetiredKind::Dir,
        min_age: ORPHAN_GRACE,
    },
    RetiredEntry {
        rel_path: "datalog",
        kind: RetiredKind::Dir,
        min_age: ORPHAN_GRACE,
    },
];

/// Summary metrics persisted in `cache/legacy-cleanup-state.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyCleanupReport {
    pub removed_files: u64,
    pub freed_bytes: u64,
    pub retired_removed: u64,
    pub bashkw_removed: u64,
    pub orphan_sidecars_removed: u64,
    pub stale_tmp_removed: u64,
    pub empty_artifact_dirs_removed: u64,
    pub session_inputs_removed: u64,
    pub skipped_locked: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyCleanupState {
    pub schema_version: u32,
    pub last_app_version: String,
    pub last_run_ms: u64,
    #[serde(default)]
    pub last_report: LegacyCleanupReport,
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn state_path(home: &Path) -> PathBuf {
    home.join(STATE_REL_PATH)
}

fn read_state(home: &Path) -> Option<LegacyCleanupState> {
    let bytes = fs::read(state_path(home)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_state(home: &Path, state: &LegacyCleanupState) {
    let path = state_path(home);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let Ok(bytes) = serde_json::to_vec_pretty(state) else {
        return;
    };
    let seq = STATE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(
        ".legacy-cleanup-state.{}.{seq}.tmp",
        std::process::id()
    ));
    let written = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_data()
    })();
    if written.is_ok() {
        #[cfg(windows)]
        if fs::rename(&tmp, &path).is_err() {
            let _ = fs::remove_file(&path);
            let _ = fs::rename(&tmp, &path);
        }
        #[cfg(not(windows))]
        let _ = fs::rename(&tmp, &path);
    }
    let _ = fs::remove_file(&tmp);
}

fn is_older_than(modified: SystemTime, now: SystemTime, min_age: Duration) -> bool {
    if min_age.is_zero() {
        return true;
    }
    now.duration_since(modified)
        .map(|age| age >= min_age)
        .unwrap_or(false)
}

fn dir_stats_and_age_ok(dir: &Path, now: SystemTime, min_age: Duration) -> Option<(u64, u64)> {
    let mut file_count = 0u64;
    let mut total_bytes = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            return None;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                return None;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                if !is_older_than(modified, now, min_age) {
                    return None;
                }
                file_count = file_count.saturating_add(1);
                total_bytes = total_bytes.saturating_add(meta.len());
            }
        }
    }
    Some((file_count, total_bytes))
}

fn remove_file_counted(path: &Path, report: &mut LegacyCleanupReport) -> bool {
    let len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    match fs::remove_file(path) {
        Ok(()) => {
            report.removed_files = report.removed_files.saturating_add(1);
            report.freed_bytes = report.freed_bytes.saturating_add(len);
            true
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => {
            report.skipped_locked = report.skipped_locked.saturating_add(1);
            false
        }
    }
}

const ORPHAN_LOCK_SUFFIXES: &[&str] = &[".display.lock", ".meta.lock", ".lease"];

fn is_live_primary_session_file(name: &str) -> Option<&str> {
    for ext in [".meta", ".snapshot", ".jsonl", ".json"] {
        if let Some(stem) = name.strip_suffix(ext) {
            if !stem.is_empty() && strip_session_suffix(name).map(|(id, _)| id) == Some(stem) {
                return Some(stem);
            }
        }
    }
    None
}

fn looks_like_session_id(stem: &str) -> bool {
    stem.len() >= 8
        && stem
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b'-' || b == b'_')
}

fn strip_orphan_sidecar_or_lock(name: &str) -> Option<&str> {
    for suffix in ORPHAN_LOCK_SUFFIXES {
        if let Some(stem) = name.strip_suffix(suffix) {
            if !stem.is_empty() {
                return Some(stem);
            }
        }
    }
    if let Some((id, spec)) = strip_session_suffix(name) {
        if spec.is_auxiliary && spec.suffix != ".request.json" {
            return Some(id);
        }
    }
    None
}

fn sweep_retired_entries(home: &Path, now: SystemTime, report: &mut LegacyCleanupReport) {
    for entry in RETIRED_HOME_ENTRIES {
        let path = home.join(entry.rel_path);
        if !path.exists() {
            continue;
        }
        match entry.kind {
            RetiredKind::File => {
                let Ok(meta) = fs::metadata(&path) else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                if !is_older_than(modified, now, entry.min_age) {
                    continue;
                }
                if remove_file_counted(&path, report) {
                    report.retired_removed = report.retired_removed.saturating_add(1);
                }
            }
            RetiredKind::Dir => {
                if !path.is_dir() {
                    continue;
                }
                let Some((files, bytes)) = dir_stats_and_age_ok(&path, now, entry.min_age) else {
                    continue;
                };
                match fs::remove_dir_all(&path) {
                    Ok(()) => {
                        report.removed_files = report.removed_files.saturating_add(files);
                        report.freed_bytes = report.freed_bytes.saturating_add(bytes);
                        report.retired_removed =
                            report.retired_removed.saturating_add(files.max(1));
                    }
                    Err(_) => {
                        report.skipped_locked = report.skipped_locked.saturating_add(1);
                    }
                }
            }
        }
    }
}

fn sweep_sessions_dir(
    sessions_dir: &Path,
    now: SystemTime,
    grace: Duration,
    report: &mut LegacyCleanupReport,
) -> HashSet<String> {
    let mut all_live_ids = HashSet::new();
    let Ok(buckets) = fs::read_dir(sessions_dir) else {
        return all_live_ids;
    };
    for bucket in buckets.flatten() {
        let bucket_path = bucket.path();
        if bucket_path.is_file() {
            let name = bucket.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(".catalog-index.tmp-") || name.ends_with(".tmp") {
                if let Ok(meta) = bucket.metadata() {
                    let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    if is_older_than(modified, now, grace)
                        && remove_file_counted(&bucket_path, report)
                    {
                        report.stale_tmp_removed = report.stale_tmp_removed.saturating_add(1);
                    }
                }
            }
            continue;
        }
        if !bucket_path.is_dir() {
            continue;
        }
        let Ok(entries_rd) = fs::read_dir(&bucket_path) else {
            continue;
        };
        let entries: Vec<_> = entries_rd.flatten().collect();
        let mut live_ids = HashSet::new();
        for entry in &entries {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_file() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(id) = is_live_primary_session_file(&name) {
                live_ids.insert(id.to_string());
                all_live_ids.insert(id.to_string());
            }
        }

        for entry in entries {
            let path = entry.path();
            let name_os = entry.file_name();
            let name = name_os.to_string_lossy();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() && name.ends_with(".artifacts") {
                if let Ok(art_rd) = fs::read_dir(&path) {
                    for art in art_rd.flatten() {
                        let art_name = art.file_name();
                        let art_name = art_name.to_string_lossy();
                        if art_name.ends_with(".pin") {
                            continue;
                        }
                        let Ok(ameta) = art.metadata() else {
                            continue;
                        };
                        if !ameta.is_file() {
                            continue;
                        }
                        let modified = ameta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                        if art_name.ends_with(".tmp") {
                            if is_older_than(modified, now, grace)
                                && remove_file_counted(&art.path(), report)
                            {
                                report.stale_tmp_removed =
                                    report.stale_tmp_removed.saturating_add(1);
                            }
                            continue;
                        }
                        let pin_path = path.join(format!("{art_name}.pin"));
                        if !pin_path.exists() && is_older_than(modified, now, STALE_CACHE_TTL) {
                            let _ = remove_file_counted(&art.path(), report);
                        }
                    }
                }
                if let Ok(mut check) = fs::read_dir(&path) {
                    if check.next().is_none() && fs::remove_dir(&path).is_ok() {
                        report.empty_artifact_dirs_removed =
                            report.empty_artifact_dirs_removed.saturating_add(1);
                    }
                }
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            if name.ends_with(".bashkw.json") {
                if remove_file_counted(&path, report) {
                    report.bashkw_removed = report.bashkw_removed.saturating_add(1);
                }
                continue;
            }
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            if !is_older_than(modified, now, grace) {
                continue;
            }
            if name.ends_with(".tmp") {
                if remove_file_counted(&path, report) {
                    report.stale_tmp_removed = report.stale_tmp_removed.saturating_add(1);
                }
                continue;
            }
            if let Some(stem) = strip_orphan_sidecar_or_lock(&name) {
                if !live_ids.contains(stem) && remove_file_counted(&path, report) {
                    report.orphan_sidecars_removed =
                        report.orphan_sidecars_removed.saturating_add(1);
                }
            }
        }
    }
    all_live_ids
}

fn sweep_session_inputs(
    inputs_dir: &Path,
    all_live_ids: &HashSet<String>,
    now: SystemTime,
    grace: Duration,
    report: &mut LegacyCleanupReport,
) {
    let Ok(entries) = fs::read_dir(inputs_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if !is_older_than(modified, now, grace) {
            continue;
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let is_zero = meta.len() == 0;
        let is_orphan = looks_like_session_id(stem) && !all_live_ids.contains(stem);
        if (is_zero || is_orphan) && remove_file_counted(&path, report) {
            report.session_inputs_removed = report.session_inputs_removed.saturating_add(1);
        }
    }
}

fn sweep_stale_blob_tmp(
    blobs_dir: &Path,
    now: SystemTime,
    grace: Duration,
    report: &mut LegacyCleanupReport,
) {
    let Ok(shards) = fs::read_dir(blobs_dir) else {
        return;
    };
    for shard in shards.flatten() {
        let shard_path = shard.path();
        if !shard_path.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&shard_path) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !name.to_string_lossy().ends_with(".tmp") {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            if meta.is_file()
                && is_older_than(modified, now, grace)
                && remove_file_counted(&entry.path(), report)
            {
                report.stale_tmp_removed = report.stale_tmp_removed.saturating_add(1);
            }
        }
    }
}

/// Check whether automatic legacy cleanup is due for `(schema_version, app_version)`.
pub fn is_cleanup_due(home: &Path, app_version: &str) -> bool {
    let Some(state) = read_state(home) else {
        return true;
    };
    state.schema_version < LEGACY_CLEANUP_SCHEMA_VERSION || state.last_app_version != app_version
}

/// Run the cleanup pass synchronously if due (returns `Some(report)` when executed).
pub fn run_post_upgrade_cleanup_if_due(
    home: &Path,
    app_version: &str,
) -> Option<LegacyCleanupReport> {
    if !is_cleanup_due(home, app_version) {
        return None;
    }
    let report = run_cleanup_with_grace(home, ORPHAN_GRACE);
    write_state(
        home,
        &LegacyCleanupState {
            schema_version: LEGACY_CLEANUP_SCHEMA_VERSION,
            last_app_version: app_version.to_string(),
            last_run_ms: now_epoch_ms(),
            last_report: report.clone(),
        },
    );
    if report.removed_files > 0 || report.skipped_locked > 0 {
        tracing::info!(
            target: "jeikcode::legacy_cleanup",
            app_version,
            schema_version = LEGACY_CLEANUP_SCHEMA_VERSION,
            removed_files = report.removed_files,
            freed_bytes = report.freed_bytes,
            retired_removed = report.retired_removed,
            bashkw_removed = report.bashkw_removed,
            orphan_sidecars_removed = report.orphan_sidecars_removed,
            stale_tmp_removed = report.stale_tmp_removed,
            empty_artifact_dirs_removed = report.empty_artifact_dirs_removed,
            session_inputs_removed = report.session_inputs_removed,
            skipped_locked = report.skipped_locked,
            "post-upgrade legacy cleanup finished"
        );
    }
    Some(report)
}

fn sweep_aged_files_in_dir(
    dir: &Path,
    now: SystemTime,
    max_age: Duration,
    report: &mut LegacyCleanupReport,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if meta.is_file() {
            if is_older_than(modified, now, max_age) {
                let _ = remove_file_counted(&path, report);
            }
        } else if meta.is_dir() {
            if let Some((files, bytes)) = dir_stats_and_age_ok(&path, now, max_age) {
                if fs::remove_dir_all(&path).is_ok() {
                    report.removed_files = report.removed_files.saturating_add(files);
                    report.freed_bytes = report.freed_bytes.saturating_add(bytes);
                } else {
                    report.skipped_locked = report.skipped_locked.saturating_add(1);
                }
            }
        }
    }
}

fn sweep_partials_and_queues(
    home: &Path,
    now: SystemTime,
    grace: Duration,
    report: &mut LegacyCleanupReport,
) {
    if let Ok(entries) = fs::read_dir(home.join("session-partials")) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !name.to_string_lossy().ends_with(".tmp") {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                if meta.is_file()
                    && is_older_than(modified, now, grace)
                    && remove_file_counted(&entry.path(), report)
                {
                    report.stale_tmp_removed = report.stale_tmp_removed.saturating_add(1);
                }
            }
        }
    }
    if let Ok(entries) = fs::read_dir(home.join("state").join("queues")) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            if !is_older_than(modified, now, grace) {
                continue;
            }
            if name_str.ends_with(".tmp") {
                if remove_file_counted(&path, report) {
                    report.stale_tmp_removed = report.stale_tmp_removed.saturating_add(1);
                }
            } else if name_str.ends_with(".json") && !name_str.ends_with(".claimed.json") {
                let is_empty_queue = fs::read(&path)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                    .and_then(|val| {
                        val.get("items")
                            .and_then(|i| i.as_array())
                            .map(Vec::is_empty)
                    })
                    .unwrap_or(false);
                if is_empty_queue {
                    let _ = remove_file_counted(&path, report);
                }
            }
        }
    }
}

/// Execute the cleanup sweep immediately with an explicit orphan/temp grace window.
pub fn run_cleanup_with_grace(home: &Path, grace: Duration) -> LegacyCleanupReport {
    let now = SystemTime::now();
    let mut report = LegacyCleanupReport::default();
    sweep_retired_entries(home, now, &mut report);
    let all_live_ids = sweep_sessions_dir(&home.join("sessions"), now, grace, &mut report);
    sweep_session_inputs(
        &home.join("session-inputs"),
        &all_live_ids,
        now,
        grace,
        &mut report,
    );
    sweep_stale_blob_tmp(&home.join("data").join("blobs"), now, grace, &mut report);
    sweep_partials_and_queues(home, now, grace, &mut report);
    sweep_aged_files_in_dir(
        &home.join("session-compat"),
        now,
        STALE_CACHE_TTL,
        &mut report,
    );
    sweep_aged_files_in_dir(
        &home.join("eval").join("bundles"),
        now,
        STALE_CACHE_TTL,
        &mut report,
    );
    sweep_aged_files_in_dir(&home.join("image-cache"), now, STALE_CACHE_TTL, &mut report);
    sweep_aged_files_in_dir(&home.join(".legacy"), now, STALE_CACHE_TTL, &mut report);
    sweep_aged_files_in_dir(
        &home.join("notifications").join("bodies"),
        now,
        NOTIFICATION_BODY_TTL,
        &mut report,
    );
    for rel in ["staged", "cache/staged"] {
        let staged = home.join(rel);
        if staged.is_dir() && dir_stats_and_age_ok(&staged, now, STAGED_DOWNLOAD_TTL).is_some() {
            sweep_aged_files_in_dir(&staged, now, STAGED_DOWNLOAD_TTL, &mut report);
        }
    }
    sweep_aged_files_in_dir(&home.join("wire-dump"), now, STALE_CACHE_TTL, &mut report);
    for old_log in ["stderr.log", "stderr.log.old"] {
        let path = home.join(old_log);
        if let Ok(meta) = fs::metadata(&path) {
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            if meta.is_file() && is_older_than(modified, now, STALE_CACHE_TTL) {
                let _ = remove_file_counted(&path, &mut report);
            }
        }
    }
    // Remove superseded root `provider-capabilities.json` only after `cache/` holds the live copy.
    if home.join("cache").join("provider-capabilities.json").is_file() {
        let old_caps = home.join("provider-capabilities.json");
        if old_caps.is_file() {
            let _ = remove_file_counted(&old_caps, &mut report);
        }
    }
    // Safe no-op unless `state/` is completely empty.
    let _ = fs::remove_dir(home.join("state"));
    sweep_stale_lock_files(
        &home.join("data").join("locks"),
        now,
        STALE_CACHE_TTL,
        &mut report,
    );
    report
}

/// Remove aged 0-byte lock/lease files in `data/locks/` only when an exclusive non-blocking
/// probe lock succeeds, guaranteeing live session locks are never unlinked.
fn sweep_stale_lock_files(
    dir: &Path,
    now: SystemTime,
    grace: Duration,
    report: &mut LegacyCleanupReport,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let Some(fname) = name.to_str() else {
            continue;
        };
        let is_lock = fname.ends_with(".meta.lock")
            || fname.ends_with(".display.lock")
            || fname.ends_with(".lease");
        if !is_lock {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() || meta.len() > 0 {
            continue;
        }
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if !is_older_than(modified, now, grace) {
            continue;
        }
        if let Ok(file) = fs::OpenOptions::new().read(true).write(true).open(&path) {
            if fs2::FileExt::try_lock_exclusive(&file).is_ok() {
                let _ = fs2::FileExt::unlock(&file);
                drop(file);
                let _ = remove_file_counted(&path, report);
            }
        }
    }
}

/// Spawn the version-gated cleanup once per process on a detached background thread.
/// Never blocks daemon, CLI, or TUI startup.
pub fn spawn_post_upgrade_cleanup(home: PathBuf, app_version: &'static str) {
    if !is_cleanup_due(&home, app_version) {
        return;
    }
    if CLEANUP_SPAWNED.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("jeikcode-legacy-cleanup".into())
        .spawn(move || {
            std::thread::sleep(STARTUP_DELAY);
            let _ = run_post_upgrade_cleanup_if_due(&home, app_version);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_age(path: &Path, age: Duration) {
        let past = SystemTime::now() - age;
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_times(fs::FileTimes::new().set_modified(past))
            .unwrap();
    }

    #[test]
    fn cleanup_removes_retired_and_stale_orphans_while_preserving_live_data() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let old = Duration::from_secs(48 * 3600);

        // Protected files & live session
        fs::write(home.join("config.toml"), "default_provider = 'x'").unwrap();
        fs::create_dir_all(home.join("assets")).unwrap();
        fs::write(home.join("assets/icon.png"), b"png").unwrap();
        fs::create_dir_all(home.join("data")).unwrap();
        fs::write(home.join("data/keep.txt"), b"keep").unwrap();

        let bucket = home.join("sessions/proj1");
        fs::create_dir_all(&bucket).unwrap();
        let live_id = "11111111-1111-1111-1111-111111111111";
        let orphan_id = "22222222-2222-2222-2222-222222222222";
        let fresh_orphan_id = "33333333-3333-3333-3333-333333333333";

        fs::write(bucket.join(format!("{live_id}.meta")), b"{}").unwrap();
        fs::write(bucket.join(format!("{live_id}.meta.lock")), b"").unwrap();
        fs::write(bucket.join(format!("{live_id}.bashkw.json")), b"{}").unwrap();

        let orphan_lock = bucket.join(format!("{orphan_id}.lease"));
        fs::write(&orphan_lock, b"").unwrap();
        set_age(&orphan_lock, old);

        let orphan_trace = bucket.join(format!("{orphan_id}.trace.jsonl"));
        fs::write(&orphan_trace, b"{}").unwrap();
        set_age(&orphan_trace, old);

        // Recent orphan must survive the 24h grace window.
        let fresh_orphan = bucket.join(format!("{fresh_orphan_id}.lease"));
        fs::write(&fresh_orphan, b"").unwrap();

        // Empty artifact dir + stale tmp
        let empty_art = bucket.join(format!("{live_id}.artifacts"));
        fs::create_dir_all(&empty_art).unwrap();
        let stale_tmp = empty_art.join("abc.tmp");
        fs::write(&stale_tmp, b"tmp").unwrap();
        set_age(&stale_tmp, old);

        // Retired top-level files & dirs (keep active cache/models-dev.lock and draft .request.json)
        fs::write(home.join("builtin-tools.txt"), b"old").unwrap();
        fs::write(home.join("config_teachs.md"), b"old").unwrap();
        fs::create_dir_all(home.join("cache")).unwrap();
        fs::write(home.join("cache/models-dev.lock"), b"").unwrap();
        let draft_id = "44444444-4444-4444-4444-444444444444";
        let draft_req = bucket.join(format!("{draft_id}.request.json"));
        fs::write(&draft_req, b"{}").unwrap();
        set_age(&draft_req, old);
        let stale_catalog_tmp = home.join("sessions/.catalog-index.tmp-9999");
        fs::write(&stale_catalog_tmp, b"tmp").unwrap();
        set_age(&stale_catalog_tmp, old);
        fs::create_dir_all(home.join("session-partials")).unwrap();
        let stale_part_tmp = home.join("session-partials/.abc.partial.json.1.0.tmp");
        fs::write(&stale_part_tmp, b"tmp").unwrap();
        set_age(&stale_part_tmp, old);
        fs::create_dir_all(home.join("state/queues")).unwrap();
        let empty_queue = home.join("state/queues/q1.json");
        fs::write(&empty_queue, br#"{"revision":3,"items":[]}"#).unwrap();
        set_age(&empty_queue, old);
        fs::create_dir_all(home.join("logs")).unwrap();
        fs::write(home.join("logs/atomcode.log"), b"log").unwrap();
        fs::create_dir_all(home.join("backups")).unwrap();
        let backup_file = home.join("backups/old.snapshot");
        fs::write(&backup_file, b"snap").unwrap();
        set_age(&backup_file, old);

        // session-inputs: old zero-byte + old orphan + live
        fs::create_dir_all(home.join("session-inputs")).unwrap();
        let zero_in = home.join(format!("session-inputs/{live_id}.json"));
        fs::write(&zero_in, b"").unwrap();
        set_age(&zero_in, old);
        let orphan_in = home.join(format!("session-inputs/{orphan_id}.json"));
        fs::write(&orphan_in, b"{}").unwrap();
        set_age(&orphan_in, old);

        let report = run_post_upgrade_cleanup_if_due(home, "7.8.0").expect("due on first run");
        assert!(report.retired_removed >= 4);
        assert_eq!(report.bashkw_removed, 1);
        assert_eq!(report.orphan_sidecars_removed, 2);
        assert_eq!(report.stale_tmp_removed, 3);
        assert_eq!(report.empty_artifact_dirs_removed, 1);
        assert_eq!(report.session_inputs_removed, 2);

        // Live & protected survived
        assert!(home.join("config.toml").exists());
        assert!(home.join("cache/models-dev.lock").exists());
        assert!(home.join("assets/icon.png").exists());
        assert!(home.join("data/keep.txt").exists());
        assert!(bucket.join(format!("{live_id}.meta")).exists());
        assert!(bucket.join(format!("{live_id}.meta.lock")).exists());
        assert!(fresh_orphan.exists());
        assert!(draft_req.exists());

        // Retired & old orphans removed
        assert!(!home.join("builtin-tools.txt").exists());
        assert!(!home.join("config_teachs.md").exists());
        assert!(!stale_catalog_tmp.exists());
        assert!(!stale_part_tmp.exists());
        assert!(!empty_queue.exists());
        assert!(!home.join("logs/atomcode.log").exists());
        assert!(!home.join("backups").exists());
        assert!(!bucket.join(format!("{live_id}.bashkw.json")).exists());
        assert!(!orphan_lock.exists());
        assert!(!orphan_trace.exists());
        assert!(!empty_art.exists());
        assert!(!zero_in.exists());
        assert!(!orphan_in.exists());

        // Same version skips re-run; version bump re-runs automatically.
        assert!(run_post_upgrade_cleanup_if_due(home, "7.8.0").is_none());
        assert!(run_post_upgrade_cleanup_if_due(home, "7.8.1").is_some());
    }
}
