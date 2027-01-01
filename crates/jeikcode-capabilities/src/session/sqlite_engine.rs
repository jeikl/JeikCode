//! Stage 5A high-concurrency sharded SQLite engine (`data/catalog.db` + `data/shards/sessions-XX.db`).
//!
//! Architecture:
//! - Control plane (`data/catalog.db`): global session directory, `sessions_fts` (`trigram`,
//!   external content backed by integer `doc_id`), `session_leases` with monotonic fencing
//!   `lease_epoch`, and `kv_state` (including locked `shard_count`).
//! - Sharded data plane (`data/shards/sessions-00..XX.db`, auto-sized by effective RAM to
//!   `1 | 4 | 8` shards; configurable via `JEIKCODE_SQLITE_SHARDS` to `1 | 4 | 8 | 16` before
//!   initial creation and locked afterward).
//! - Each database file owns exactly 1 dedicated OS writer thread (`BEGIN IMMEDIATE`, strong ACK
//!   for committed mutations, 8 ms group commit for streaming checkpoints) and a bounded
//!   `SQLITE_OPEN_READ_ONLY` read pool whose scoped closures prevent checkpoint starvation.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension as _, Transaction, TransactionBehavior,
};

use super::now_ms;

/// Default fallback shard count when effective RAM cannot be determined.
pub const DEFAULT_SHARD_COUNT: usize = 8;
pub const ALLOWED_SHARD_COUNTS: &[usize] = &[1, 4, 8, 16];
pub const SQLITE_ENGINE_SCHEMA_VERSION: u32 = 7;
pub const WAL_WARN_BYTES: u64 = 128 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;
const LOW_RAM_SHARD_THRESHOLD: u64 = 512 * MIB;
const MID_RAM_SHARD_THRESHOLD: u64 = 4 * GIB;
const MMAP_MIN_RAM_THRESHOLD: u64 = 4 * GIB;
const STREAM_GROUP_WINDOW: Duration = Duration::from_millis(8);
const WRITER_QUEUE_CAPACITY: usize = 512;
const DEFAULT_READ_POOL_SIZE: usize = 2;

static SHARED_ENGINES: OnceLock<Mutex<HashMap<PathBuf, Arc<ShardedSqliteEngine>>>> =
    OnceLock::new();

/// Non-blocking `PRAGMA shrink_memory` across all cached sharded SQLite engines.
/// Only touches already-open shard slots (never wakes cold shards).
pub fn shrink_memory_shared_engines() {
    let Some(cache) = SHARED_ENGINES.get() else {
        return;
    };
    let Ok(guard) = cache.try_lock() else {
        return;
    };
    for engine in guard.values() {
        engine.catalog.try_shrink_memory();
        for slot in &engine.shards {
            if let Ok(open_guard) = slot.state.try_lock() {
                if let Some(open) = open_guard.as_ref() {
                    open.handle.try_shrink_memory();
                }
            }
        }
    }
}

/// Close idle shard handles across all cached sharded SQLite engines without
/// touching cold slots or blocking foreground requests.
pub fn evict_idle_shared_engines(ttl: std::time::Duration) -> usize {
    let Some(cache) = SHARED_ENGINES.get() else {
        return 0;
    };
    let Ok(guard) = cache.try_lock() else {
        return 0;
    };
    let mut evicted = 0usize;
    for engine in guard.values() {
        evicted = evicted.saturating_add(engine.evict_idle_shards(ttl));
    }
    evicted
}

/// Non-blocking idle `PRAGMA wal_checkpoint(PASSIVE)` for any already-open shard/catalog
/// whose `-wal` file reached `min_wal_bytes`. Never waits on foreground readers or writers.
pub fn passive_checkpoint_shared_engines(min_wal_bytes: u64) {
    let Some(cache) = SHARED_ENGINES.get() else {
        return;
    };
    let Ok(guard) = cache.try_lock() else {
        return;
    };
    for engine in guard.values() {
        engine.catalog.try_passive_checkpoint_wal(min_wal_bytes);
        for slot in &engine.shards {
            if let Ok(open_guard) = slot.state.try_lock() {
                if let Some(open) = open_guard.as_ref() {
                    open.handle.try_passive_checkpoint_wal(min_wal_bytes);
                }
            }
        }
    }
}

/// Non-blocking summary of open shared SQLite shard engines, shard/WAL disk sizes,
/// and live `sqlite3_db_status` reader cache memory.
pub fn shared_engines_stats() -> serde_json::Value {
    let Some(map) = SHARED_ENGINES.get() else {
        return serde_json::json!({ "count": 0 });
    };
    let Ok(guard) = map.try_lock() else {
        return serde_json::json!({ "contended": true });
    };
    fn reader_db_status_bytes(handle: &DbHandle) -> (usize, u64, u64, u64) {
        let Ok(pool) = handle.readers.try_lock() else {
            return (0, 0, 0, 0);
        };
        let mut cache_used: u64 = 0;
        let mut schema_used: u64 = 0;
        let mut stmt_used: u64 = 0;
        for conn in &pool.conns {
            let mut cur: std::ffi::c_int = 0;
            let mut hi: std::ffi::c_int = 0;
            unsafe {
                let h = conn.handle();
                if rusqlite::ffi::sqlite3_db_status(
                    h,
                    rusqlite::ffi::SQLITE_DBSTATUS_CACHE_USED,
                    &mut cur,
                    &mut hi,
                    0,
                ) == rusqlite::ffi::SQLITE_OK
                {
                    cache_used = cache_used.saturating_add(cur.max(0) as u64);
                }
                if rusqlite::ffi::sqlite3_db_status(
                    h,
                    rusqlite::ffi::SQLITE_DBSTATUS_SCHEMA_USED,
                    &mut cur,
                    &mut hi,
                    0,
                ) == rusqlite::ffi::SQLITE_OK
                {
                    schema_used = schema_used.saturating_add(cur.max(0) as u64);
                }
                if rusqlite::ffi::sqlite3_db_status(
                    h,
                    rusqlite::ffi::SQLITE_DBSTATUS_STMT_USED,
                    &mut cur,
                    &mut hi,
                    0,
                ) == rusqlite::ffi::SQLITE_OK
                {
                    stmt_used = stmt_used.saturating_add(cur.max(0) as u64);
                }
            }
        }
        (pool.conns.len(), cache_used, schema_used, stmt_used)
    }

    let mut engines = Vec::with_capacity(guard.len());
    for engine in guard.values() {
        let mut total_db_bytes: u64 = 0;
        let mut total_wal_bytes: u64 = 0;
        let mut max_wal_bytes: u64 = 0;
        let (cat_conns, cat_cache, cat_schema, cat_stmt) = reader_db_status_bytes(&engine.catalog);
        let mut total_reader_conns: usize = cat_conns;
        let mut total_reader_cache_bytes: u64 = cat_cache;
        let mut total_reader_schema_bytes: u64 = cat_schema;
        let mut total_reader_stmt_bytes: u64 = cat_stmt;
        let mut shard_files = Vec::with_capacity(engine.shard_count);
        let mut open_shard_count: usize = 0;
        for idx in 0..engine.shard_count {
            let db_path = engine
                .data_dir
                .join("shards")
                .join(format!("sessions-{idx:02}.db"));
            let wal_path = db_path.with_extension("db-wal");
            let db_bytes = fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
            let wal_bytes = fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
            total_db_bytes = total_db_bytes.saturating_add(db_bytes);
            total_wal_bytes = total_wal_bytes.saturating_add(wal_bytes);
            if wal_bytes > max_wal_bytes {
                max_wal_bytes = wal_bytes;
            }
            let (rc, r_cache, r_schema, r_stmt) = match engine.shards[idx].state.try_lock() {
                Ok(open_guard) => match open_guard.as_ref() {
                    Some(open) => {
                        open_shard_count += 1;
                        reader_db_status_bytes(&open.handle)
                    }
                    None => (0, 0, 0, 0),
                },
                Err(_) => (0, 0, 0, 0),
            };
            total_reader_conns = total_reader_conns.saturating_add(rc);
            total_reader_cache_bytes = total_reader_cache_bytes.saturating_add(r_cache);
            total_reader_schema_bytes = total_reader_schema_bytes.saturating_add(r_schema);
            total_reader_stmt_bytes = total_reader_stmt_bytes.saturating_add(r_stmt);
            if wal_bytes >= 1024 * 1024 {
                shard_files.push(serde_json::json!({
                    "shard": idx,
                    "db_bytes": db_bytes,
                    "wal_bytes": wal_bytes,
                    "reader_cache_used_bytes": r_cache,
                }));
            }
        }
        engines.push(serde_json::json!({
            "shard_count": engine.shard_count,
            "open_shard_count": open_shard_count,
            "total_db_bytes": total_db_bytes,
            "total_wal_bytes": total_wal_bytes,
            "max_wal_bytes": max_wal_bytes,
            "total_reader_conns": total_reader_conns,
            "total_reader_cache_used_bytes": total_reader_cache_bytes,
            "total_reader_schema_used_bytes": total_reader_schema_bytes,
            "total_reader_stmt_used_bytes": total_reader_stmt_bytes,
            "hot_wal_shards": shard_files,
        }));
    }
    let (sqlite_mem_used, sqlite_mem_highwater) = unsafe {
        (
            rusqlite::ffi::sqlite3_memory_used().max(0) as u64,
            rusqlite::ffi::sqlite3_memory_highwater(0).max(0) as u64,
        )
    };
    serde_json::json!({
        "count": guard.len(),
        "sqlite_memory_used_bytes": sqlite_mem_used,
        "sqlite_memory_highwater_bytes": sqlite_mem_highwater,
        "engines": engines,
    })
}

/// Active storage backend selected at startup (`legacy` until Stage 5C cutover completes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageEngineMode {
    Legacy,
    Sqlite,
}

/// WAL commit durability mode (`NORMAL` default; `FULL` optional for power-loss safety).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncDurability {
    Normal,
    Full,
}

impl SyncDurability {
    pub fn from_env() -> Self {
        match std::env::var("JEIKCODE_SQLITE_SYNCHRONOUS")
            .ok()
            .as_deref()
            .map(str::trim)
        {
            Some(v) if v.eq_ignore_ascii_case("full") => Self::Full,
            _ => Self::Normal,
        }
    }

    fn pragma_sql(self) -> &'static str {
        match self {
            Self::Normal => "PRAGMA synchronous = NORMAL;",
            Self::Full => "PRAGMA synchronous = FULL;",
        }
    }
}

/// Determine the active engine mode for `home` without ever splitting writes across engines.
pub fn active_storage_engine_mode(home: &Path) -> StorageEngineMode {
    if let Ok(raw) = std::env::var("JEIKCODE_STORAGE_ENGINE") {
        let lower = raw.trim().to_ascii_lowercase();
        if lower == "sqlite" {
            return StorageEngineMode::Sqlite;
        }
        if lower == "legacy" {
            return StorageEngineMode::Legacy;
        }
    }
    let marker = home.join("data").join("new_session_done");
    if let Ok(bytes) = fs::read(&marker) {
        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            if val.get("done").and_then(|v| v.as_bool()) == Some(true) {
                return StorageEngineMode::Sqlite;
            }
        }
    }
    StorageEngineMode::Legacy
}

/// Parse requested shard count from `JEIKCODE_SQLITE_SHARDS`, falling back to
/// [`recommended_shard_count`] when unset or invalid.
pub fn parse_requested_shard_count() -> Option<usize> {
    let raw = std::env::var("JEIKCODE_SQLITE_SHARDS").ok()?;
    let n = raw.trim().parse::<usize>().ok()?;
    ALLOWED_SHARD_COUNTS.contains(&n).then_some(n)
}

fn recommended_shard_count_for(total_bytes: Option<u64>) -> usize {
    match total_bytes {
        Some(bytes) if bytes < LOW_RAM_SHARD_THRESHOLD => 1,
        Some(bytes) if bytes <= MID_RAM_SHARD_THRESHOLD => 4,
        Some(_) | None => DEFAULT_SHARD_COUNT,
    }
}

/// Auto-select initial shard count (`1 | 4 | 8`) from effective host/container memory:
/// `< 512 MiB` -> `1`, `512 MiB..=3 GiB` -> `4`, `> 3 GiB` (or unknown) -> `8`.
pub fn recommended_shard_count() -> usize {
    recommended_shard_count_for(crate::sys_mem::detect_effective_memory_bytes())
}

/// Deterministic FNV-1a 64-bit hash mapping `session_id` to a fixed shard index.
pub fn shard_index_for(session_id: &str, shard_count: usize) -> usize {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in session_id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    (hash as usize) % shard_count.max(1)
}

/// Resolve `(data_dir, project_bucket)` when `bucket_root` sits under `<home>/sessions/<bucket>`
/// and SQLite mode is active with an initialized `data/catalog.db`.
pub fn sqlite_context_for_bucket(bucket_root: &Path) -> Option<(PathBuf, String)> {
    let sessions_dir = bucket_root.parent()?;
    if sessions_dir.file_name()?.to_str()? != "sessions" {
        return None;
    }
    let home = sessions_dir.parent()?;
    if active_storage_engine_mode(home) != StorageEngineMode::Sqlite {
        return None;
    }
    let data_dir = home.join("data");
    if !data_dir.join("catalog.db").exists() {
        return None;
    }
    let bucket = bucket_root.file_name()?.to_str()?.to_string();
    if bucket.is_empty() {
        return None;
    }
    Some((data_dir, bucket))
}

/// Resolve `data_dir` when `sessions_root` is `<home>/sessions` and SQLite mode is active.
pub fn sqlite_data_dir_for_sessions_root(sessions_root: &Path) -> Option<PathBuf> {
    if sessions_root.file_name()?.to_str()? != "sessions" {
        return None;
    }
    sqlite_data_dir_for_home(sessions_root.parent()?)
}

/// Resolve `data_dir` for any `<home>/<dir>` (`session-inputs`, `session-partials`, etc.)
/// when SQLite mode is active with an initialized `data/catalog.db`.
pub fn sqlite_data_dir_for_home(home: &Path) -> Option<PathBuf> {
    if active_storage_engine_mode(home) != StorageEngineMode::Sqlite {
        return None;
    }
    let data_dir = home.join("data");
    data_dir.join("catalog.db").exists().then_some(data_dir)
}

/// Advisory lock file path kept inside `data/locks/` in SQLite mode so `sessions/` stays empty.
pub fn sqlite_lock_path(data_dir: &Path, bucket: &str, id: &str, suffix: &str) -> PathBuf {
    data_dir
        .join("locks")
        .join(format!("{bucket}__{id}.{suffix}"))
}

/// Map a legacy bucket file path (`<root>/<id>.<suffix>`) to its `session_docs` `doc_kind`.
pub fn doc_kind_for_session_path(root: &Path, path: &Path) -> Option<(String, &'static str)> {
    if path.parent() != Some(root) {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    const MAP: &[(&str, &str)] = &[
        (".display.meta.json", "display_meta"),
        (".display.idx.jsonl", "display_index"),
        (".display.jsonl", "display_log"),
        (".pending_permission.json", "pending_permission"),
        (".snapshot.inflight", "snapshot_inflight"),
        (".rewind.txn.json", "rewind_txn"),
        (".rewind.json", "rewind"),
        (".precompact.json", "precompact"),
        (".request.json", "request"),
        (".images.json", "images"),
        (".tasks.json", "tasks"),
        (".ui.json", "presentation"),
        (".jsonl", "transcript"),
        (".todo", "todo"),
        (".snapshot", "snapshot"),
        (".meta", "meta"),
    ];
    for &(suffix, kind) in MAP {
        if let Some(stem) = name.strip_suffix(suffix) {
            if !stem.is_empty() && !stem.starts_with('.') {
                return Some((stem.to_string(), kind));
            }
        }
    }
    None
}

fn io_err(err: impl ToString) -> io::Error {
    io::Error::other(err.to_string())
}

fn is_likely_network_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s.starts_with("\\\\") || s.starts_with("//")
}

fn mmap_pragma_sql_for(is_windows: bool, total_bytes: Option<u64>) -> &'static str {
    // Disable mmap on Windows so WAL readers never observe stale mapped views or hold
    // section locks during Stage 5C rollback renames, and on POSIX systems with <= 4 GiB
    // effective RAM to avoid mapping shard DBs into `RssFile` on routers, NAS boxes, and
    // small containers/VPS hosts.
    if is_windows || matches!(total_bytes, Some(bytes) if bytes <= MMAP_MIN_RAM_THRESHOLD) {
        "PRAGMA mmap_size = 0;"
    } else {
        "PRAGMA mmap_size = 268435456;"
    }
}

fn mmap_pragma_sql() -> &'static str {
    mmap_pragma_sql_for(
        cfg!(windows),
        crate::sys_mem::detect_effective_memory_bytes(),
    )
}

pub(crate) const CATALOG_FTS_TRIGGERS_SQL: &str = "
CREATE TRIGGER IF NOT EXISTS sessions_ai AFTER INSERT ON sessions BEGIN
    INSERT INTO sessions_fts(rowid, name, working_dir)
    VALUES (new.doc_id, new.name, new.working_dir);
END;
CREATE TRIGGER IF NOT EXISTS sessions_ad AFTER DELETE ON sessions BEGIN
    INSERT INTO sessions_fts(sessions_fts, rowid, name, working_dir)
    VALUES ('delete', old.doc_id, old.name, old.working_dir);
END;
CREATE TRIGGER IF NOT EXISTS sessions_au AFTER UPDATE OF name, working_dir ON sessions BEGIN
    INSERT INTO sessions_fts(sessions_fts, rowid, name, working_dir)
    VALUES ('delete', old.doc_id, old.name, old.working_dir);
    INSERT INTO sessions_fts(rowid, name, working_dir)
    VALUES (new.doc_id, new.name, new.working_dir);
END;";

const DROP_CATALOG_FTS_TRIGGERS_SQL: &str = "
DROP TRIGGER IF EXISTS sessions_ai;
DROP TRIGGER IF EXISTS sessions_ad;
DROP TRIGGER IF EXISTS sessions_au;";

pub(crate) const SHARD_FTS_TRIGGERS_SQL: &str = "
CREATE TRIGGER IF NOT EXISTS timeline_ai AFTER INSERT ON timeline_items BEGIN
    INSERT INTO timeline_fts(
        rowid, content_text, reasoning_text, tool_name, tool_args_idx, tool_output_idx
    ) VALUES (
        new.doc_id, new.content_text, COALESCE(new.reasoning_text, ''),
        COALESCE(new.tool_name, ''), COALESCE(new.tool_args_idx, ''),
        COALESCE(new.tool_output_idx, '')
    );
END;
CREATE TRIGGER IF NOT EXISTS timeline_ad AFTER DELETE ON timeline_items BEGIN
    INSERT INTO timeline_fts(
        timeline_fts, rowid, content_text, reasoning_text, tool_name,
        tool_args_idx, tool_output_idx
    ) VALUES (
        'delete', old.doc_id, old.content_text, COALESCE(old.reasoning_text, ''),
        COALESCE(old.tool_name, ''), COALESCE(old.tool_args_idx, ''),
        COALESCE(old.tool_output_idx, '')
    );
END;
CREATE TRIGGER IF NOT EXISTS timeline_au AFTER UPDATE OF
    content_text, reasoning_text, tool_name, tool_args_idx, tool_output_idx
    ON timeline_items
BEGIN
    INSERT INTO timeline_fts(
        timeline_fts, rowid, content_text, reasoning_text, tool_name,
        tool_args_idx, tool_output_idx
    ) VALUES (
        'delete', old.doc_id, old.content_text, COALESCE(old.reasoning_text, ''),
        COALESCE(old.tool_name, ''), COALESCE(old.tool_args_idx, ''),
        COALESCE(old.tool_output_idx, '')
    );
    INSERT INTO timeline_fts(
        rowid, content_text, reasoning_text, tool_name, tool_args_idx, tool_output_idx
    ) VALUES (
        new.doc_id, new.content_text, COALESCE(new.reasoning_text, ''),
        COALESCE(new.tool_name, ''), COALESCE(new.tool_args_idx, ''),
        COALESCE(new.tool_output_idx, '')
    );
END;";

const DROP_SHARD_FTS_TRIGGERS_SQL: &str = "
DROP TRIGGER IF EXISTS timeline_ai;
DROP TRIGGER IF EXISTS timeline_ad;
DROP TRIGGER IF EXISTS timeline_au;";

/// Dynamically budget per-shard SQLite page cache for isolated staging bulk load
/// across any configured `shard_count` (`1 | 4 | 8 | 16`) and host RAM.
pub(crate) fn staging_cache_kib_per_shard(shard_count: usize) -> i64 {
    let effective_ram = crate::sys_mem::detect_effective_memory_bytes().unwrap_or(4 * GIB);
    let total_budget_bytes = (effective_ram / 32).clamp(16 * MIB, 256 * MIB);
    let per_shard_bytes = (total_budget_bytes / shard_count.max(1) as u64).clamp(4 * MIB, 64 * MIB);
    (per_shard_bytes / 1024) as i64
}

fn configure_staging_conn(conn: &Connection, cache_kib: i64) -> io::Result<()> {
    conn.execute_batch(&format!(
        "PRAGMA auto_vacuum = INCREMENTAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;
         PRAGMA temp_store = MEMORY;
         PRAGMA locking_mode = EXCLUSIVE;
         PRAGMA journal_mode = OFF;
         PRAGMA synchronous = OFF;
         PRAGMA cache_size = -{cache_kib};"
    ))
    .map_err(io_err)
}

fn finalize_staging_conn(
    conn: &Connection,
    fts_rebuild_sql: &str,
    triggers_sql: &str,
    durability: SyncDurability,
) -> io::Result<()> {
    conn.execute_batch(fts_rebuild_sql).map_err(io_err)?;
    conn.execute_batch(triggers_sql).map_err(io_err)?;
    conn.execute_batch(
        "PRAGMA locking_mode = NORMAL;
         PRAGMA journal_mode = WAL;
         PRAGMA cache_size = -2048;
         PRAGMA wal_autocheckpoint = 500;
         PRAGMA journal_size_limit = 67108864;",
    )
    .map_err(io_err)?;
    conn.execute_batch(mmap_pragma_sql()).map_err(io_err)?;
    conn.execute_batch(durability.pragma_sql())
        .map_err(io_err)?;
    let msg: String = conn
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .map_err(io_err)?;
    if !msg.eq_ignore_ascii_case("ok") {
        return Err(io_err(format!("quick_check failed: {msg}")));
    }
    conn.execute_batch(
        "PRAGMA wal_checkpoint(TRUNCATE);
         PRAGMA optimize;",
    )
    .map_err(io_err)?;
    Ok(())
}

/// Step `PRAGMA incremental_vacuum(max_pages)` until all returned rows are consumed.
///
/// `rusqlite::Connection::execute_batch` calls `sqlite3_step` only once per statement,
/// which frees at most one page per `PRAGMA incremental_vacuum(N)` call instead of `N`.
pub(crate) fn run_incremental_vacuum(conn: &Connection, max_pages: u32) -> rusqlite::Result<usize> {
    let pages = max_pages.max(1);
    let sql = format!("PRAGMA incremental_vacuum({pages});");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut freed = 0usize;
    while rows.next()?.is_some() {
        freed += 1;
    }
    Ok(freed)
}

/// Open an isolated staging `catalog.db` with bulk-load PRAGMAs and FTS triggers deferred.
pub(crate) fn open_staging_catalog_conn(
    path: &Path,
    shard_count: usize,
    cache_kib: i64,
) -> io::Result<Connection> {
    if !ALLOWED_SHARD_COUNTS.contains(&shard_count) {
        return Err(io_err(format!(
            "invalid shard_count {shard_count}; expected one of {ALLOWED_SHARD_COUNTS:?}"
        )));
    }
    let mut conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(io_err)?;
    configure_staging_conn(&conn, cache_kib)?;
    migrate_catalog(&mut conn)?;
    let ts = now_ms().max(0);
    conn.execute(
        "INSERT INTO kv_state (namespace, key, value_json, updated_at_ms)
         VALUES ('app', 'shard_count', ?1, ?2)
         ON CONFLICT(namespace, key) DO UPDATE SET value_json = excluded.value_json",
        params![shard_count.to_string(), ts],
    )
    .map_err(io_err)?;
    conn.execute_batch(DROP_CATALOG_FTS_TRIGGERS_SQL)
        .map_err(io_err)?;
    Ok(conn)
}

/// Open an isolated staging shard DB with bulk-load PRAGMAs and FTS triggers deferred.
pub(crate) fn open_staging_shard_conn(path: &Path, cache_kib: i64) -> io::Result<Connection> {
    let mut conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(io_err)?;
    configure_staging_conn(&conn, cache_kib)?;
    migrate_shard(&mut conn)?;
    conn.execute_batch(DROP_SHARD_FTS_TRIGGERS_SQL)
        .map_err(io_err)?;
    Ok(conn)
}

/// Rebuild `sessions_fts`, restore triggers and production WAL PRAGMAs, verify `quick_check`,
/// and truncate the WAL cleanly on a staging `catalog.db`.
pub(crate) fn finalize_staging_catalog_conn(
    conn: &Connection,
    durability: SyncDurability,
) -> io::Result<()> {
    finalize_staging_conn(
        conn,
        "INSERT INTO sessions_fts(sessions_fts) VALUES('rebuild');",
        CATALOG_FTS_TRIGGERS_SQL,
        durability,
    )
}

/// Rebuild `timeline_fts`, restore triggers and production WAL PRAGMAs, verify `quick_check`,
/// and truncate the WAL cleanly on a staging shard DB.
pub(crate) fn finalize_staging_shard_conn(
    conn: &Connection,
    durability: SyncDurability,
) -> io::Result<()> {
    finalize_staging_conn(
        conn,
        "INSERT INTO timeline_fts(timeline_fts) VALUES('rebuild');",
        SHARD_FTS_TRIGGERS_SQL,
        durability,
    )
}

fn configure_writer_conn(conn: &Connection, durability: SyncDurability) -> io::Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA auto_vacuum = INCREMENTAL;
         PRAGMA busy_timeout = 5000;
         PRAGMA foreign_keys = ON;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -2048;
         PRAGMA wal_autocheckpoint = 500;
         PRAGMA journal_size_limit = 67108864;",
    )
    .map_err(io_err)?;
    conn.execute_batch(mmap_pragma_sql()).map_err(io_err)?;
    conn.execute_batch(durability.pragma_sql())
        .map_err(io_err)?;
    Ok(())
}

fn configure_reader_conn(conn: &Connection) -> io::Result<()> {
    conn.execute_batch(
        "PRAGMA busy_timeout = 5000;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -1024;",
    )
    .map_err(io_err)?;
    conn.execute_batch(mmap_pragma_sql()).map_err(io_err)
}

/// Normalize Windows drive-letter / UNC paths (strip `\\?\`, convert `/` -> `\`, drop trailing `\`)
/// while leaving POSIX paths untouched so `catalog.db` rows and `sessions_fts` stay consistent.
pub fn normalize_catalog_working_dir(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .or_else(|| trimmed.strip_prefix(r"\\?\").map(str::to_string))
        .unwrap_or_else(|| trimmed.to_string());
    let bytes = stripped.as_bytes();
    let is_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\');
    let is_unc = stripped.starts_with(r"\\");
    if !is_drive && !is_unc {
        return stripped;
    }
    let mut out = stripped.replace('/', r"\");
    while out.len() > 3 && out.ends_with('\\') {
        out.pop();
    }
    out
}

fn migrate_catalog(conn: &mut Connection) -> io::Result<()> {
    let version: u32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(io_err)?;
    if version >= SQLITE_ENGINE_SCHEMA_VERSION {
        return Ok(());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(io_err)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS sessions (
             doc_id          INTEGER PRIMARY KEY AUTOINCREMENT,
             id              TEXT NOT NULL UNIQUE,
             shard_id        INTEGER NOT NULL,
             project_bucket  TEXT NOT NULL,
             working_dir     TEXT NOT NULL,
             name            TEXT NOT NULL,
             origin          TEXT NOT NULL DEFAULT 'manual',
             protocol_key    TEXT,
             parent_id       TEXT,
             parent_call_id  TEXT,
             preferred_model TEXT,
             approval_mode   TEXT,
             turn_count      INTEGER NOT NULL DEFAULT 0,
             message_count   INTEGER NOT NULL DEFAULT 0,
             has_error       INTEGER NOT NULL DEFAULT 0,
             generation      INTEGER NOT NULL DEFAULT 1,
             created_at_ms   INTEGER NOT NULL,
             last_sent_at_ms INTEGER NOT NULL,
             updated_at_ms   INTEGER NOT NULL,
             deleted_at_ms   INTEGER
         ) STRICT;
         CREATE INDEX IF NOT EXISTS idx_cat_visible
             ON sessions(project_bucket, updated_at_ms DESC, id)
             WHERE deleted_at_ms IS NULL AND origin NOT IN ('scheduled', 'subagent')
               AND parent_id IS NULL;
         CREATE INDEX IF NOT EXISTS idx_cat_bucket_sent
             ON sessions(project_bucket, last_sent_at_ms DESC, id)
             WHERE deleted_at_ms IS NULL;
         CREATE INDEX IF NOT EXISTS idx_cat_created
             ON sessions(created_at_ms DESC, id)
             WHERE deleted_at_ms IS NULL;
         CREATE INDEX IF NOT EXISTS idx_cat_updated
             ON sessions(updated_at_ms DESC, id)
             WHERE deleted_at_ms IS NULL;
         CREATE INDEX IF NOT EXISTS idx_cat_title
             ON sessions(name COLLATE NOCASE, id)
             WHERE deleted_at_ms IS NULL;
         CREATE INDEX IF NOT EXISTS idx_cat_workdir
             ON sessions(working_dir, updated_at_ms DESC)
             WHERE deleted_at_ms IS NULL;
         CREATE INDEX IF NOT EXISTS idx_cat_origin_time
             ON sessions(origin, updated_at_ms DESC)
             WHERE deleted_at_ms IS NULL;
         CREATE INDEX IF NOT EXISTS idx_cat_proto
             ON sessions(protocol_key)
             WHERE protocol_key IS NOT NULL AND deleted_at_ms IS NULL;
         CREATE INDEX IF NOT EXISTS idx_cat_parent
             ON sessions(parent_id, origin, created_at_ms)
             WHERE parent_id IS NOT NULL AND deleted_at_ms IS NULL;

         CREATE VIRTUAL TABLE IF NOT EXISTS sessions_fts USING fts5(
             name,
             working_dir,
             content='sessions',
             content_rowid='doc_id',
             tokenize='trigram'
         );

         CREATE TABLE IF NOT EXISTS session_leases (
             session_id      TEXT PRIMARY KEY,
             owner_pid       INTEGER NOT NULL,
             instance_id     TEXT NOT NULL,
             lease_epoch     INTEGER NOT NULL,
             acquired_at_ms  INTEGER NOT NULL,
             heartbeat_at_ms INTEGER NOT NULL
         ) STRICT;

         CREATE TABLE IF NOT EXISTS kv_state (
             namespace     TEXT NOT NULL,
             key           TEXT NOT NULL,
             value_json    TEXT NOT NULL,
             updated_at_ms INTEGER NOT NULL,
             PRIMARY KEY (namespace, key)
         ) STRICT, WITHOUT ROWID;",
    )
    .map_err(io_err)?;
    tx.execute_batch(CATALOG_FTS_TRIGGERS_SQL).map_err(io_err)?;
    if version < 3 {
        let rows: Vec<(String, String)> = {
            let mut stmt = tx
                .prepare("SELECT id, working_dir FROM sessions")
                .map_err(io_err)?;
            let out = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(io_err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(io_err)?;
            out
        };
        for (id, raw_dir) in rows {
            let normalized = normalize_catalog_working_dir(&raw_dir);
            if normalized != raw_dir {
                tx.execute(
                    "UPDATE sessions SET working_dir = ?2 WHERE id = ?1",
                    params![id, normalized],
                )
                .map_err(io_err)?;
            }
        }
        tx.execute_batch("PRAGMA user_version = 3;")
            .map_err(io_err)?;
    }
    if version < 4 {
        tx.execute_batch("PRAGMA user_version = 4;")
            .map_err(io_err)?;
    }
    if version < 5 {
        tx.execute_batch("PRAGMA user_version = 5;")
            .map_err(io_err)?;
    }
    if version < 6 {
        tx.execute_batch("PRAGMA user_version = 6;")
            .map_err(io_err)?;
    }
    if version < 7 {
        tx.execute_batch("PRAGMA user_version = 7;")
            .map_err(io_err)?;
    }
    tx.commit().map_err(io_err)?;
    if version > 0 {
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
    Ok(())
}

fn table_uses_without_rowid(tx: &Transaction<'_>, table: &str) -> io::Result<bool> {
    let sql: Option<String> = tx
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![table],
            |row| row.get(0),
        )
        .optional()
        .map_err(io_err)?;
    Ok(sql.is_some_and(|s| s.to_ascii_uppercase().contains("WITHOUT ROWID")))
}

fn migrate_shard(conn: &mut Connection) -> io::Result<()> {
    let version: u32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(io_err)?;
    if version >= SQLITE_ENGINE_SCHEMA_VERSION {
        return Ok(());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(io_err)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS session_heads (
             id              TEXT PRIMARY KEY,
             generation      INTEGER NOT NULL DEFAULT 1,
             next_seq        INTEGER NOT NULL DEFAULT 1,
             cache_epoch     INTEGER NOT NULL DEFAULT 0,
             turn_counter    INTEGER NOT NULL DEFAULT 0,
             request_counter INTEGER NOT NULL DEFAULT 0,
             meta_json       TEXT NOT NULL,
             updated_at_ms   INTEGER NOT NULL
         ) STRICT;

         CREATE TABLE IF NOT EXISTS timeline_items (
             doc_id          INTEGER PRIMARY KEY AUTOINCREMENT,
             id              TEXT NOT NULL UNIQUE,
             session_id      TEXT NOT NULL REFERENCES session_heads(id) ON DELETE CASCADE,
             seq             INTEGER NOT NULL,
             turn_id         INTEGER NOT NULL DEFAULT 0,
             role            TEXT NOT NULL,
             item_kind       TEXT NOT NULL,
             audience        TEXT NOT NULL DEFAULT 'both',
             synthetic       INTEGER NOT NULL DEFAULT 0,
             is_root_turn    INTEGER NOT NULL DEFAULT 0,
             client_input_id TEXT,
             content_text    TEXT NOT NULL DEFAULT '',
             reasoning_text  TEXT,
             tool_name       TEXT,
             tool_args_idx   TEXT,
             tool_output_idx TEXT,
             stop_reason     TEXT,
             is_error        INTEGER NOT NULL DEFAULT 0,
             elapsed_ms      INTEGER,
             notice_kind     TEXT,
             severity        TEXT,
             created_at_ms   INTEGER NOT NULL,
             UNIQUE(session_id, seq)
         ) STRICT;
         CREATE UNIQUE INDEX IF NOT EXISTS idx_tl_client_input
             ON timeline_items(session_id, client_input_id)
             WHERE client_input_id IS NOT NULL;
         CREATE INDEX IF NOT EXISTS idx_tl_turn
             ON timeline_items(session_id, turn_id, seq);
         CREATE INDEX IF NOT EXISTS idx_tl_turn_root
             ON timeline_items(session_id, is_root_turn, seq DESC)
             WHERE audience != 'context_only';
         CREATE INDEX IF NOT EXISTS idx_tl_outline
             ON timeline_items(session_id, role, synthetic, seq)
             WHERE audience != 'context_only';
         CREATE INDEX IF NOT EXISTS idx_tl_created
             ON timeline_items(session_id, created_at_ms DESC, seq DESC);
         CREATE INDEX IF NOT EXISTS idx_tl_errors
             ON timeline_items(session_id, created_at_ms DESC)
             WHERE is_error = 1;

         CREATE VIRTUAL TABLE IF NOT EXISTS timeline_fts USING fts5(
             content_text,
             reasoning_text,
             tool_name,
             tool_args_idx,
             tool_output_idx,
             content='timeline_items',
             content_rowid='doc_id',
             tokenize='trigram'
         );

         CREATE TABLE IF NOT EXISTS timeline_parts (
             part_id       TEXT PRIMARY KEY,
             session_id    TEXT NOT NULL REFERENCES session_heads(id) ON DELETE CASCADE,
             item_id       TEXT NOT NULL REFERENCES timeline_items(id) ON DELETE CASCADE,
             part_order    INTEGER NOT NULL DEFAULT 0,
             part_kind     TEXT NOT NULL,
             call_id       TEXT,
             event_id      TEXT,
             blob_sha256   TEXT,
             payload_json  TEXT,
             created_at_ms INTEGER NOT NULL
         ) STRICT;
         CREATE INDEX IF NOT EXISTS idx_parts_item ON timeline_parts(item_id, part_order);
         CREATE INDEX IF NOT EXISTS idx_parts_call
             ON timeline_parts(call_id) WHERE call_id IS NOT NULL;
         CREATE INDEX IF NOT EXISTS idx_parts_evt
             ON timeline_parts(session_id, event_id) WHERE event_id IS NOT NULL;
         CREATE INDEX IF NOT EXISTS idx_parts_blob
             ON timeline_parts(blob_sha256) WHERE blob_sha256 IS NOT NULL;

         CREATE TABLE IF NOT EXISTS context_snapshots (
             session_id    TEXT PRIMARY KEY REFERENCES session_heads(id) ON DELETE CASCADE,
             cache_epoch   INTEGER NOT NULL DEFAULT 0,
             payload_blob  BLOB NOT NULL,
             updated_at_ms INTEGER NOT NULL
         ) STRICT;

         CREATE TABLE IF NOT EXISTS stream_checkpoints (
             session_id    TEXT PRIMARY KEY REFERENCES session_heads(id) ON DELETE CASCADE,
             turn_id       INTEGER NOT NULL,
             seq_anchor    INTEGER NOT NULL,
             partial_blob  BLOB NOT NULL,
             updated_at_ms INTEGER NOT NULL
         ) STRICT;

         CREATE TABLE IF NOT EXISTS session_docs (
             session_id    TEXT NOT NULL,
             doc_kind      TEXT NOT NULL,
             payload_blob  BLOB NOT NULL,
             raw_len       INTEGER NOT NULL DEFAULT 0,
             updated_at_ms INTEGER NOT NULL,
             PRIMARY KEY (session_id, doc_kind)
         ) STRICT;

         CREATE TABLE IF NOT EXISTS session_doc_chunks (
             session_id  TEXT NOT NULL,
             doc_kind    TEXT NOT NULL,
             chunk_idx   INTEGER NOT NULL,
             byte_offset INTEGER NOT NULL,
             payload     BLOB NOT NULL,
             PRIMARY KEY (session_id, doc_kind, chunk_idx)
         ) STRICT;
         CREATE INDEX IF NOT EXISTS idx_doc_chunks_offset
             ON session_doc_chunks(session_id, doc_kind, byte_offset);",
    )
    .map_err(io_err)?;
    tx.execute_batch(SHARD_FTS_TRIGGERS_SQL).map_err(io_err)?;
    if version < 3 {
        let cols: Vec<String> = {
            let mut stmt = tx
                .prepare("PRAGMA table_info(timeline_items)")
                .map_err(io_err)?;
            let out = stmt
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(io_err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(io_err)?;
            out
        };
        if !cols.iter().any(|c| c == "notice_kind") {
            tx.execute_batch("ALTER TABLE timeline_items ADD COLUMN notice_kind TEXT;")
                .map_err(io_err)?;
        }
        if !cols.iter().any(|c| c == "severity") {
            tx.execute_batch("ALTER TABLE timeline_items ADD COLUMN severity TEXT;")
                .map_err(io_err)?;
        }
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_tl_notices
                 ON timeline_items(session_id, notice_kind, created_at_ms DESC)
                 WHERE notice_kind IS NOT NULL;
             PRAGMA user_version = 3;",
        )
        .map_err(io_err)?;
    }
    if version < 4 {
        tx.execute_batch(
            "DROP INDEX IF EXISTS idx_inputs_status;
             DROP TABLE IF EXISTS session_inputs;",
        )
        .map_err(io_err)?;
        let magic = super::blob_store::BLOB_ZSTD_MAGIC;
        let magic_len = magic.len() as i64;
        let doc_keys: Vec<(String, String)> = {
            let mut stmt = tx
                .prepare(
                    "SELECT session_id, doc_kind FROM session_docs
                     WHERE length(payload_blob) >= ?1 AND substr(payload_blob, 1, ?2) = ?3",
                )
                .map_err(io_err)?;
            let out = stmt
                .query_map(
                    params![
                        super::blob_store::BLOB_ZSTD_HEADER_LEN as i64,
                        magic_len,
                        magic
                    ],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .map_err(io_err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(io_err)?;
            out
        };
        for (sid, kind) in doc_keys {
            let blob: Vec<u8> = match tx.query_row(
                "SELECT payload_blob FROM session_docs WHERE session_id = ?1 AND doc_kind = ?2",
                params![sid, kind],
                |row| row.get(0),
            ) {
                Ok(b) => b,
                Err(_) => continue,
            };
            match super::blob_store::decompress_zstd_bytes(&blob) {
                Ok(plain) => {
                    tx.execute(
                        "UPDATE session_docs
                         SET payload_blob = ?1, raw_len = ?2
                         WHERE session_id = ?3 AND doc_kind = ?4",
                        params![plain, plain.len() as i64, sid, kind],
                    )
                    .map_err(io_err)?;
                }
                Err(error) => {
                    tracing::warn!(
                        target: "jeikcode::sqlite_engine",
                        session_id = %sid,
                        doc_kind = %kind,
                        %error,
                        "failed to decode legacy zstd session_doc during v4 migration; leaving row untouched"
                    );
                }
            }
        }
        let snap_keys: Vec<String> = {
            let mut stmt = tx
                .prepare(
                    "SELECT session_id FROM context_snapshots
                     WHERE length(payload_blob) >= ?1 AND substr(payload_blob, 1, ?2) = ?3",
                )
                .map_err(io_err)?;
            let out = stmt
                .query_map(
                    params![
                        super::blob_store::BLOB_ZSTD_HEADER_LEN as i64,
                        magic_len,
                        magic
                    ],
                    |row| row.get::<_, String>(0),
                )
                .map_err(io_err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(io_err)?;
            out
        };
        for sid in snap_keys {
            let blob: Vec<u8> = match tx.query_row(
                "SELECT payload_blob FROM context_snapshots WHERE session_id = ?1",
                params![sid],
                |row| row.get(0),
            ) {
                Ok(b) => b,
                Err(_) => continue,
            };
            match super::blob_store::decompress_zstd_bytes(&blob) {
                Ok(plain) => {
                    tx.execute(
                        "UPDATE context_snapshots SET payload_blob = ?1 WHERE session_id = ?2",
                        params![plain, sid],
                    )
                    .map_err(io_err)?;
                }
                Err(error) => {
                    tracing::warn!(
                        target: "jeikcode::sqlite_engine",
                        session_id = %sid,
                        %error,
                        "failed to decode legacy zstd context_snapshot during v4 migration; leaving row untouched"
                    );
                }
            }
        }
        tx.execute_batch("PRAGMA user_version = 4;")
            .map_err(io_err)?;
    }
    if version < 5 {
        #[derive(serde::Deserialize)]
        struct SnapshotCounters {
            #[serde(default)]
            cache_epoch: u64,
            #[serde(default)]
            turn_counter: u64,
            #[serde(default)]
            request_counter: u64,
        }
        let snap_rows: Vec<(String, i64)> = {
            let mut stmt = tx
                .prepare("SELECT session_id, cache_epoch FROM context_snapshots")
                .map_err(io_err)?;
            let out = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })
                .map_err(io_err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(io_err)?;
            out
        };
        for (sid, col_epoch) in snap_rows {
            let blob: Vec<u8> = match tx.query_row(
                "SELECT payload_blob FROM context_snapshots WHERE session_id = ?1",
                params![sid],
                |row| row.get(0),
            ) {
                Ok(b) => b,
                Err(_) => continue,
            };
            let (epoch, turn_counter, request_counter) =
                match super::blob_store::decompress_zstd_bytes(&blob).and_then(|plain| {
                    serde_json::from_slice::<SnapshotCounters>(&plain).map_err(io_err)
                }) {
                    Ok(c) => (
                        c.cache_epoch as i64,
                        c.turn_counter as i64,
                        c.request_counter as i64,
                    ),
                    Err(error) => {
                        tracing::warn!(
                            target: "jeikcode::sqlite_engine",
                            session_id = %sid,
                            %error,
                            "failed to parse snapshot counters during v5 backfill; falling back to cache_epoch column"
                        );
                        (col_epoch, 0, 0)
                    }
                };
            tx.execute(
                "UPDATE session_heads
                 SET cache_epoch = ?1,
                     turn_counter = ?2,
                     request_counter = ?3
                 WHERE id = ?4",
                params![epoch, turn_counter, request_counter, sid],
            )
            .map_err(io_err)?;
        }
        tx.execute_batch("PRAGMA user_version = 5;")
            .map_err(io_err)?;
    }
    if version < 6 {
        tx.execute_batch("PRAGMA user_version = 6;")
            .map_err(io_err)?;
    }
    if version < 7 {
        let started = Instant::now();
        let rebuilt_docs = table_uses_without_rowid(&tx, "session_docs")?;
        if rebuilt_docs {
            tx.execute_batch(
                "CREATE TABLE session_docs_v7 (
                     session_id    TEXT NOT NULL,
                     doc_kind      TEXT NOT NULL,
                     payload_blob  BLOB NOT NULL,
                     raw_len       INTEGER NOT NULL DEFAULT 0,
                     updated_at_ms INTEGER NOT NULL,
                     PRIMARY KEY (session_id, doc_kind)
                 ) STRICT;
                 INSERT INTO session_docs_v7 (
                     session_id, doc_kind, payload_blob, raw_len, updated_at_ms
                 )
                 SELECT session_id, doc_kind, payload_blob, raw_len, updated_at_ms
                 FROM session_docs;
                 DROP TABLE session_docs;
                 ALTER TABLE session_docs_v7 RENAME TO session_docs;",
            )
            .map_err(io_err)?;
        }
        let rebuilt_chunks = table_uses_without_rowid(&tx, "session_doc_chunks")?;
        if rebuilt_chunks {
            tx.execute_batch(
                "CREATE TABLE session_doc_chunks_v7 (
                     session_id  TEXT NOT NULL,
                     doc_kind    TEXT NOT NULL,
                     chunk_idx   INTEGER NOT NULL,
                     byte_offset INTEGER NOT NULL,
                     payload     BLOB NOT NULL,
                     PRIMARY KEY (session_id, doc_kind, chunk_idx)
                 ) STRICT;
                 INSERT INTO session_doc_chunks_v7 (
                     session_id, doc_kind, chunk_idx, byte_offset, payload
                 )
                 SELECT session_id, doc_kind, chunk_idx, byte_offset, payload
                 FROM session_doc_chunks;
                 DROP TABLE session_doc_chunks;
                 ALTER TABLE session_doc_chunks_v7 RENAME TO session_doc_chunks;
                 CREATE INDEX IF NOT EXISTS idx_doc_chunks_offset
                     ON session_doc_chunks(session_id, doc_kind, byte_offset);",
            )
            .map_err(io_err)?;
        }
        tx.execute_batch("PRAGMA user_version = 7;")
            .map_err(io_err)?;
        if rebuilt_docs || rebuilt_chunks {
            tracing::info!(
                target: "jeikcode::sqlite_engine",
                rebuilt_docs,
                rebuilt_chunks,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "migrated shard session doc tables off WITHOUT ROWID (schema v7)"
            );
        }
    }
    tx.commit().map_err(io_err)?;
    // Truncate large migration WALs right after commit instead of waiting for the next 500-page write burst.
    if version > 0 {
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
    Ok(())
}

type WriteTask = Box<dyn FnOnce(&Transaction<'_>) -> io::Result<()> + Send + 'static>;

enum DbCmd {
    ExecImmediate {
        task: WriteTask,
        ack: SyncSender<io::Result<()>>,
    },
    GroupExec {
        task: WriteTask,
    },
    Maintain {
        ack: SyncSender<io::Result<()>>,
    },
    VacuumInto {
        dest: PathBuf,
        ack: SyncSender<io::Result<()>>,
    },
    QuickCheck {
        ack: SyncSender<io::Result<()>>,
    },
    ShrinkMemory,
    PassiveCheckpoint {
        min_wal_bytes: u64,
    },
    Shutdown,
}

struct ReaderPoolState {
    conns: Vec<Connection>,
    active: usize,
    closing: bool,
}

/// Handle to one SQLite file with a single dedicated OS writer thread and a bounded read pool.
pub struct DbHandle {
    path: PathBuf,
    writer_tx: SyncSender<DbCmd>,
    writer_join: Mutex<Option<JoinHandle<()>>>,
    readers: Mutex<ReaderPoolState>,
    readers_idle: Condvar,
}

impl DbHandle {
    fn open(
        path: PathBuf,
        name: String,
        durability: SyncDurability,
        migrate: fn(&mut Connection) -> io::Result<()>,
    ) -> io::Result<Self> {
        if is_likely_network_path(&path) {
            tracing::warn!(
                target: "jeikcode::sqlite_engine",
                path = %path.display(),
                "SQLite WAL database appears to be on a network filesystem; local disk is required"
            );
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut writer_conn = Connection::open(&path).map_err(io_err)?;
        configure_writer_conn(&writer_conn, durability)?;
        migrate(&mut writer_conn)?;

        let read_pool_size = std::thread::available_parallelism()
            .map(|n| n.get().clamp(2, DEFAULT_READ_POOL_SIZE))
            .unwrap_or(2);
        let mut readers = Vec::with_capacity(read_pool_size);
        for _ in 0..read_pool_size {
            let conn = Connection::open_with_flags(
                &path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(io_err)?;
            configure_reader_conn(&conn)?;
            readers.push(conn);
        }

        let (writer_tx, writer_rx) = mpsc::sync_channel::<DbCmd>(WRITER_QUEUE_CAPACITY);
        let join = std::thread::Builder::new()
            .name(name)
            .spawn(move || run_writer_actor(writer_conn, writer_rx))
            .map_err(io_err)?;

        Ok(Self {
            path,
            writer_tx,
            writer_join: Mutex::new(Some(join)),
            readers: Mutex::new(ReaderPoolState {
                conns: readers,
                active: 0,
                closing: false,
            }),
            readers_idle: Condvar::new(),
        })
    }

    /// Non-blocking idle memory trim for reader connections and writer thread.
    /// Drains idle read-only connections so quiet databases drop reader buffers too.
    pub fn try_shrink_memory(&self) {
        if let Ok(mut pool) = self.readers.try_lock() {
            if pool.active == 0 && !pool.closing {
                for conn in &pool.conns {
                    let _ = conn.execute_batch("PRAGMA shrink_memory;");
                    unsafe {
                        rusqlite::ffi::sqlite3_db_release_memory(conn.handle());
                    }
                }
                pool.conns.clear();
            }
        }
        let _ = self.writer_tx.try_send(DbCmd::ShrinkMemory);
    }

    /// Schedule a non-blocking `PASSIVE` WAL checkpoint only when the sibling `-wal` file
    /// already reached `min_wal_bytes` (avoids waking quiet shard writer threads).
    pub fn try_passive_checkpoint_wal(&self, min_wal_bytes: u64) {
        let mut wal_os = self.path.as_os_str().to_os_string();
        wal_os.push("-wal");
        let wal_len = fs::metadata(PathBuf::from(wal_os))
            .map(|m| m.len())
            .unwrap_or(0);
        if wal_len >= min_wal_bytes {
            let _ = self
                .writer_tx
                .try_send(DbCmd::PassiveCheckpoint { min_wal_bytes });
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Execute a strong-consistency `BEGIN IMMEDIATE` write and wait for durable `COMMIT` ACK.
    pub fn write_immediate<T, F>(&self, f: F) -> io::Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> io::Result<T> + Send + 'static,
    {
        let result_slot = Arc::new(Mutex::new(None::<T>));
        let slot_w = Arc::clone(&result_slot);
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        let task: WriteTask = Box::new(move |tx| {
            let value = f(tx)?;
            if let Ok(mut guard) = slot_w.lock() {
                *guard = Some(value);
            }
            Ok(())
        });
        self.writer_tx
            .send(DbCmd::ExecImmediate { task, ack: ack_tx })
            .map_err(|_| io_err("sqlite writer actor stopped"))?;
        ack_rx
            .recv()
            .map_err(|_| io_err("sqlite writer ack dropped"))??;
        let out = result_slot
            .lock()
            .map_err(|_| io_err("sqlite result lock poisoned"))?
            .take()
            .ok_or_else(|| io_err("sqlite writer returned no value"))?;
        Ok(out)
    }

    /// Enqueue a group-committed write (used for streaming deltas; flushed within 8 ms).
    pub fn write_group_async<F>(&self, f: F) -> io::Result<()>
    where
        F: FnOnce(&Transaction<'_>) -> io::Result<()> + Send + 'static,
    {
        self.writer_tx
            .send(DbCmd::GroupExec { task: Box::new(f) })
            .map_err(|_| io_err("sqlite writer actor stopped"))
    }

    /// Borrow a short-lived read-only connection; callers must materialize results before return.
    pub fn with_reader<T>(&self, f: impl FnOnce(&Connection) -> io::Result<T>) -> io::Result<T> {
        struct ReaderGuard<'a> {
            handle: &'a DbHandle,
            conn: Option<Connection>,
        }
        impl Drop for ReaderGuard<'_> {
            fn drop(&mut self) {
                let mut pool = self
                    .handle
                    .readers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                pool.active = pool.active.saturating_sub(1);
                if let Some(conn) = self.conn.take() {
                    if !pool.closing && pool.conns.len() < DEFAULT_READ_POOL_SIZE {
                        pool.conns.push(conn);
                    }
                }
                if pool.active == 0 {
                    self.handle.readers_idle.notify_all();
                }
            }
        }
        let pooled = {
            let mut pool = self.readers.lock().unwrap_or_else(|e| e.into_inner());
            if pool.closing {
                return Err(io_err("sqlite handle shutting down"));
            }
            pool.active += 1;
            pool.conns.pop()
        };
        let mut guard = ReaderGuard {
            handle: self,
            conn: pooled,
        };
        if guard.conn.is_none() {
            let c = Connection::open_with_flags(
                &self.path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(io_err)?;
            configure_reader_conn(&c)?;
            guard.conn = Some(c);
        }
        let conn = guard.conn.as_ref().expect("reader connection initialized");
        f(conn)
    }

    pub fn maintain(&self) -> io::Result<()> {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        self.writer_tx
            .send(DbCmd::Maintain { ack: ack_tx })
            .map_err(|_| io_err("sqlite writer actor stopped"))?;
        ack_rx
            .recv()
            .map_err(|_| io_err("sqlite maintain ack dropped"))?
    }

    pub fn vacuum_into(&self, dest: &Path) -> io::Result<()> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let _ = fs::remove_file(dest);
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        self.writer_tx
            .send(DbCmd::VacuumInto {
                dest: dest.to_path_buf(),
                ack: ack_tx,
            })
            .map_err(|_| io_err("sqlite writer actor stopped"))?;
        ack_rx
            .recv()
            .map_err(|_| io_err("sqlite vacuum_into ack dropped"))?
    }

    pub fn quick_check(&self) -> io::Result<()> {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        self.writer_tx
            .send(DbCmd::QuickCheck { ack: ack_tx })
            .map_err(|_| io_err("sqlite writer actor stopped"))?;
        ack_rx
            .recv()
            .map_err(|_| io_err("sqlite quick_check ack dropped"))?
    }

    pub fn shutdown(&self) {
        {
            let mut pool = self.readers.lock().unwrap_or_else(|e| e.into_inner());
            pool.closing = true;
            pool.conns.clear();
            while pool.active > 0 {
                pool = self
                    .readers_idle
                    .wait(pool)
                    .unwrap_or_else(|e| e.into_inner());
            }
        }
        let _ = self.writer_tx.send(DbCmd::Shutdown);
        if let Some(handle) = self
            .writer_join
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = handle.join();
        }
    }
}

impl Drop for DbHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn flush_group_tasks(conn: &mut Connection, group: &mut Vec<WriteTask>) {
    if group.is_empty() {
        return;
    }
    let Ok(tx) = conn.transaction_with_behavior(TransactionBehavior::Immediate) else {
        group.clear();
        return;
    };
    for task in group.drain(..) {
        let _ = task(&tx);
    }
    let _ = tx.commit();
}

fn run_writer_actor(mut conn: Connection, rx: mpsc::Receiver<DbCmd>) {
    let mut group: Vec<WriteTask> = Vec::new();
    let mut group_deadline: Option<Instant> = None;

    loop {
        let cmd = if let Some(deadline) = group_deadline {
            let wait = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(wait) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => {
                    flush_group_tasks(&mut conn, &mut group);
                    break;
                }
            }
        } else {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => break,
            }
        };

        let Some(cmd) = cmd else {
            flush_group_tasks(&mut conn, &mut group);
            group_deadline = None;
            continue;
        };

        match cmd {
            DbCmd::GroupExec { task } => {
                group.push(task);
                if group_deadline.is_none() {
                    group_deadline = Some(Instant::now() + STREAM_GROUP_WINDOW);
                }
                if group.len() >= 128 {
                    flush_group_tasks(&mut conn, &mut group);
                    group_deadline = None;
                }
            }
            DbCmd::ExecImmediate { task, ack } => {
                if !group.is_empty() {
                    flush_group_tasks(&mut conn, &mut group);
                    group_deadline = None;
                }
                let res = (|| -> io::Result<()> {
                    let tx = conn
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .map_err(io_err)?;
                    task(&tx)?;
                    tx.commit().map_err(io_err)?;
                    Ok(())
                })();
                let _ = ack.send(res);
            }
            DbCmd::Maintain { ack } => {
                flush_group_tasks(&mut conn, &mut group);
                group_deadline = None;
                let res = (|| -> io::Result<()> {
                    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                        .map_err(io_err)?;
                    run_incremental_vacuum(&conn, 1000).map_err(io_err)?;
                    conn.execute_batch("PRAGMA optimize;").map_err(io_err)?;
                    Ok(())
                })();
                let _ = ack.send(res);
            }
            DbCmd::VacuumInto { dest, ack } => {
                flush_group_tasks(&mut conn, &mut group);
                group_deadline = None;
                let res = conn
                    .execute("VACUUM INTO ?1", params![dest.to_string_lossy().as_ref()])
                    .map(|_| ())
                    .map_err(io_err);
                let _ = ack.send(res);
            }
            DbCmd::QuickCheck { ack } => {
                flush_group_tasks(&mut conn, &mut group);
                group_deadline = None;
                let res = conn
                    .query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0))
                    .map_err(io_err)
                    .and_then(|msg| {
                        if msg.eq_ignore_ascii_case("ok") {
                            Ok(())
                        } else {
                            Err(io_err(format!("quick_check failed: {msg}")))
                        }
                    });
                let _ = ack.send(res);
            }
            DbCmd::ShrinkMemory => {
                if group.is_empty() {
                    let _ = conn.execute_batch("PRAGMA shrink_memory;");
                    unsafe {
                        rusqlite::ffi::sqlite3_db_release_memory(conn.handle());
                    }
                }
            }
            DbCmd::PassiveCheckpoint { min_wal_bytes: _ } => {
                if group.is_empty() {
                    let _ = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
                }
            }
            DbCmd::Shutdown => {
                flush_group_tasks(&mut conn, &mut group);
                let _ = conn.execute_batch(
                    "PRAGMA wal_checkpoint(TRUNCATE);
                     PRAGMA optimize;",
                );
                break;
            }
        }
    }
}

/// Process-wide coordinator owning `data/catalog.db` and `N` hash-sharded `sessions-XX.db` files.
struct OpenShard {
    handle: Arc<DbHandle>,
    last_used: std::time::Instant,
}

struct LazyShardSlot {
    state: Mutex<Option<OpenShard>>,
}

pub struct ShardedSqliteEngine {
    data_dir: PathBuf,
    shard_count: usize,
    durability: SyncDurability,
    pub catalog: DbHandle,
    shards: Vec<LazyShardSlot>,
}

impl ShardedSqliteEngine {
    /// Open or initialize the engine under `data_dir` (e.g. `$JEIKCODE_HOME/data`).
    ///
    /// When `requested_shards` is `None`, uses the persisted `shard_count` (or
    /// [`recommended_shard_count`] on fresh init).
    /// Existing installs fail closed if `requested_shards` disagrees with the persisted count.
    pub fn open(data_dir: impl Into<PathBuf>, requested_shards: Option<usize>) -> io::Result<Self> {
        let data_dir = data_dir.into();
        let durability = SyncDurability::from_env();
        let catalog_path = data_dir.join("catalog.db");
        let catalog = DbHandle::open(
            catalog_path,
            "jeikcode-cat-writer".into(),
            durability,
            migrate_catalog,
        )?;

        let persisted = catalog.with_reader(|conn| {
            let val: Option<String> = conn
                .query_row(
                    "SELECT value_json FROM kv_state WHERE namespace = 'app' AND key = 'shard_count'",
                    [],
                    |row| row.get(0),
                )
                .optional()
                .map_err(io_err)?;
            Ok(val.and_then(|s| s.trim().parse::<usize>().ok()))
        })?;

        let shard_count = match (persisted, requested_shards) {
            (Some(existing), Some(req)) if existing != req => {
                catalog.shutdown();
                return Err(io_err(format!(
                    "shard_count mismatch: existing={existing}, requested={req}"
                )));
            }
            (Some(existing), _) => existing,
            (None, Some(req)) if ALLOWED_SHARD_COUNTS.contains(&req) => req,
            (None, Some(invalid)) => {
                catalog.shutdown();
                return Err(io_err(format!(
                    "invalid shard_count {invalid}; expected one of {ALLOWED_SHARD_COUNTS:?}"
                )));
            }
            (None, None) => recommended_shard_count(),
        };

        if persisted.is_none() {
            let ts = now_ms().max(0);
            let sc = shard_count.to_string();
            catalog.write_immediate(move |tx| {
                tx.execute(
                    "INSERT INTO kv_state (namespace, key, value_json, updated_at_ms)
                     VALUES ('app', 'shard_count', ?1, ?2)
                     ON CONFLICT(namespace, key) DO UPDATE SET value_json = excluded.value_json",
                    params![sc, ts],
                )
                .map_err(io_err)?;
                Ok(())
            })?;
        }

        let shards_dir = data_dir.join("shards");
        fs::create_dir_all(&shards_dir)?;
        let shards = (0..shard_count)
            .map(|_| LazyShardSlot {
                state: Mutex::new(None),
            })
            .collect();

        Ok(Self {
            data_dir,
            shard_count,
            durability,
            catalog,
            shards,
        })
    }

    pub fn open_shared(data_dir: impl Into<PathBuf>) -> io::Result<Arc<Self>> {
        let raw = data_dir.into();
        let key = normalize_engine_cache_key(&raw);
        let cache = SHARED_ENGINES.get_or_init(|| Mutex::new(HashMap::new()));
        let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = map.get(&key) {
            return Ok(Arc::clone(existing));
        }
        let engine = Arc::new(Self::open(&raw, parse_requested_shard_count())?);
        let canonical = normalize_engine_cache_key(&raw);
        map.insert(canonical, Arc::clone(&engine));
        Ok(engine)
    }

    /// Evict and gracefully shut down a cached engine (required on Windows before rollback).
    pub fn shutdown_shared(data_dir: &Path) {
        let key = normalize_engine_cache_key(data_dir);
        let removed = if let Some(cache) = SHARED_ENGINES.get() {
            let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(&key).or_else(|| map.remove(data_dir))
        } else {
            None
        };
        if let Some(engine) = removed {
            engine.graceful_shutdown();
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn shard_count(&self) -> usize {
        self.shard_count
    }

    pub fn shard_idx(&self, session_id: &str) -> usize {
        shard_index_for(session_id, self.shard_count)
    }

    pub fn open_shard_count(&self) -> usize {
        self.shards
            .iter()
            .filter(|slot| slot.state.try_lock().map_or(false, |guard| guard.is_some()))
            .count()
    }

    /// Lazily open (and migrate on first touch) the shard at `idx`.
    /// Single-flight per shard slot; releases the slot lock before callers run SQL.
    pub fn shard_at(&self, idx: usize) -> io::Result<Arc<DbHandle>> {
        let Some(slot) = self.shards.get(idx) else {
            return Err(io_err(format!(
                "shard index {idx} out of bounds (shard_count={})",
                self.shard_count
            )));
        };
        let mut guard = slot.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(open) = guard.as_mut() {
            open.last_used = std::time::Instant::now();
            return Ok(Arc::clone(&open.handle));
        }
        let path = self
            .data_dir
            .join("shards")
            .join(format!("sessions-{idx:02}.db"));
        let handle = Arc::new(DbHandle::open(
            path,
            format!("jeikcode-shard-{idx:02}"),
            self.durability,
            migrate_shard,
        )?);
        *guard = Some(OpenShard {
            handle: Arc::clone(&handle),
            last_used: std::time::Instant::now(),
        });
        Ok(handle)
    }

    pub fn shard(&self, session_id: &str) -> io::Result<Arc<DbHandle>> {
        self.shard_at(self.shard_idx(session_id))
    }

    /// Close shards idle for at least `ttl` with zero external `Arc` references.
    /// Holds each slot lock during `shutdown()` so a concurrent reopen waits for
    /// pending async group commits to finish flushing.
    pub fn evict_idle_shards(&self, ttl: std::time::Duration) -> usize {
        if ttl.is_zero() {
            return 0;
        }
        let mut evicted = 0usize;
        for slot in &self.shards {
            let Ok(mut guard) = slot.state.try_lock() else {
                continue;
            };
            let should_evict = match guard.as_ref() {
                Some(open) => {
                    Arc::strong_count(&open.handle) == 1
                        && open.last_used.elapsed() >= ttl
                        && open
                            .handle
                            .readers
                            .try_lock()
                            .map_or(false, |pool| pool.active == 0)
                }
                None => false,
            };
            if should_evict {
                if let Some(open) = guard.take() {
                    open.handle.shutdown();
                    evicted += 1;
                }
            }
        }
        evicted
    }

    /// Check all `.db-wal` files and return any exceeding `WAL_WARN_BYTES` (stuck reader signal).
    /// Inspects paths directly without waking cold shard handles.
    pub fn wal_size_warnings(&self) -> Vec<(PathBuf, u64)> {
        let mut warnings = Vec::new();
        let catalog_wal = {
            let mut wal_os = self.catalog.path().as_os_str().to_owned();
            wal_os.push("-wal");
            PathBuf::from(wal_os)
        };
        if let Ok(meta) = fs::metadata(&catalog_wal) {
            if meta.len() > WAL_WARN_BYTES {
                warnings.push((catalog_wal, meta.len()));
            }
        }
        for idx in 0..self.shard_count {
            let wal_path = self
                .data_dir
                .join("shards")
                .join(format!("sessions-{idx:02}.db-wal"));
            if let Ok(meta) = fs::metadata(&wal_path) {
                if meta.len() > WAL_WARN_BYTES {
                    warnings.push((wal_path, meta.len()));
                }
            }
        }
        warnings
    }

    pub fn quick_check_all(&self) -> io::Result<()> {
        self.quick_check_all_with_progress(|_, _| {})
    }

    pub fn quick_check_all_with_progress(
        &self,
        mut on_step: impl FnMut(usize, usize),
    ) -> io::Result<()> {
        let total = 1 + self.shard_count;
        self.catalog.quick_check()?;
        on_step(1, total);
        for idx in 0..self.shard_count {
            let shard = self.shard_at(idx)?;
            shard.quick_check()?;
            on_step(idx + 2, total);
        }
        Ok(())
    }

    pub fn checkpoint_and_optimize_all(&self) -> io::Result<()> {
        self.checkpoint_and_optimize_all_with_progress(|_, _| {})
    }

    pub fn checkpoint_and_optimize_all_with_progress(
        &self,
        mut on_step: impl FnMut(usize, usize),
    ) -> io::Result<()> {
        let total = 1 + self.shard_count;
        self.catalog.maintain()?;
        on_step(1, total);
        for idx in 0..self.shard_count {
            let shard = self.shard_at(idx)?;
            shard.maintain()?;
            on_step(idx + 2, total);
        }
        Ok(())
    }

    /// Create an online consistent snapshot of `catalog.db` and every shard via `VACUUM INTO`.
    pub fn vacuum_backup_to(&self, dest_dir: &Path) -> io::Result<Vec<PathBuf>> {
        let mut out = Vec::with_capacity(1 + self.shard_count);
        let cat_dest = dest_dir.join("catalog.db");
        self.catalog.vacuum_into(&cat_dest)?;
        out.push(cat_dest);
        let shards_dest = dest_dir.join("shards");
        fs::create_dir_all(&shards_dest)?;
        for idx in 0..self.shard_count {
            let shard = self.shard_at(idx)?;
            let dest = shards_dest.join(format!("sessions-{idx:02}.db"));
            shard.vacuum_into(&dest)?;
            out.push(dest);
        }
        Ok(out)
    }

    /// Acquire or refresh a DB-backed session lease with a monotonically increasing fencing epoch.
    pub fn acquire_lease(
        &self,
        session_id: &str,
        owner_pid: u32,
        instance_id: &str,
    ) -> io::Result<u64> {
        let sid = session_id.to_string();
        let inst = instance_id.to_string();
        let ts = now_ms().max(0);
        self.catalog.write_immediate(move |tx| {
            let existing: Option<(i64, String, i64)> = tx
                .query_row(
                    "SELECT owner_pid, instance_id, lease_epoch
                     FROM session_leases WHERE session_id = ?1",
                    params![sid],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .ok();
            let next_epoch = match existing {
                Some((pid, existing_inst, epoch))
                    if pid == i64::from(owner_pid) && existing_inst == inst =>
                {
                    epoch.saturating_add(1)
                }
                Some((_pid, _inst, _epoch)) => {
                    return Err(io_err("session lease already held by another instance"));
                }
                None => 1,
            };
            tx.execute(
                "INSERT INTO session_leases (
                     session_id, owner_pid, instance_id, lease_epoch, acquired_at_ms, heartbeat_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
                 ON CONFLICT(session_id) DO UPDATE SET
                     owner_pid = excluded.owner_pid,
                     instance_id = excluded.instance_id,
                     lease_epoch = excluded.lease_epoch,
                     heartbeat_at_ms = excluded.heartbeat_at_ms",
                params![sid, i64::from(owner_pid), inst, next_epoch, ts],
            )
            .map_err(io_err)?;
            Ok(next_epoch.max(0) as u64)
        })
    }

    pub fn release_lease(&self, session_id: &str, lease_epoch: u64) -> io::Result<()> {
        let sid = session_id.to_string();
        self.catalog.write_immediate(move |tx| {
            tx.execute(
                "DELETE FROM session_leases WHERE session_id = ?1 AND lease_epoch = ?2",
                params![sid, lease_epoch as i64],
            )
            .map_err(io_err)?;
            Ok(())
        })
    }

    pub fn kv_get(&self, namespace: &str, key: &str) -> io::Result<Option<String>> {
        self.catalog.with_reader(|conn| {
            conn.query_row(
                "SELECT value_json FROM kv_state WHERE namespace = ?1 AND key = ?2",
                params![namespace, key],
                |row| row.get(0),
            )
            .optional()
            .map_err(io_err)
        })
    }

    pub fn kv_set(&self, namespace: &str, key: &str, value_json: &str) -> io::Result<()> {
        let ns = namespace.to_string();
        let k = key.to_string();
        let v = value_json.to_string();
        let ts = now_ms().max(0);
        self.catalog.write_immediate(move |tx| {
            tx.execute(
                "INSERT INTO kv_state (namespace, key, value_json, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(namespace, key) DO UPDATE SET
                     value_json = excluded.value_json,
                     updated_at_ms = excluded.updated_at_ms",
                params![ns, k, v, ts],
            )
            .map_err(io_err)?;
            Ok(())
        })
    }

    pub fn kv_delete(&self, namespace: &str, key: &str) -> io::Result<()> {
        let ns = namespace.to_string();
        let k = key.to_string();
        self.catalog.write_immediate(move |tx| {
            tx.execute(
                "DELETE FROM kv_state WHERE namespace = ?1 AND key = ?2",
                params![ns, k],
            )
            .map_err(io_err)?;
            Ok(())
        })
    }

    pub fn graceful_shutdown(&self) {
        for slot in &self.shards {
            let mut guard = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(open) = guard.take() {
                open.handle.shutdown();
            }
        }
        self.catalog.shutdown();
    }

    /// Reclaim up to `max_pages` freed pages on `catalog.db` and currently open
    /// shards only, without waking cold shard handles during startup.
    pub fn incremental_vacuum_open(&self, max_pages: u32) -> io::Result<()> {
        let pages = max_pages.max(1);
        for slot in &self.shards {
            let open_handle = match slot.state.try_lock() {
                Ok(guard) => guard.as_ref().map(|open| Arc::clone(&open.handle)),
                Err(_) => None,
            };
            if let Some(shard) = open_handle {
                shard.write_immediate(move |tx| {
                    run_incremental_vacuum(tx, pages)
                        .map(|_| ())
                        .map_err(io_err)
                })?;
            }
        }
        self.catalog.write_immediate(move |tx| {
            run_incremental_vacuum(tx, pages)
                .map(|_| ())
                .map_err(io_err)
        })
    }

    /// Reclaim up to `max_pages` freed pages per database using `PRAGMA incremental_vacuum`.
    pub fn incremental_vacuum_all(&self, max_pages: u32) -> io::Result<()> {
        let pages = max_pages.max(1);
        for idx in 0..self.shard_count {
            let shard = self.shard_at(idx)?;
            shard.write_immediate(move |tx| {
                run_incremental_vacuum(tx, pages)
                    .map(|_| ())
                    .map_err(io_err)
            })?;
        }
        self.catalog.write_immediate(move |tx| {
            run_incremental_vacuum(tx, pages)
                .map(|_| ())
                .map_err(io_err)
        })
    }
}

fn normalize_engine_cache_key(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Read a JSON entry from `catalog.db.kv_state` when SQLite mode is active for `home`.
/// Returns `None` when SQLite mode is inactive so callers fall back to legacy JSON files,
/// and `Some(Err(_))` on open/read errors so callers can fail closed.
pub fn sqlite_kv_get_for_home(
    home: &Path,
    namespace: &str,
    key: &str,
) -> Option<io::Result<Option<String>>> {
    let data_dir = sqlite_data_dir_for_home(home)?;
    let engine = match ShardedSqliteEngine::open_shared(&data_dir) {
        Ok(engine) => engine,
        Err(err) => return Some(Err(err)),
    };
    Some(engine.kv_get(namespace, key))
}

/// Write a JSON entry into `catalog.db.kv_state` when SQLite mode is active for `home`.
/// Returns `None` when SQLite mode is not active so callers fall back to legacy JSON files.
pub fn sqlite_kv_set_for_home(
    home: &Path,
    namespace: &str,
    key: &str,
    value_json: &str,
) -> Option<io::Result<()>> {
    let data_dir = sqlite_data_dir_for_home(home)?;
    let engine = match ShardedSqliteEngine::open_shared(&data_dir) {
        Ok(engine) => engine,
        Err(err) => return Some(Err(err)),
    };
    Some(engine.kv_set(namespace, key, value_json))
}

#[cfg(test)]
mod tests {
    use super::normalize_catalog_working_dir;

    #[test]
    fn normalize_catalog_working_dir_handles_windows_and_posix() {
        assert_eq!(
            normalize_catalog_working_dir("E:/code/jeikcode/"),
            r"E:\code\jeikcode"
        );
        assert_eq!(
            normalize_catalog_working_dir(r"\\?\E:\code\jeikcode"),
            r"E:\code\jeikcode"
        );
        assert_eq!(
            normalize_catalog_working_dir(r"\\?\UNC\server\share\repo\"),
            r"\\server\share\repo"
        );
        assert_eq!(normalize_catalog_working_dir("E:/"), r"E:\");
        assert_eq!(normalize_catalog_working_dir("/repo"), "/repo");
    }

    #[test]
    fn migrate_shard_v4_drops_session_inputs_and_decodes_legacy_zstd_blobs() {
        use super::super::blob_store::{BLOB_ZSTD_HEADER_LEN, BLOB_ZSTD_MAGIC};
        use super::migrate_shard;
        use rusqlite::{params, Connection};

        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE session_heads (
                 id TEXT PRIMARY KEY,
                 generation INTEGER NOT NULL DEFAULT 1,
                 next_seq INTEGER NOT NULL DEFAULT 1,
                 cache_epoch INTEGER NOT NULL DEFAULT 0,
                 turn_counter INTEGER NOT NULL DEFAULT 0,
                 request_counter INTEGER NOT NULL DEFAULT 0,
                 meta_json TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             ) STRICT;
             CREATE TABLE session_inputs (
                 session_id TEXT NOT NULL,
                 id TEXT NOT NULL,
                 seq INTEGER NOT NULL,
                 delivery TEXT NOT NULL,
                 status TEXT NOT NULL,
                 operation_id TEXT,
                 anchor_message_id TEXT,
                 turn_id INTEGER,
                 payload_json TEXT NOT NULL,
                 created_at_ms INTEGER NOT NULL,
                 PRIMARY KEY (session_id, id)
             ) STRICT, WITHOUT ROWID;
             CREATE INDEX idx_inputs_status ON session_inputs(session_id, status, seq);
             CREATE TABLE session_docs (
                 session_id TEXT NOT NULL,
                 doc_kind TEXT NOT NULL,
                 payload_blob BLOB NOT NULL,
                 raw_len INTEGER NOT NULL DEFAULT 0,
                 updated_at_ms INTEGER NOT NULL,
                 PRIMARY KEY (session_id, doc_kind)
             ) STRICT, WITHOUT ROWID;
             CREATE TABLE context_snapshots (
                 session_id TEXT PRIMARY KEY REFERENCES session_heads(id) ON DELETE CASCADE,
                 cache_epoch INTEGER NOT NULL DEFAULT 0,
                 payload_blob BLOB NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             ) STRICT;
             PRAGMA user_version = 3;",
        )
        .unwrap();

        let doc_plain = br#"{"hello":"plain-doc"}"#.repeat(20);
        let snap_plain = br#"{"version":1,"messages":[]}"#.repeat(20);
        let wrap = |plain: &[u8]| {
            let compressed = zstd::bulk::compress(plain, 1).unwrap();
            let mut framed = Vec::with_capacity(BLOB_ZSTD_HEADER_LEN + compressed.len());
            framed.extend_from_slice(BLOB_ZSTD_MAGIC);
            framed.extend_from_slice(&(plain.len() as u64).to_le_bytes());
            framed.extend_from_slice(&compressed);
            framed
        };
        conn.execute(
            "INSERT INTO session_heads (id, meta_json, updated_at_ms) VALUES ('s1', '{}', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_docs (session_id, doc_kind, payload_blob, raw_len, updated_at_ms)
             VALUES ('s1', 'presentation', ?1, ?2, 10)",
            params![wrap(&doc_plain), doc_plain.len() as i64],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO context_snapshots (session_id, cache_epoch, payload_blob, updated_at_ms)
             VALUES ('s1', 2, ?1, 20)",
            params![wrap(&snap_plain)],
        )
        .unwrap();

        migrate_shard(&mut conn).unwrap();

        let ver: u32 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver, super::SQLITE_ENGINE_SCHEMA_VERSION);
        let inputs_exists: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='session_inputs'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(inputs_exists, 0);
        let chunks_exists: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='session_doc_chunks'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(chunks_exists, 1);

        let (doc_blob, doc_len): (Vec<u8>, i64) = conn
            .query_row(
                "SELECT payload_blob, raw_len FROM session_docs WHERE session_id='s1' AND doc_kind='presentation'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(!doc_blob.starts_with(BLOB_ZSTD_MAGIC));
        assert_eq!(doc_blob, doc_plain);
        assert_eq!(doc_len, doc_plain.len() as i64);

        let snap_blob: Vec<u8> = conn
            .query_row(
                "SELECT payload_blob FROM context_snapshots WHERE session_id='s1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!snap_blob.starts_with(BLOB_ZSTD_MAGIC));
        assert_eq!(snap_blob, snap_plain);
    }

    #[test]
    fn migrate_shard_v5_backfills_session_heads_counters_and_checkpoints_wal() {
        use super::migrate_shard;
        use rusqlite::{params, Connection};

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("sessions-00.db");
        let mut conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE session_heads (
                 id TEXT PRIMARY KEY,
                 generation INTEGER NOT NULL DEFAULT 1,
                 next_seq INTEGER NOT NULL DEFAULT 1,
                 cache_epoch INTEGER NOT NULL DEFAULT 0,
                 turn_counter INTEGER NOT NULL DEFAULT 0,
                 request_counter INTEGER NOT NULL DEFAULT 0,
                 meta_json TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             ) STRICT;
             CREATE TABLE context_snapshots (
                 session_id TEXT PRIMARY KEY REFERENCES session_heads(id) ON DELETE CASCADE,
                 cache_epoch INTEGER NOT NULL DEFAULT 0,
                 payload_blob BLOB NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             ) STRICT;
             PRAGMA user_version = 4;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_heads (id, meta_json, updated_at_ms) VALUES ('s-ok', '{}', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_heads (id, meta_json, updated_at_ms) VALUES ('s-bad', '{}', 1)",
            [],
        )
        .unwrap();
        let ok_json = br#"{"version":1,"cache_epoch":16,"turn_counter":54,"request_counter":921,"messages":[]}"#;
        conn.execute(
            "INSERT INTO context_snapshots (session_id, cache_epoch, payload_blob, updated_at_ms)
             VALUES ('s-ok', 16, ?1, 10)",
            params![ok_json.as_slice()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO context_snapshots (session_id, cache_epoch, payload_blob, updated_at_ms)
             VALUES ('s-bad', 7, X'7b626164', 10)",
            [],
        )
        .unwrap();

        migrate_shard(&mut conn).unwrap();

        let ver: u32 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver, super::SQLITE_ENGINE_SCHEMA_VERSION);
        let ok_head: (i64, i64, i64) = conn
            .query_row(
                "SELECT cache_epoch, turn_counter, request_counter FROM session_heads WHERE id = 's-ok'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(ok_head, (16, 54, 921));
        let bad_head: (i64, i64, i64) = conn
            .query_row(
                "SELECT cache_epoch, turn_counter, request_counter FROM session_heads WHERE id = 's-bad'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(bad_head, (7, 0, 0));

        let wal_path = dir.path().join("sessions-00.db-wal");
        if wal_path.exists() {
            assert_eq!(std::fs::metadata(&wal_path).unwrap().len(), 0);
        }
    }

    #[test]
    fn migrate_shard_v7_rebuilds_without_rowid_session_docs_preserving_data() {
        use super::migrate_shard;
        use rusqlite::{params, Connection};

        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE session_heads (
                 id TEXT PRIMARY KEY,
                 generation INTEGER NOT NULL DEFAULT 1,
                 next_seq INTEGER NOT NULL DEFAULT 1,
                 cache_epoch INTEGER NOT NULL DEFAULT 0,
                 turn_counter INTEGER NOT NULL DEFAULT 0,
                 request_counter INTEGER NOT NULL DEFAULT 0,
                 meta_json TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             ) STRICT;
             CREATE TABLE session_docs (
                 session_id TEXT NOT NULL,
                 doc_kind TEXT NOT NULL,
                 payload_blob BLOB NOT NULL,
                 raw_len INTEGER NOT NULL DEFAULT 0,
                 updated_at_ms INTEGER NOT NULL,
                 PRIMARY KEY (session_id, doc_kind)
             ) STRICT, WITHOUT ROWID;
             CREATE TABLE session_doc_chunks (
                 session_id TEXT NOT NULL,
                 doc_kind TEXT NOT NULL,
                 chunk_idx INTEGER NOT NULL,
                 byte_offset INTEGER NOT NULL,
                 payload BLOB NOT NULL,
                 PRIMARY KEY (session_id, doc_kind, chunk_idx)
             ) STRICT, WITHOUT ROWID;
             CREATE INDEX idx_doc_chunks_offset
                 ON session_doc_chunks(session_id, doc_kind, byte_offset);
             PRAGMA user_version = 6;",
        )
        .unwrap();
        let big = vec![b'x'; 8192];
        conn.execute(
            "INSERT INTO session_docs VALUES ('s1', 'display_meta', ?1, ?2, 11)",
            params![big, big.len() as i64],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_docs VALUES ('s1', 'display_log', X'', 5, 22)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_doc_chunks VALUES ('s1', 'display_log', 0, 0, ?1)",
            params![b"hello".as_slice()],
        )
        .unwrap();

        migrate_shard(&mut conn).unwrap();

        let ver: u32 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver, super::SQLITE_ENGINE_SCHEMA_VERSION);
        for table in ["session_docs", "session_doc_chunks"] {
            let ddl: String = conn
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type='table' AND name=?1",
                    params![table],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(
                !ddl.to_ascii_uppercase().contains("WITHOUT ROWID"),
                "{table} still uses WITHOUT ROWID: {ddl}"
            );
        }
        let idx_exists: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='idx_doc_chunks_offset'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(idx_exists, 1);

        let (meta_blob, meta_len, meta_ts): (Vec<u8>, i64, i64) = conn
            .query_row(
                "SELECT payload_blob, raw_len, updated_at_ms FROM session_docs WHERE session_id='s1' AND doc_kind='display_meta'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(meta_blob, big);
        assert_eq!(meta_len, big.len() as i64);
        assert_eq!(meta_ts, 11);

        let (hdr_blob, hdr_len): (Vec<u8>, i64) = conn
            .query_row(
                "SELECT payload_blob, raw_len FROM session_docs WHERE session_id='s1' AND doc_kind='display_log'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(hdr_blob.is_empty());
        assert_eq!(hdr_len, 5);

        let chunk: Vec<u8> = conn
            .query_row(
                "SELECT payload FROM session_doc_chunks WHERE session_id='s1' AND doc_kind='display_log' AND chunk_idx=0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(chunk, b"hello");

        // Re-running migration at v7 is a no-op.
        migrate_shard(&mut conn).unwrap();
    }

    #[test]
    fn memory_adaptive_shard_and_mmap_thresholds() {
        use super::{
            mmap_pragma_sql_for, recommended_shard_count_for, DEFAULT_SHARD_COUNT, GIB, MIB,
        };
        use crate::sys_mem::{parse_cgroup_limit_bytes, parse_meminfo_total_bytes};
        assert_eq!(recommended_shard_count_for(None), DEFAULT_SHARD_COUNT);
        assert_eq!(recommended_shard_count_for(Some(256 * MIB)), 1);
        assert_eq!(recommended_shard_count_for(Some(512 * MIB - 1)), 1);
        assert_eq!(recommended_shard_count_for(Some(512 * MIB)), 4);
        assert_eq!(recommended_shard_count_for(Some(1024 * MIB)), 4);
        assert_eq!(recommended_shard_count_for(Some(3 * GIB)), 4);
        assert_eq!(recommended_shard_count_for(Some(4 * GIB)), 4);
        assert_eq!(recommended_shard_count_for(Some(4 * GIB + 1)), 8);
        assert_eq!(recommended_shard_count_for(Some(16 * GIB)), 8);

        assert_eq!(mmap_pragma_sql_for(true, None), "PRAGMA mmap_size = 0;");
        assert_eq!(
            mmap_pragma_sql_for(true, Some(16 * GIB)),
            "PRAGMA mmap_size = 0;"
        );
        assert_eq!(
            mmap_pragma_sql_for(false, Some(512 * MIB)),
            "PRAGMA mmap_size = 0;"
        );
        assert_eq!(
            mmap_pragma_sql_for(false, Some(4 * GIB)),
            "PRAGMA mmap_size = 0;"
        );
        assert_eq!(
            mmap_pragma_sql_for(false, Some(4 * GIB + 1)),
            "PRAGMA mmap_size = 268435456;"
        );
        assert_eq!(
            mmap_pragma_sql_for(false, None),
            "PRAGMA mmap_size = 268435456;"
        );

        assert_eq!(
            parse_meminfo_total_bytes("MemTotal:       524288 kB\nMemFree: 12345 kB\n"),
            Some(512 * MIB)
        );
        assert_eq!(parse_meminfo_total_bytes("MemFree: 12345 kB\n"), None);
        assert_eq!(parse_cgroup_limit_bytes("max\n"), None);
        assert_eq!(parse_cgroup_limit_bytes("0\n"), None);
        assert_eq!(parse_cgroup_limit_bytes("9223372036854771712\n"), None);
        assert_eq!(parse_cgroup_limit_bytes("402653184\n"), Some(384 * MIB));
    }

    #[test]
    fn lazy_shards_open_on_demand_and_evict_when_idle() {
        use super::{io_err, ShardedSqliteEngine};
        let dir = tempfile::tempdir().unwrap();
        let engine = ShardedSqliteEngine::open(dir.path(), Some(4)).unwrap();
        assert_eq!(
            engine.open_shard_count(),
            0,
            "opening engine must not eagerly open shard databases"
        );
        engine.incremental_vacuum_open(50).unwrap();
        assert_eq!(
            engine.open_shard_count(),
            0,
            "startup incremental vacuum must not wake cold shard databases"
        );

        let shard = engine.shard("session-alpha").unwrap();
        assert_eq!(engine.open_shard_count(), 1);
        shard
            .write_immediate(|tx| {
                tx.execute(
                    "INSERT INTO session_heads (id, generation, next_seq, meta_json, updated_at_ms)
                     VALUES ('session-alpha', 1, 1, '{}', 1000)",
                    [],
                )
                .map_err(io_err)?;
                Ok(())
            })
            .unwrap();

        // Held Arc prevents premature eviction.
        assert_eq!(
            engine.evict_idle_shards(std::time::Duration::from_nanos(1)),
            0
        );
        drop(shard);

        std::thread::sleep(std::time::Duration::from_millis(5));
        assert_eq!(
            engine.evict_idle_shards(std::time::Duration::from_millis(1)),
            1
        );
        assert_eq!(engine.open_shard_count(), 0);

        // Reopening preserves committed data.
        let reopened = engine.shard("session-alpha").unwrap();
        let exists: i64 = reopened
            .with_reader(|conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM session_heads WHERE id = 'session-alpha'",
                    [],
                    |r| r.get(0),
                )
                .map_err(io_err)
            })
            .unwrap();
        assert_eq!(exists, 1);
        drop(reopened);
        engine.graceful_shutdown();
    }
}
