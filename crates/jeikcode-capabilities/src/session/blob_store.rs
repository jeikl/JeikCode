//! Global SHA-256 content-addressed blob pool (`data/blobs/`) storing raw uncompressed bytes
//! and a SQLite `blobs_meta` LRU/TTL index (legacy `JEIKCODE-ZSTD-V1\0` blobs remain readable).
//!
//! Converges oversized tool outputs (`tool_artifact`), deduplicated display images (`image`),
//! and static evaluation context bundles (`eval_bundle`) into a single 256-bucket shard tree:
//! `<blobs_dir>/<sha256[0..2]>/<sha256>`.
//!
//! In Stage 3, `blobs_meta` lives in `<blobs_dir>/meta.db` (`WAL` + `synchronous = NORMAL` +
//! `busy_timeout = 5000` + `auto_vacuum = INCREMENTAL`, all writes `BEGIN IMMEDIATE`), keeping
//! `data/sessions.db` clean for Stage 4 without needing a directory-walk watchdog loop.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine as _;
use jeikcode_kernel::message::{ImageContent, Message};
use rusqlite::{params, Connection, OpenFlags, TransactionBehavior};
use sha2::{Digest, Sha256};

use super::display::DisplayImage;
use super::now_ms;
use super::repo::BlobStore;

/// Prefix marking a `data/blobs/` SHA-256 image reference stored in place of inline base64.
pub const IMAGE_BLOB_REF_PREFIX: &str = "blob:";
/// Valid 1x1 transparent PNG fallback used when a referenced image blob is missing on disk.
pub const MISSING_IMAGE_PNG_BASE64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/// Private framing header for legacy `zstd`-compressed blobs (kept for read compatibility).
pub const BLOB_ZSTD_MAGIC: &[u8] = b"JEIKCODE-ZSTD-V1\0";
pub const BLOB_ZSTD_HEADER_LEN: usize = BLOB_ZSTD_MAGIC.len() + 8;

/// Avoid write amplification on hot repeated blob reads by only refreshing `last_access_ms`
/// when the stored timestamp is at least 60 seconds old.
const ACCESS_TOUCH_DEBOUNCE_MS: i64 = 60_000;
/// Trigger a cooperative background LRU/TTL pass every 128 newly written blobs
/// OR when at least 24 hours have passed since the persisted `last_prune_ms`.
const PRUNE_EVERY_NEW_BLOBS: u64 = 128;
pub const DEFAULT_BLOBS_PRUNE_INTERVAL_MS: u64 = 24 * 3600 * 1000;
/// Two-phase GC grace window after a blob's last ref is released so in-flight HTTP reads never 404.
pub const DEFAULT_BLOB_UNPIN_GRACE_MS: u64 = 24 * 3600 * 1000;

/// Default global blob pool limits (5 GiB, 20,000 unpinned blobs, 30-day TTL).
pub const DEFAULT_BLOBS_MAX_BYTES: u64 = 5 * 1024 * 1024 * 1024;
pub const DEFAULT_BLOBS_MAX_FILES: usize = 20_000;
pub const DEFAULT_BLOBS_MAX_AGE_MS: u64 = 30 * 24 * 3600 * 1000;

static BLOB_TMP_SEQ: AtomicU64 = AtomicU64::new(0);
static SHARED_BLOB_STORES: OnceLock<Mutex<HashMap<PathBuf, Arc<GlobalBlobStore>>>> =
    OnceLock::new();

/// Non-blocking count of open shared blob store handles.
pub fn shared_blob_stores_stats() -> serde_json::Value {
    let Some(map) = SHARED_BLOB_STORES.get() else {
        return serde_json::json!({ "count": 0 });
    };
    match map.try_lock() {
        Ok(guard) => serde_json::json!({ "count": guard.len() }),
        Err(_) => serde_json::json!({ "contended": true }),
    }
}

/// Logical category recorded in `blobs_meta.kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlobKind {
    Image,
    ToolArtifact,
    EvalBundle,
}

impl BlobKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::ToolArtifact => "tool_artifact",
            Self::EvalBundle => "eval_bundle",
        }
    }
}

/// Resolve the Stage 3 `data/` root corresponding to a project session bucket root.
///
/// - Production: `$JEIKCODE_HOME/sessions/<project_hash>` -> `$JEIKCODE_HOME/data/`
/// - Isolated temp dirs: `<root>` -> `<root>/.data/`
pub fn data_dir_for_sessions_root(root: &Path) -> PathBuf {
    if root.parent().and_then(|p| p.file_name()) == Some(std::ffi::OsStr::new("sessions")) {
        if let Some(home) = root.parent().and_then(|p| p.parent()) {
            return home.join("data");
        }
    }
    root.join(".data")
}

/// Resolve the `data/blobs/` directory for a project session bucket root.
pub fn default_blobs_dir_for(root: &Path) -> PathBuf {
    data_dir_for_sessions_root(root).join("blobs")
}

/// Resolve the `data/blobs/` directory corresponding to a `session-inputs/` root.
///
/// - Production: `$JEIKCODE_HOME/session-inputs` -> `$JEIKCODE_HOME/data/blobs/`
/// - Isolated temp dirs: `<root>` -> `<root>/.data/blobs/`
pub fn default_blobs_dir_for_inputs_root(root: &Path) -> PathBuf {
    if root.file_name() == Some(std::ffi::OsStr::new("session-inputs")) {
        if let Some(home) = root.parent() {
            return home.join("data").join("blobs");
        }
    }
    root.join(".data").join("blobs")
}

/// Resolve the `data/telemetry.db` path for a project session bucket root.
pub fn default_telemetry_db_path_for(root: &Path) -> PathBuf {
    data_dir_for_sessions_root(root).join("telemetry.db")
}

/// Compute lowercase 64-character SHA-256 hex digest.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Strictly validate a full lowercase SHA-256 hex digest (blocks path traversal & non-hex input).
pub fn is_valid_sha256(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Store payloads uncompressed as plain raw bytes for direct readability without zstd tooling.
/// Existing legacy `JEIKCODE-ZSTD-V1\0`-framed rows are still decoded by [`decompress_zstd_bytes`].
pub fn compress_zstd_bytes(bytes: &[u8]) -> Vec<u8> {
    bytes.to_vec()
}

/// Return raw uncompressed bytes directly, or decode a legacy `JEIKCODE-ZSTD-V1\0`-framed payload.
pub fn decompress_zstd_bytes(raw: &[u8]) -> io::Result<Vec<u8>> {
    if raw.len() >= BLOB_ZSTD_HEADER_LEN && raw.starts_with(BLOB_ZSTD_MAGIC) {
        let expected = u64::from_le_bytes(
            raw[BLOB_ZSTD_MAGIC.len()..BLOB_ZSTD_HEADER_LEN]
                .try_into()
                .expect("fixed 8-byte length"),
        );
        let decoded = zstd::stream::decode_all(&raw[BLOB_ZSTD_HEADER_LEN..])?;
        if decoded.len() as u64 != expected {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "blob zstd length mismatch",
            ));
        }
        return Ok(decoded);
    }
    Ok(raw.to_vec())
}

fn io_err_from_sqlite(error: rusqlite::Error) -> io::Error {
    io::Error::new(io::ErrorKind::Other, error.to_string())
}

fn atomic_write_blob_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "blob path has no parent"))?;
    fs::create_dir_all(parent)?;
    let seq = BLOB_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("blob");
    let tmp = parent.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
    let write_res = (|| -> io::Result<()> {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_data()
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    #[cfg(windows)]
    let rename_res = match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            if path.exists() {
                let _ = fs::remove_file(&tmp);
                return Ok(());
            }
            fs::rename(&tmp, path)
        }
    };
    #[cfg(not(windows))]
    let rename_res = fs::rename(&tmp, path);
    if let Err(err) = rename_res {
        let _ = fs::remove_file(&tmp);
        if path.exists() {
            return Ok(());
        }
        return Err(err);
    }
    Ok(())
}

/// Process-shared global content-addressed blob pool indexed by SQLite `blobs_meta`.
pub struct GlobalBlobStore {
    root: PathBuf,
    conn: Mutex<Connection>,
    new_blobs_since_prune: AtomicU64,
}

impl GlobalBlobStore {
    /// Open or create a blob store at `blobs_dir`.
    pub fn open(blobs_dir: impl Into<PathBuf>) -> io::Result<Self> {
        let root = blobs_dir.into();
        fs::create_dir_all(&root)?;
        let db_path = root.join("meta.db");
        let conn = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(io_err_from_sqlite)?;
        conn.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA temp_store = MEMORY;
             PRAGMA busy_timeout = 5000;
             PRAGMA journal_size_limit = 67108864;
             PRAGMA wal_autocheckpoint = 1000;",
        )
        .map_err(io_err_from_sqlite)?;

        let mut conn = conn;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(io_err_from_sqlite)?;
        let version: i64 = tx
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(io_err_from_sqlite)?;
        if version < 1 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS blobs_meta (
                     sha256         TEXT PRIMARY KEY,
                     kind           TEXT NOT NULL,
                     media_type     TEXT,
                     raw_bytes      INTEGER NOT NULL,
                     stored_bytes   INTEGER NOT NULL,
                     pinned         INTEGER NOT NULL DEFAULT 0,
                     created_at_ms  INTEGER NOT NULL,
                     last_access_ms INTEGER NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS idx_blobs_lru
                     ON blobs_meta(pinned, last_access_ms);",
            )
            .map_err(io_err_from_sqlite)?;
        }
        if version < 2 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS blob_refs (
                     sha256     TEXT NOT NULL,
                     owner_kind TEXT NOT NULL,
                     owner_id   TEXT NOT NULL,
                     PRIMARY KEY (sha256, owner_kind, owner_id)
                 );
                 CREATE INDEX IF NOT EXISTS idx_blob_refs_owner
                     ON blob_refs(owner_kind, owner_id);
                 CREATE TABLE IF NOT EXISTS blobs_gc_meta (
                     key   TEXT PRIMARY KEY,
                     value TEXT NOT NULL
                 );
                 PRAGMA user_version = 2;",
            )
            .map_err(io_err_from_sqlite)?;
        }
        if version < 3 {
            let has_unpinned_col = tx
                .prepare("PRAGMA table_info(blobs_meta)")
                .and_then(|mut stmt| {
                    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
                    Ok(rows.flatten().any(|name| name == "unpinned_at_ms"))
                })
                .unwrap_or(false);
            if !has_unpinned_col {
                tx.execute_batch("ALTER TABLE blobs_meta ADD COLUMN unpinned_at_ms INTEGER;")
                    .map_err(io_err_from_sqlite)?;
            }
            tx.execute_batch("PRAGMA user_version = 3;")
                .map_err(io_err_from_sqlite)?;
        }
        tx.commit().map_err(io_err_from_sqlite)?;

        Ok(Self {
            root,
            conn: Mutex::new(conn),
            new_blobs_since_prune: AtomicU64::new(0),
        })
    }

    /// Return a cached process-wide handle for `blobs_dir`.
    pub fn open_shared(blobs_dir: impl Into<PathBuf>) -> io::Result<Arc<Self>> {
        let key = blobs_dir.into();
        let cache = SHARED_BLOB_STORES.get_or_init(|| Mutex::new(HashMap::new()));
        let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = map.get(&key) {
            return Ok(Arc::clone(existing));
        }
        let store = Arc::new(Self::open(&key)?);
        map.insert(key, Arc::clone(&store));
        Ok(store)
    }

    /// Open the default `$JEIKCODE_HOME/data/blobs/` shared store.
    pub fn open_default() -> io::Result<Arc<Self>> {
        Self::open_shared(crate::paths::config_dir().join("data").join("blobs"))
    }

    /// Open the shared store mapped to a `SessionManager` bucket root.
    pub fn for_sessions_root(root: &Path) -> io::Result<Arc<Self>> {
        Self::open_shared(default_blobs_dir_for(root))
    }

    /// Remove a cached handle (useful in tests on Windows before tempdir cleanup).
    pub fn drop_shared(blobs_dir: &Path) {
        if let Some(cache) = SHARED_BLOB_STORES.get() {
            let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(blobs_dir);
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn shard_path(&self, sha256: &str) -> io::Result<PathBuf> {
        if !is_valid_sha256(sha256) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid blob sha256 digest",
            ));
        }
        Ok(self.root.join(&sha256[..2]).join(sha256))
    }

    /// Store `bytes` under its SHA-256 digest, deduplicating both file and metadata rows.
    pub fn put_typed(
        &self,
        bytes: &[u8],
        kind: BlobKind,
        media_type: Option<&str>,
    ) -> io::Result<String> {
        self.put_typed_pinned(bytes, kind, media_type, false)
    }

    /// Store `bytes` with an explicit initial pin flag (pinned blobs are never evicted by
    /// routine TTL/LRU sweeps, keeping durable chat images safe). Existing pins are preserved.
    pub fn put_typed_pinned(
        &self,
        bytes: &[u8],
        kind: BlobKind,
        media_type: Option<&str>,
        pinned: bool,
    ) -> io::Result<String> {
        let sha = sha256_hex(bytes);
        let path = self.shard_path(&sha)?;
        let now = now_ms().max(0);
        let raw_bytes = bytes.len() as i64;
        let mut wrote_new_file = false;
        {
            // Check physical existence and write inside `self.conn` so concurrent LRU/reconcile
            // sweeps cannot unlink a blob between `path.exists()` and committing `pinned = 1`.
            let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let stored_bytes = if path.exists() {
                fs::metadata(&path)
                    .map(|m| m.len() as i64)
                    .unwrap_or(raw_bytes)
            } else {
                atomic_write_blob_file(&path, bytes)?;
                wrote_new_file = true;
                raw_bytes
            };
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(io_err_from_sqlite)?;
            tx.execute(
                "INSERT INTO blobs_meta (
                     sha256, kind, media_type, raw_bytes, stored_bytes,
                     pinned, created_at_ms, last_access_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
                 ON CONFLICT(sha256) DO UPDATE SET
                     last_access_ms = excluded.last_access_ms,
                     stored_bytes = excluded.stored_bytes,
                     pinned = MAX(blobs_meta.pinned, excluded.pinned),
                     media_type = COALESCE(excluded.media_type, blobs_meta.media_type)",
                params![
                    sha,
                    kind.as_str(),
                    media_type,
                    raw_bytes,
                    stored_bytes,
                    i64::from(pinned),
                    now
                ],
            )
            .map_err(io_err_from_sqlite)?;
            tx.commit().map_err(io_err_from_sqlite)?;
        }

        if wrote_new_file {
            let count = self.new_blobs_since_prune.fetch_add(1, Ordering::Relaxed) + 1;
            if count >= PRUNE_EVERY_NEW_BLOBS {
                self.new_blobs_since_prune.store(0, Ordering::Relaxed);
                let blobs_dir = self.root.clone();
                let prune_job = move || {
                    if let Ok(store) = GlobalBlobStore::open_shared(blobs_dir) {
                        let _ = store.prune_lru_with_grace(
                            DEFAULT_BLOBS_MAX_BYTES,
                            DEFAULT_BLOBS_MAX_FILES,
                            DEFAULT_BLOBS_MAX_AGE_MS,
                            DEFAULT_BLOB_UNPIN_GRACE_MS,
                        );
                    }
                };
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    let _ = handle.spawn_blocking(prune_job);
                } else {
                    let _ = std::thread::Builder::new()
                        .name("jeikcode-blob-gc".into())
                        .spawn(prune_job);
                }
            }
        }
        Ok(sha)
    }

    fn touch_access_debounced(&self, sha256: &str) {
        let now = now_ms().max(0);
        let cutoff = now.saturating_sub(ACCESS_TOUCH_DEBOUNCE_MS);
        let Ok(mut conn) = self.conn.try_lock() else {
            return;
        };
        let Ok(tx) = conn.transaction_with_behavior(TransactionBehavior::Immediate) else {
            return;
        };
        let _ = tx.execute(
            "UPDATE blobs_meta SET last_access_ms = ?1 WHERE sha256 = ?2 AND last_access_ms < ?3",
            params![now, sha256, cutoff],
        );
        let _ = tx.commit();
    }

    /// Read full logical bytes for `sha256`, transparently decoding legacy `JEIKCODE-ZSTD-V1\0` frames.
    pub fn get_bytes(&self, sha256: &str) -> io::Result<Option<Vec<u8>>> {
        if !is_valid_sha256(sha256) {
            return Ok(None);
        }
        let path = self.shard_path(sha256)?;
        let raw = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let decoded = decompress_zstd_bytes(&raw)?;
        self.touch_access_debounced(sha256);
        Ok(Some(decoded))
    }

    /// Read raw bytes together with the stored MIME type for HTTP serving (decoding legacy zstd frames if present).
    pub fn get_typed(&self, sha256: &str) -> io::Result<Option<(Vec<u8>, Option<String>)>> {
        let Some(bytes) = self.get_bytes(sha256)? else {
            return Ok(None);
        };
        let media_type = self.conn.lock().ok().and_then(|conn| {
            conn.query_row(
                "SELECT media_type FROM blobs_meta WHERE sha256 = ?1",
                params![sha256],
                |row| row.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
        });
        Ok(Some((bytes, media_type)))
    }

    /// Read a byte slice `[offset .. min(offset + limit, len)]` from a blob.
    pub fn get_slice(
        &self,
        sha256: &str,
        offset: usize,
        limit: usize,
    ) -> io::Result<Option<Vec<u8>>> {
        let Some(bytes) = self.get_bytes(sha256)? else {
            return Ok(None);
        };
        let start = offset.min(bytes.len());
        let end = start.saturating_add(limit).min(bytes.len());
        Ok(Some(bytes[start..end].to_vec()))
    }

    /// Return the logical byte size of `sha256`, or `None` if absent or invalid.
    pub fn size(&self, sha256: &str) -> io::Result<Option<u64>> {
        if !is_valid_sha256(sha256) {
            return Ok(None);
        }
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            if let Ok(raw_bytes) = conn.query_row(
                "SELECT raw_bytes FROM blobs_meta WHERE sha256 = ?1",
                params![sha256],
                |row| row.get::<_, i64>(0),
            ) {
                if self.shard_path(sha256)?.exists() {
                    return Ok(Some(raw_bytes.max(0) as u64));
                }
            }
        }
        let path = self.shard_path(sha256)?;
        let metadata = match fs::metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if metadata.len() < BLOB_ZSTD_HEADER_LEN as u64 {
            return Ok(Some(metadata.len()));
        }
        let mut header = [0u8; BLOB_ZSTD_HEADER_LEN];
        let mut file = fs::File::open(&path)?;
        if file.read_exact(&mut header).is_err() || !header.starts_with(BLOB_ZSTD_MAGIC) {
            return Ok(Some(metadata.len()));
        }
        Ok(Some(u64::from_le_bytes(
            header[BLOB_ZSTD_MAGIC.len()..BLOB_ZSTD_HEADER_LEN]
                .try_into()
                .expect("fixed 8-byte length"),
        )))
    }

    pub fn set_pinned(&self, sha256: &str, pinned: bool) -> io::Result<()> {
        if !is_valid_sha256(sha256) {
            return Ok(());
        }
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(io_err_from_sqlite)?;
        tx.execute(
            "UPDATE blobs_meta
             SET pinned = ?1,
                 unpinned_at_ms = CASE WHEN ?1 = 1 THEN NULL ELSE unpinned_at_ms END
             WHERE sha256 = ?2",
            params![i64::from(pinned), sha256],
        )
        .map_err(io_err_from_sqlite)?;
        tx.commit().map_err(io_err_from_sqlite)?;
        Ok(())
    }

    /// Decode base64 image bytes into the global blob pool (pinned) and return `blob:<sha256>`.
    /// Leaves empty strings, existing `blob:` refs, or non-base64 payloads untouched (fail-open).
    pub fn dehydrate_image_data(&self, media_type: &str, data: &str) -> String {
        if data.is_empty() || data.starts_with(IMAGE_BLOB_REF_PREFIX) {
            return data.to_string();
        }
        let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(data) else {
            return data.to_string();
        };
        match self.put_typed_pinned(&raw, BlobKind::Image, Some(media_type), true) {
            Ok(sha) => format!("{IMAGE_BLOB_REF_PREFIX}{sha}"),
            Err(error) => {
                tracing::warn!(
                    target: "jeikcode::blob_store",
                    %error,
                    "failed to store image blob; keeping inline base64"
                );
                data.to_string()
            }
        }
    }

    /// Resolve a `blob:<sha256>` reference back to base64. Returns `None` only when a `blob:`
    /// reference is missing or unreadable on disk; legacy inline strings return `Some(data)`.
    pub fn hydrate_image_data(&self, data: &str) -> Option<String> {
        let Some(sha) = data.strip_prefix(IMAGE_BLOB_REF_PREFIX) else {
            return Some(data.to_string());
        };
        let raw = self.get_bytes(sha).ok().flatten()?;
        Some(base64::engine::general_purpose::STANDARD.encode(raw))
    }

    pub fn dehydrate_image_contents(&self, images: &mut [ImageContent]) {
        for img in images {
            if !img.data.is_empty() && !img.data.starts_with(IMAGE_BLOB_REF_PREFIX) {
                img.data = self.dehydrate_image_data(&img.media_type, &img.data);
            }
        }
    }

    pub fn hydrate_image_contents(&self, images: &mut [ImageContent]) {
        for img in images {
            if img.data.starts_with(IMAGE_BLOB_REF_PREFIX) {
                img.data = self
                    .hydrate_image_data(&img.data)
                    .unwrap_or_else(|| MISSING_IMAGE_PNG_BASE64.to_string());
            }
        }
    }

    pub fn dehydrate_display_images(&self, images: &mut [DisplayImage]) {
        for img in images {
            let needs = !img.missing
                && !img.data.is_empty()
                && !img.data.starts_with(IMAGE_BLOB_REF_PREFIX);
            if needs {
                img.data = self.dehydrate_image_data(&img.media_type, &img.data);
            }
        }
    }

    pub fn hydrate_display_images(&self, images: &mut [DisplayImage]) {
        for img in images {
            if img.data.starts_with(IMAGE_BLOB_REF_PREFIX) {
                match self.hydrate_image_data(&img.data) {
                    Some(encoded) => img.data = encoded,
                    None => {
                        img.data = MISSING_IMAGE_PNG_BASE64.to_string();
                        img.missing = true;
                    }
                }
            }
        }
    }

    /// Return a dehydrated copy only if at least one message contains inline base64 images.
    pub fn dehydrate_messages_images<'a>(&self, messages: &'a [Message]) -> Cow<'a, [Message]> {
        let needs_dehydrate = messages.iter().any(|msg| {
            msg.images
                .iter()
                .any(|img| !img.data.is_empty() && !img.data.starts_with(IMAGE_BLOB_REF_PREFIX))
        });
        if !needs_dehydrate {
            return Cow::Borrowed(messages);
        }
        let mut cloned = messages.to_vec();
        for msg in &mut cloned {
            self.dehydrate_image_contents(&mut msg.images);
        }
        Cow::Owned(cloned)
    }

    pub fn hydrate_messages_images(&self, messages: &mut [Message]) {
        for msg in messages {
            if !msg.images.is_empty() {
                self.hydrate_image_contents(&mut msg.images);
            }
        }
    }

    /// Record durable owner references for `blob:<sha256>` digests so deleting the owner
    /// or expiring its row can safely unpin unreferenced images without touching shared blobs.
    pub fn record_refs(&self, owner_kind: &str, owner_id: &str, shas: &[String]) {
        if owner_kind.is_empty() || owner_id.is_empty() || shas.is_empty() {
            return;
        }
        let Ok(mut conn) = self.conn.lock() else {
            return;
        };
        let Ok(tx) = conn.transaction_with_behavior(TransactionBehavior::Immediate) else {
            return;
        };
        for sha in shas {
            if is_valid_sha256(sha) {
                let _ = tx.execute(
                    "INSERT OR IGNORE INTO blob_refs (sha256, owner_kind, owner_id)
                     VALUES (?1, ?2, ?3)",
                    params![sha, owner_kind, owner_id],
                );
            }
        }
        let _ = tx.commit();
    }

    pub fn record_image_refs_from_messages(
        &self,
        owner_kind: &str,
        owner_id: &str,
        messages: &[Message],
    ) {
        let mut shas = Vec::new();
        for msg in messages {
            for img in &msg.images {
                if let Some(sha) = img.data.strip_prefix(IMAGE_BLOB_REF_PREFIX) {
                    shas.push(sha.to_string());
                }
            }
        }
        self.record_refs(owner_kind, owner_id, &shas);
    }

    pub fn record_image_refs_from_contents(
        &self,
        owner_kind: &str,
        owner_id: &str,
        images: &[ImageContent],
    ) {
        let shas: Vec<String> = images
            .iter()
            .filter_map(|img| img.data.strip_prefix(IMAGE_BLOB_REF_PREFIX))
            .map(str::to_string)
            .collect();
        self.record_refs(owner_kind, owner_id, &shas);
    }

    pub fn record_image_refs_from_display(
        &self,
        owner_kind: &str,
        owner_id: &str,
        images: &[DisplayImage],
    ) {
        let shas: Vec<String> = images
            .iter()
            .filter_map(|img| img.data.strip_prefix(IMAGE_BLOB_REF_PREFIX))
            .map(str::to_string)
            .collect();
        self.record_refs(owner_kind, owner_id, &shas);
    }

    /// Release all refs held by `(owner_kind, owner_id)` and unpin any blob whose ref count
    /// drops to zero. Legacy pinned blobs without `blob_refs` rows are never affected.
    pub fn release_owner_refs(&self, owner_kind: &str, owner_id: &str) -> io::Result<usize> {
        self.release_refs_where(owner_kind, owner_id, false)
    }

    /// Release all refs held by `(owner_kind, owner_id_prefix*)` (e.g. `eval_delta` rows
    /// owned by a deleted session).
    pub fn release_owner_prefix_refs(
        &self,
        owner_kind: &str,
        owner_id_prefix: &str,
    ) -> io::Result<usize> {
        self.release_refs_where(owner_kind, owner_id_prefix, true)
    }

    pub fn release_session_refs(&self, session_id: &str) {
        let _ = self.release_owner_refs("session", session_id);
        let _ = self.release_owner_prefix_refs("eval_delta", &format!("{session_id}:"));
    }

    fn release_refs_where(
        &self,
        owner_kind: &str,
        owner_key: &str,
        is_prefix: bool,
    ) -> io::Result<usize> {
        if owner_kind.is_empty() || owner_key.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(io_err_from_sqlite)?;
        let escaped_prefix = owner_key
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("{escaped_prefix}%");
        let shas: Vec<String> = {
            let sql = if is_prefix {
                "SELECT DISTINCT sha256 FROM blob_refs
                 WHERE owner_kind = ?1 AND owner_id LIKE ?2 ESCAPE '\\'"
            } else {
                "SELECT DISTINCT sha256 FROM blob_refs
                 WHERE owner_kind = ?1 AND owner_id = ?2"
            };
            let key_arg = if is_prefix {
                pattern.as_str()
            } else {
                owner_key
            };
            let mut stmt = tx.prepare(sql).map_err(io_err_from_sqlite)?;
            let rows = stmt
                .query_map(params![owner_kind, key_arg], |row| row.get::<_, String>(0))
                .map_err(io_err_from_sqlite)?;
            rows.flatten().collect()
        };
        if shas.is_empty() {
            return Ok(0);
        }
        let del_sql = if is_prefix {
            "DELETE FROM blob_refs WHERE owner_kind = ?1 AND owner_id LIKE ?2 ESCAPE '\\'"
        } else {
            "DELETE FROM blob_refs WHERE owner_kind = ?1 AND owner_id = ?2"
        };
        let key_arg = if is_prefix {
            pattern.as_str()
        } else {
            owner_key
        };
        tx.execute(del_sql, params![owner_kind, key_arg])
            .map_err(io_err_from_sqlite)?;
        let unpin_ts = now_ms().max(0);
        let mut unpinned = 0usize;
        for sha in &shas {
            let changed = tx
                .execute(
                    "UPDATE blobs_meta
                     SET pinned = 0, unpinned_at_ms = ?2
                     WHERE sha256 = ?1
                       AND pinned = 1
                       AND NOT EXISTS (
                           SELECT 1 FROM blob_refs WHERE sha256 = ?1
                       )",
                    params![sha, unpin_ts],
                )
                .map_err(io_err_from_sqlite)?;
            unpinned = unpinned.saturating_add(changed);
        }
        tx.commit().map_err(io_err_from_sqlite)?;
        Ok(unpinned)
    }

    /// Run `prune_lru` when persisted `last_prune_ms` is older than `min_interval_ms`
    /// (survives frequent process restarts unlike the in-memory new-blob counter).
    pub fn prune_lru_if_due(&self, min_interval_ms: u64) -> io::Result<Option<(usize, u64)>> {
        let now = now_ms().max(0);
        let due = {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let last = conn
                .query_row(
                    "SELECT value FROM blobs_gc_meta WHERE key = 'last_prune_ms'",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .ok()
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            now.saturating_sub(last) >= i64::try_from(min_interval_ms).unwrap_or(i64::MAX)
        };
        if !due {
            return Ok(None);
        }
        let outcome = self.prune_lru_with_grace(
            DEFAULT_BLOBS_MAX_BYTES,
            DEFAULT_BLOBS_MAX_FILES,
            DEFAULT_BLOBS_MAX_AGE_MS,
            DEFAULT_BLOB_UNPIN_GRACE_MS,
        )?;
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(io_err_from_sqlite)?;
        tx.execute(
            "INSERT INTO blobs_gc_meta (key, value) VALUES ('last_prune_ms', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![now.to_string()],
        )
        .map_err(io_err_from_sqlite)?;
        tx.commit().map_err(io_err_from_sqlite)?;
        Ok(Some(outcome))
    }

    /// Evict expired or excess unpinned blobs using the SQLite `idx_blobs_lru` index.
    ///
    /// Returns `(removed_count, freed_stored_bytes)`.
    pub fn prune_lru(
        &self,
        max_bytes: u64,
        max_files: usize,
        max_age_ms: u64,
    ) -> io::Result<(usize, u64)> {
        self.prune_lru_with_grace(max_bytes, max_files, max_age_ms, 0)
    }

    /// Two-phase LRU/TTL eviction honoring `unpin_grace_ms` after ref release so concurrent
    /// HTTP readers never race with physical blob deletion.
    pub fn prune_lru_with_grace(
        &self,
        max_bytes: u64,
        max_files: usize,
        max_age_ms: u64,
        unpin_grace_ms: u64,
    ) -> io::Result<(usize, u64)> {
        let now = now_ms().max(0);
        let cutoff = if max_age_ms > 0 {
            now.saturating_sub(i64::try_from(max_age_ms).unwrap_or(i64::MAX))
        } else {
            i64::MIN
        };
        let grace_cutoff = if unpin_grace_ms > 0 {
            now.saturating_sub(i64::try_from(unpin_grace_ms).unwrap_or(i64::MAX))
        } else {
            i64::MAX
        };

        let mut victims: Vec<(String, u64)> = Vec::new();
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            if max_age_ms > 0 {
                // Use tiered retention when called with the default 30-day policy:
                // eval_bundle = 7d, tool_artifact = 14d, image = 30d.
                let use_tiered = max_age_ms == DEFAULT_BLOBS_MAX_AGE_MS;
                let eval_cutoff = now.saturating_sub(7 * 24 * 3600 * 1000);
                let tool_cutoff = now.saturating_sub(14 * 24 * 3600 * 1000);
                let mut stmt = conn
                    .prepare(
                        "SELECT sha256, stored_bytes, kind, last_access_ms
                         FROM blobs_meta
                         WHERE pinned = 0
                           AND (unpinned_at_ms IS NULL OR unpinned_at_ms <= ?1)
                         ORDER BY last_access_ms ASC",
                    )
                    .map_err(io_err_from_sqlite)?;
                let rows = stmt
                    .query_map(params![grace_cutoff], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, i64>(1)?.max(0) as u64,
                            row.get::<_, String>(2)?,
                            row.get::<_, i64>(3)?,
                        ))
                    })
                    .map_err(io_err_from_sqlite)?;
                for row in rows.flatten() {
                    let kind_cutoff = if use_tiered {
                        match row.2.as_str() {
                            "eval_bundle" => eval_cutoff,
                            "tool_artifact" => tool_cutoff,
                            _ => cutoff,
                        }
                    } else {
                        cutoff
                    };
                    if row.3 < kind_cutoff {
                        victims.push((row.0, row.1));
                    }
                }
            }

            let expired_set: std::collections::HashSet<&str> =
                victims.iter().map(|(s, _)| s.as_str()).collect();
            let mut stmt = conn
                .prepare(
                    "SELECT sha256, stored_bytes
                     FROM blobs_meta
                     WHERE pinned = 0
                       AND (unpinned_at_ms IS NULL OR unpinned_at_ms <= ?1)
                     ORDER BY last_access_ms ASC",
                )
                .map_err(io_err_from_sqlite)?;
            let mut survivors: Vec<(String, u64)> = Vec::new();
            let rows = stmt
                .query_map(params![grace_cutoff], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?.max(0) as u64,
                    ))
                })
                .map_err(io_err_from_sqlite)?;
            for row in rows.flatten() {
                if !expired_set.contains(row.0.as_str()) {
                    survivors.push(row);
                }
            }
            let mut total_bytes: u64 = survivors.iter().map(|(_, b)| *b).sum();
            let mut remaining = survivors.len();
            for (sha, bytes) in survivors {
                if remaining <= max_files && total_bytes <= max_bytes {
                    break;
                }
                victims.push((sha, bytes));
                remaining = remaining.saturating_sub(1);
                total_bytes = total_bytes.saturating_sub(bytes);
            }
        }

        if victims.is_empty() {
            return Ok((0, 0));
        }

        let mut removed = 0usize;
        let mut freed = 0u64;
        {
            // Keep `self.conn` held across victim verification, file unlink, and guarded DELETE
            // so `put_typed_pinned` cannot concurrently pin a blob as it is being evicted.
            let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let mut deleted_shas = Vec::with_capacity(victims.len());
            for (sha, bytes) in victims {
                let still_unpinned = conn
                    .query_row(
                        "SELECT 1 FROM blobs_meta
                         WHERE sha256 = ?1 AND pinned = 0
                           AND (unpinned_at_ms IS NULL OR unpinned_at_ms <= ?2)",
                        params![sha, grace_cutoff],
                        |_| Ok(()),
                    )
                    .is_ok();
                if !still_unpinned {
                    continue;
                }
                if let Ok(path) = self.shard_path(&sha) {
                    match fs::remove_file(&path) {
                        Ok(()) => {
                            removed += 1;
                            freed = freed.saturating_add(bytes);
                            deleted_shas.push(sha);
                        }
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {
                            deleted_shas.push(sha);
                        }
                        Err(_) => {}
                    }
                }
            }
            if !deleted_shas.is_empty() {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(io_err_from_sqlite)?;
                for sha in &deleted_shas {
                    let _ = tx.execute(
                        "DELETE FROM blobs_meta WHERE sha256 = ?1 AND pinned = 0",
                        params![sha],
                    );
                }
                tx.commit().map_err(io_err_from_sqlite)?;
                let _ = super::sqlite_engine::run_incremental_vacuum(&conn, 500);
            }
        }

        Ok((removed, freed))
    }

    /// Release `blob_refs` strictly for sessions explicitly marked deleted in `catalog.db`,
    /// avoiding any race with brand-new in-flight sessions or unsaved drafts lacking a catalog row.
    pub fn release_deleted_session_refs(
        &self,
        deleted_session_ids: &std::collections::HashSet<String>,
    ) -> io::Result<usize> {
        if deleted_session_ids.is_empty() {
            return Ok(0);
        }
        let now = now_ms().max(0);
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let owned_refs: Vec<(String, String, String)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT sha256, owner_kind, owner_id FROM blob_refs
                     WHERE owner_kind IN ('session', 'eval_delta')",
                )
                .map_err(io_err_from_sqlite)?;
            let out = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(io_err_from_sqlite)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(io_err_from_sqlite)?;
            out
        };
        let stale: Vec<(String, String, String)> = owned_refs
            .into_iter()
            .filter(|(_, owner_kind, owner_id)| {
                let sid = if owner_kind == "eval_delta" {
                    owner_id.split(':').next().unwrap_or(owner_id.as_str())
                } else {
                    owner_id.as_str()
                };
                deleted_session_ids.contains(sid)
            })
            .collect();
        if stale.is_empty() {
            return Ok(0);
        }
        let mut removed = 0usize;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(io_err_from_sqlite)?;
        for (sha, owner_kind, owner_id) in stale {
            removed += tx
                .execute(
                    "DELETE FROM blob_refs
                     WHERE sha256 = ?1 AND owner_kind = ?2 AND owner_id = ?3",
                    params![sha, owner_kind, owner_id],
                )
                .map_err(io_err_from_sqlite)?;
            let _ = tx.execute(
                "UPDATE blobs_meta
                 SET pinned = 0, unpinned_at_ms = COALESCE(unpinned_at_ms, ?2)
                 WHERE sha256 = ?1
                   AND NOT EXISTS (SELECT 1 FROM blob_refs WHERE sha256 = ?1)",
                params![sha, now],
            );
        }
        tx.commit().map_err(io_err_from_sqlite)?;
        Ok(removed)
    }

    /// Reconcile physical files under `blobs/00..ff/` against `blobs_meta` and optionally prune
    /// `blob_refs` rows whose `owner_kind = 'session'` or `'eval_delta'` no longer belongs to
    /// `valid_session_ids`. Returns `(orphan_files_removed, dangling_refs_removed, dangling_meta_removed)`.
    pub fn reconcile_orphans_and_dangling_refs(
        &self,
        valid_session_ids: Option<&std::collections::HashSet<String>>,
    ) -> io::Result<(usize, usize, usize)> {
        let now = now_ms().max(0);
        let grace_cutoff =
            now.saturating_sub(i64::try_from(DEFAULT_BLOB_UNPIN_GRACE_MS).unwrap_or(0));

        let mut dangling_refs = 0usize;
        {
            let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(valid_ids) = valid_session_ids {
                let owned_refs: Vec<(String, String, String)> = {
                    let mut stmt = conn
                        .prepare(
                            "SELECT sha256, owner_kind, owner_id FROM blob_refs
                             WHERE owner_kind IN ('session', 'eval_delta')",
                        )
                        .map_err(io_err_from_sqlite)?;
                    let out = stmt
                        .query_map([], |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                            ))
                        })
                        .map_err(io_err_from_sqlite)?
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .map_err(io_err_from_sqlite)?;
                    out
                };
                let stale: Vec<(String, String, String)> = owned_refs
                    .into_iter()
                    .filter(|(_, owner_kind, owner_id)| {
                        let sid = if owner_kind == "eval_delta" {
                            owner_id.split(':').next().unwrap_or(owner_id.as_str())
                        } else {
                            owner_id.as_str()
                        };
                        !valid_ids.contains(sid)
                    })
                    .collect();
                if !stale.is_empty() {
                    let tx = conn
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .map_err(io_err_from_sqlite)?;
                    for (sha, owner_kind, owner_id) in stale {
                        dangling_refs += tx
                            .execute(
                                "DELETE FROM blob_refs
                                 WHERE sha256 = ?1 AND owner_kind = ?2 AND owner_id = ?3",
                                params![sha, owner_kind, owner_id],
                            )
                            .map_err(io_err_from_sqlite)?;
                        let _ = tx.execute(
                            "UPDATE blobs_meta
                             SET pinned = 0, unpinned_at_ms = COALESCE(unpinned_at_ms, ?2)
                             WHERE sha256 = ?1
                               AND NOT EXISTS (SELECT 1 FROM blob_refs WHERE sha256 = ?1)",
                            params![sha, now],
                        );
                    }
                    tx.commit().map_err(io_err_from_sqlite)?;
                }
            }
        }

        // Collect aged physical candidates outside `self.conn`, then verify & delete inside
        // `self.conn` so concurrent `put_typed_pinned` calls can never race with unlinks.
        let mut aged_files: Vec<(String, PathBuf)> = Vec::new();
        if let Ok(buckets) = fs::read_dir(&self.root) {
            for bucket in buckets.flatten() {
                let bname = bucket.file_name();
                let Some(bstr) = bname.to_str() else {
                    continue;
                };
                if bstr.len() != 2 || !bstr.bytes().all(|b| b.is_ascii_hexdigit()) {
                    continue;
                }
                let Ok(files) = fs::read_dir(bucket.path()) else {
                    continue;
                };
                for file in files.flatten() {
                    let fname = file.file_name();
                    let Some(fstr) = fname.to_str() else {
                        continue;
                    };
                    if fstr.len() != 64 || !fstr.bytes().all(|b| b.is_ascii_hexdigit()) {
                        continue;
                    }
                    let is_old = file
                        .metadata()
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX) <= grace_cutoff)
                        .unwrap_or(false);
                    if is_old {
                        aged_files.push((fstr.to_string(), file.path()));
                    }
                }
            }
        }

        let mut orphan_files = 0usize;
        let mut dangling_meta = 0usize;
        {
            let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let tracked: std::collections::HashSet<String> = {
                let mut stmt = conn
                    .prepare("SELECT sha256 FROM blobs_meta")
                    .map_err(io_err_from_sqlite)?;
                let out = stmt
                    .query_map([], |row| row.get::<_, String>(0))
                    .map_err(io_err_from_sqlite)?
                    .collect::<rusqlite::Result<std::collections::HashSet<_>>>()
                    .map_err(io_err_from_sqlite)?;
                out
            };
            for (sha, path) in aged_files {
                if !tracked.contains(&sha) && fs::remove_file(&path).is_ok() {
                    orphan_files += 1;
                }
            }

            let unpinned_candidates: Vec<String> = {
                let mut stmt = conn
                    .prepare("SELECT sha256 FROM blobs_meta WHERE pinned = 0")
                    .map_err(io_err_from_sqlite)?;
                let out = stmt
                    .query_map([], |row| row.get::<_, String>(0))
                    .map_err(io_err_from_sqlite)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(io_err_from_sqlite)?;
                out
            };
            let mut missing_meta = Vec::new();
            for sha in unpinned_candidates {
                if let Ok(path) = self.shard_path(&sha) {
                    if !path.exists() {
                        missing_meta.push(sha);
                    }
                }
            }
            if !missing_meta.is_empty() {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(io_err_from_sqlite)?;
                for sha in missing_meta {
                    dangling_meta += tx
                        .execute(
                            "DELETE FROM blobs_meta WHERE sha256 = ?1 AND pinned = 0",
                            params![sha],
                        )
                        .map_err(io_err_from_sqlite)?;
                }
                tx.commit().map_err(io_err_from_sqlite)?;
            }
        }

        Ok((orphan_files, dangling_refs, dangling_meta))
    }

    #[cfg(test)]
    fn set_last_access_ms_for_test(&self, sha256: &str, ts_ms: i64) {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        tx.execute(
            "UPDATE blobs_meta SET last_access_ms = ?1 WHERE sha256 = ?2",
            params![ts_ms, sha256],
        )
        .unwrap();
        tx.commit().unwrap();
    }
}

impl BlobStore for GlobalBlobStore {
    fn put(&self, bytes: &[u8]) -> io::Result<String> {
        self.put_typed(bytes, BlobKind::ToolArtifact, None)
    }

    fn get(&self, id: &str, offset: usize, limit: usize) -> io::Result<Option<Vec<u8>>> {
        self.get_slice(id, offset, limit)
    }

    fn pin(&self, id: &str) -> io::Result<()> {
        self.set_pinned(id, true)
    }

    fn unpin(&self, id: &str) -> io::Result<()> {
        self.set_pinned(id, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_get_dedup_zstd_and_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let store = GlobalBlobStore::open(dir.path().join("blobs")).unwrap();

        let text = "line payload repeated for zstd compression\n".repeat(400);
        let id1 = store
            .put_typed(
                text.as_bytes(),
                BlobKind::EvalBundle,
                Some("application/json"),
            )
            .unwrap();
        let id2 = store
            .put_typed(text.as_bytes(), BlobKind::ToolArtifact, None)
            .unwrap();
        assert_eq!(id1, id2);
        assert!(is_valid_sha256(&id1));

        let shard = dir.path().join("blobs").join(&id1[..2]).join(&id1);
        let raw_on_disk = fs::read(&shard).unwrap();
        assert!(!raw_on_disk.starts_with(BLOB_ZSTD_MAGIC));
        assert_eq!(raw_on_disk, text.as_bytes());

        assert_eq!(store.get_bytes(&id1).unwrap().unwrap(), text.as_bytes());
        assert_eq!(
            store.get_slice(&id1, 5, 7).unwrap().unwrap(),
            text.as_bytes()[5..12].to_vec()
        );
        assert_eq!(store.size(&id1).unwrap(), Some(text.len() as u64));

        // Legacy zstd-framed blobs must remain transparently readable.
        let legacy_text = "legacy compressed blob payload\n".repeat(100);
        let legacy_compressed = zstd::bulk::compress(legacy_text.as_bytes(), 1).unwrap();
        let mut legacy_framed = Vec::with_capacity(BLOB_ZSTD_HEADER_LEN + legacy_compressed.len());
        legacy_framed.extend_from_slice(BLOB_ZSTD_MAGIC);
        legacy_framed.extend_from_slice(&(legacy_text.len() as u64).to_le_bytes());
        legacy_framed.extend_from_slice(&legacy_compressed);
        let legacy_sha = sha256_hex(legacy_text.as_bytes());
        let legacy_path = dir
            .path()
            .join("blobs")
            .join(&legacy_sha[..2])
            .join(&legacy_sha);
        fs::create_dir_all(legacy_path.parent().unwrap()).unwrap();
        fs::write(&legacy_path, &legacy_framed).unwrap();
        assert_eq!(
            store.get_bytes(&legacy_sha).unwrap().unwrap(),
            legacy_text.as_bytes()
        );
        assert_eq!(
            store.size(&legacy_sha).unwrap(),
            Some(legacy_text.len() as u64)
        );

        assert!(store.get_bytes("../escape").unwrap().is_none());
        assert!(store.size("not-a-sha").unwrap().is_none());
        assert!(store.get_bytes(&"0".repeat(64)).unwrap().is_none());
    }

    #[test]
    fn sql_lru_and_ttl_eviction_respect_pinned_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let store = GlobalBlobStore::open(dir.path().join("blobs")).unwrap();

        let old_unpinned = store
            .put_typed(b"old-unpinned", BlobKind::Image, None)
            .unwrap();
        let old_pinned = store
            .put_typed(b"old-pinned", BlobKind::ToolArtifact, None)
            .unwrap();
        let fresh = store
            .put_typed(b"fresh-blob", BlobKind::ToolArtifact, None)
            .unwrap();

        let very_old = now_ms().max(0) - 40 * 24 * 3600 * 1000;
        store.set_last_access_ms_for_test(&old_unpinned, very_old);
        store.set_last_access_ms_for_test(&old_pinned, very_old);
        store.set_pinned(&old_pinned, true).unwrap();

        let (removed, freed) = store
            .prune_lru(u64::MAX, 100, 30 * 24 * 3600 * 1000)
            .unwrap();
        assert_eq!(removed, 1);
        assert!(freed > 0);
        assert!(store.get_bytes(&old_unpinned).unwrap().is_none());
        assert_eq!(
            store.get_bytes(&old_pinned).unwrap().unwrap(),
            b"old-pinned"
        );
        assert_eq!(store.get_bytes(&fresh).unwrap().unwrap(), b"fresh-blob");

        // File-count LRU cap drops `fresh` before pinned `old_pinned`.
        let (removed2, _) = store.prune_lru(u64::MAX, 0, 0).unwrap();
        assert_eq!(removed2, 1);
        assert!(store.get_bytes(&fresh).unwrap().is_none());
        assert!(store.get_bytes(&old_pinned).unwrap().is_some());
    }

    #[test]
    fn chat_image_dehydration_deduplicates_pins_and_hydrates_losslessly() {
        let dir = tempfile::tempdir().unwrap();
        let store = GlobalBlobStore::open(dir.path().join("blobs")).unwrap();
        let raw_png = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];
        let b64 = base64::engine::general_purpose::STANDARD.encode(&raw_png);

        let mut msg = Message::user("check screenshot");
        msg.images.push(ImageContent::new("image/png", &b64));
        let dehydrated = store.dehydrate_messages_images(std::slice::from_ref(&msg));
        let blob_ref = dehydrated[0].images[0].data.clone();
        assert!(blob_ref.starts_with(IMAGE_BLOB_REF_PREFIX));
        // Live original message must never be mutated.
        assert_eq!(msg.images[0].data, b64);

        let mut disp = vec![DisplayImage {
            media_type: "image/png".into(),
            data: b64.clone(),
            missing: false,
        }];
        store.dehydrate_display_images(&mut disp);
        assert_eq!(disp[0].data, blob_ref);

        // Pinned chat image survives aggressive TTL/count pruning.
        let (removed, _) = store.prune_lru(0, 0, 1).unwrap();
        assert_eq!(removed, 0);

        let mut hydrated_msgs = dehydrated.into_owned();
        store.hydrate_messages_images(&mut hydrated_msgs);
        assert_eq!(hydrated_msgs[0].images[0].data, b64);

        store.hydrate_display_images(&mut disp);
        assert_eq!(disp[0].data, b64);
        assert!(!disp[0].missing);

        // Missing blob falls back gracefully without leaking raw `blob:` ref.
        let mut missing_disp = vec![DisplayImage {
            media_type: "image/png".into(),
            data: format!("{IMAGE_BLOB_REF_PREFIX}{}", "f".repeat(64)),
            missing: false,
        }];
        store.hydrate_display_images(&mut missing_disp);
        assert!(missing_disp[0].missing);
        assert_eq!(missing_disp[0].data, MISSING_IMAGE_PNG_BASE64);
    }

    #[test]
    fn snapshot_and_inputs_persist_blob_refs_and_hydrate_on_read() {
        let dir = tempfile::tempdir().unwrap();
        let sessions_dir = dir.path().join("sessions").join("proj");
        let inputs_dir = dir.path().join("session-inputs");
        let mgr = super::super::manager::SessionManager::with_root(&sessions_dir);
        let raw_png = vec![0x89, 0x50, 0x4E, 0x47, 9, 8, 7, 6];
        let b64 = base64::engine::general_purpose::STANDARD.encode(&raw_png);
        let expected_sha = sha256_hex(&raw_png);
        let expected_ref = format!("{IMAGE_BLOB_REF_PREFIX}{expected_sha}");

        let mut msg = Message::user("snap image");
        msg.images.push(ImageContent::new("image/png", &b64));
        let snap = jeikcode_kernel::message::SessionSnapshot::new(vec![msg]);
        mgr.save_snapshot("s-img", &snap).unwrap();
        let raw_snap = fs::read_to_string(mgr.snapshot_path("s-img").unwrap()).unwrap();
        assert!(raw_snap.contains(&expected_ref));
        assert!(!raw_snap.contains(&b64));
        let loaded = mgr.load_snapshot("s-img").unwrap();
        assert_eq!(loaded.messages[0].images[0].data, b64);

        let mut input = super::super::inputs::SessionInput {
            id: "in-1".into(),
            session_id: "s-img".into(),
            delivery: "prompt".into(),
            status: "admitted".into(),
            text: "hi".into(),
            images: vec![ImageContent::new("image/png", &b64)],
            ..Default::default()
        };
        super::super::inputs::append(&inputs_dir, &mut input).unwrap();
        let raw_in = fs::read_to_string(inputs_dir.join("s-img.jsonl")).unwrap();
        assert!(raw_in.contains(&expected_ref));
        assert!(!raw_in.contains(&b64));
        let rows = super::super::inputs::list(&inputs_dir, "s-img");
        assert_eq!(rows[0].images[0].data, b64);
        assert!(dir
            .path()
            .join("data")
            .join("blobs")
            .join(&expected_sha[..2])
            .join(&expected_sha)
            .exists());
    }

    #[test]
    fn blob_refs_keep_shared_blob_pinned_until_last_owner_released() {
        let dir = tempfile::tempdir().unwrap();
        let store = GlobalBlobStore::open(dir.path().join("blobs")).unwrap();

        let shared_sha = store
            .put_typed_pinned(b"shared-image", BlobKind::Image, Some("image/png"), true)
            .unwrap();
        let legacy_sha = store
            .put_typed_pinned(b"legacy-image", BlobKind::Image, Some("image/png"), true)
            .unwrap();
        let underscore_sha = store
            .put_typed_pinned(b"wild-image", BlobKind::Image, Some("image/png"), true)
            .unwrap();

        // Owner IDs include `_` to verify SQLite LIKE escaping prevents cross-session matches.
        store.record_refs("session", "git_pr_1", std::slice::from_ref(&shared_sha));
        store.record_refs(
            "eval_delta",
            "git_pr_1:7",
            std::slice::from_ref(&shared_sha),
        );
        store.record_refs("session", "gitXprY1", std::slice::from_ref(&shared_sha));
        store.record_refs(
            "eval_delta",
            "gitXprY1:7",
            std::slice::from_ref(&underscore_sha),
        );

        let is_pinned = |sha: &str| -> i64 {
            let conn = store.conn.lock().unwrap();
            conn.query_row(
                "SELECT pinned FROM blobs_meta WHERE sha256 = ?1",
                params![sha],
                |row| row.get(0),
            )
            .unwrap()
        };

        store.release_session_refs("git_pr_1");
        assert_eq!(is_pinned(&shared_sha), 1);
        assert_eq!(is_pinned(&underscore_sha), 1);
        assert_eq!(is_pinned(&legacy_sha), 1);

        store.release_session_refs("gitXprY1");
        assert_eq!(is_pinned(&shared_sha), 0);
        assert_eq!(is_pinned(&underscore_sha), 0);
        // Legacy pinned blob without any `blob_refs` row stays pinned.
        assert_eq!(is_pinned(&legacy_sha), 1);

        // `prune_lru_if_due` runs once and persists `last_prune_ms`.
        assert!(store
            .prune_lru_if_due(DEFAULT_BLOBS_PRUNE_INTERVAL_MS)
            .unwrap()
            .is_some());
        assert!(store
            .prune_lru_if_due(DEFAULT_BLOBS_PRUNE_INTERVAL_MS)
            .unwrap()
            .is_none());
    }
}
