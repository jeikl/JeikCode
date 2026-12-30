//! Storage repository seams decoupling upper layers (`daemon` / `coding` / `tuix`)
//! from concrete filesystem layouts, raw byte offsets, and `(mtime, len)` file stats.
//!
//! Stage 2 wraps the existing `SessionManager` JSON/JSONL implementation behind
//! these four narrow traits so Stage 3/4 (`data/blobs/`, `telemetry.db`, `sessions.db`)
//! can swap implementations cleanly without rewriting callers.

use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use jeikcode_kernel::message::{ContextCompactionRuntimeConfig, Message, SessionSnapshot};

use super::display::{DisplayIndexRow, DisplayMeta, DisplayRecord};
use super::eval_trace::{read_trace_records as read_trace_records_fs, TraceRecord};
use super::manager::{SessionLease, SessionManager, SessionMeta, SessionResult, SessionStoreError};
use super::model_switch_log::ModelSwitchRecord;
use super::tool_metrics::ToolMetricRecord;
use super::transcript::TurnRecord;

static SIDECAR_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Opaque change token replacing direct `std::fs::metadata` `(mtime, len)` probing in callers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RevisionToken {
    pub size_bytes: u64,
    pub mtime_ms: u64,
    pub mtime_ns: u128,
}

impl RevisionToken {
    fn from_path(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        let (mtime_ms, mtime_ns) = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| (u64::try_from(d.as_millis()).unwrap_or(0), d.as_nanos()))
            .unwrap_or((0, 0));
        Some(Self {
            size_bytes: meta.len(),
            mtime_ms,
            mtime_ns,
        })
    }

    pub fn as_ms_len_pair(self) -> (u64, u64) {
        (self.mtime_ms, self.size_bytes)
    }
}

/// Composite cache fingerprint for a session's display timeline and its index metadata.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayRevision {
    pub log: RevisionToken,
    pub meta: RevisionToken,
}

impl DisplayRevision {
    pub fn total_bytes(self) -> u64 {
        self.log.size_bytes.saturating_add(self.meta.size_bytes)
    }
}

/// Aggregate session freshness snapshot (size + latest modification time).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionFreshnessStamp {
    pub bytes: u64,
    pub mtime_ms: u64,
}

/// Health classification for a session's raw transcript storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranscriptFileState {
    Present,
    Empty,
    Missing,
    Unsafe,
    Unreadable,
    Invalid,
}

impl TranscriptFileState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::Empty => "empty",
            Self::Missing => "missing",
            Self::Unsafe => "unsafe",
            Self::Unreadable => "unreadable",
            Self::Invalid => "invalid",
        }
    }
}

/// Core session aggregate repository (meta, snapshot, sidecars, and lifecycle).
pub trait SessionRepo {
    fn has_existing_session(&self, id: &str) -> bool;
    fn meta_revision(&self, id: &str) -> RevisionToken;
    fn telemetry_revision(&self, id: &str) -> RevisionToken;
    fn disk_freshness(&self, id: &str) -> SessionFreshnessStamp;
    fn transcript_state(&self, id: &str) -> TranscriptFileState;
    fn transcript_exists_confined(&self, id: &str) -> SessionResult<bool>;
    fn has_precompact(&self, id: &str) -> bool;
    fn has_ready_precompact(
        &self,
        id: &str,
        messages: &[Message],
        used_tokens: u32,
        rt: &ContextCompactionRuntimeConfig,
        budget: u32,
        mcp_enabled: bool,
        mcp_servers: &[String],
    ) -> bool;
    fn invalidate_precompact_if_stale(&self, id: &str, messages: &[Message]);
    fn remove_precompact(&self, id: &str);
    fn read_images_sidecar_bytes(&self, id: &str) -> Option<Vec<u8>>;
    fn write_images_sidecar_bytes(&self, id: &str, bytes: &[u8]) -> SessionResult<()>;
    fn load_meta(&self, id: &str) -> SessionResult<SessionMeta>;
    fn save_meta(&self, meta: &SessionMeta) -> SessionResult<()>;
    fn load_session_snapshot(&self, id: &str) -> SessionResult<SessionSnapshot>;
    fn save_session_snapshot(&self, id: &str, snapshot: &SessionSnapshot) -> SessionResult<()>;
    fn delete_session(&self, lease: &SessionLease) -> SessionResult<()>;
}

/// Cursor-oriented timeline reader shielding callers from file paths, byte offsets, and raw stats.
pub trait TimelineReader {
    fn display_cache_key(&self, id: &str) -> String;
    fn display_revision(&self, id: &str) -> Option<DisplayRevision>;
    fn display_exceeds_bytes(&self, id: &str, max_bytes: usize) -> bool;
    fn read_display_tail_from_index(
        &self,
        id: &str,
        index: &[DisplayIndexRow],
        start: usize,
    ) -> Option<Vec<DisplayRecord>>;
    fn read_display_all(
        &self,
        id: &str,
    ) -> SessionResult<Option<(DisplayMeta, Vec<DisplayRecord>)>>;
    fn transcript_cache_key(&self, id: &str) -> String;
    fn transcript_revision(&self, id: &str) -> Option<RevisionToken>;
    fn read_transcript_turns_all(&self, id: &str) -> SessionResult<Vec<TurnRecord>>;
}

/// Content-addressed blob store seam (backed by per-session `ArtifactStore` today, `data/blobs/` in Stage 3).
pub trait BlobStore {
    fn put(&self, bytes: &[u8]) -> std::io::Result<String>;
    fn get(&self, id: &str, offset: usize, limit: usize) -> std::io::Result<Option<Vec<u8>>>;
    fn pin(&self, id: &str) -> std::io::Result<()>;
    fn unpin(&self, id: &str) -> std::io::Result<()>;
}

/// Observability & evaluation ledger seam (backed by JSONL sidecars today, `telemetry.db` in Stage 3).
pub trait TelemetryRepo {
    fn append_tool_metric_record(&self, id: &str, record: &ToolMetricRecord) -> SessionResult<()>;
    fn read_tool_metric_records(&self, id: &str) -> SessionResult<Vec<ToolMetricRecord>>;
    fn append_model_switch_record(&self, id: &str, record: &ModelSwitchRecord)
        -> SessionResult<()>;
    fn read_model_switch_records(&self, id: &str) -> SessionResult<Vec<ModelSwitchRecord>>;
    fn read_eval_trace_records(&self, id: &str) -> SessionResult<Vec<TraceRecord>>;
}

fn cache_key_for(root: &Path, id: &str) -> String {
    format!("{}\u{1f}{id}", root.to_string_lossy())
}

fn fold_freshness(path: &Path, stamp: &mut SessionFreshnessStamp) {
    let Ok(metadata) = fs::metadata(path) else {
        return;
    };
    stamp.bytes = stamp.bytes.saturating_add(metadata.len());
    if let Ok(modified) = metadata.modified() {
        if let Ok(elapsed) = modified.duration_since(UNIX_EPOCH) {
            if let Ok(ms) = u64::try_from(elapsed.as_millis()) {
                stamp.mtime_ms = stamp.mtime_ms.max(ms);
            }
        }
    }
}

impl SessionRepo for SessionManager {
    fn has_existing_session(&self, id: &str) -> bool {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
                return store.has_session(id).unwrap_or(false);
            }
        }
        self.meta_path(id).ok().is_some_and(|p| p.exists())
            || self.snapshot_path(id).ok().is_some_and(|p| p.exists())
            || self.legacy_path(id).ok().is_some_and(|p| p.exists())
    }

    fn meta_revision(&self, id: &str) -> RevisionToken {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
                if let Ok(Some((size_bytes, mtime_ms))) = store.stat_session_meta(id) {
                    return RevisionToken {
                        size_bytes,
                        mtime_ms,
                        mtime_ns: u128::from(mtime_ms) * 1_000_000,
                    };
                }
            }
            return RevisionToken::default();
        }
        self.meta_path(id)
            .ok()
            .and_then(|p| RevisionToken::from_path(&p))
            .unwrap_or_default()
    }

    fn telemetry_revision(&self, id: &str) -> RevisionToken {
        #[cfg(feature = "codeintel")]
        {
            let tpath = super::blob_store::default_telemetry_db_path_for(self.root());
            if tpath.exists() {
                if let Ok(db) = super::telemetry_db::TelemetryDb::open_shared(tpath) {
                    if let Some((updated_at_ms, rev)) = db.session_telemetry_revision(id) {
                        return RevisionToken {
                            size_bytes: rev,
                            mtime_ms: updated_at_ms,
                            mtime_ns: u128::from(updated_at_ms) * 1_000_000 + u128::from(rev),
                        };
                    }
                }
            }
        }
        self.telemetry_path(id)
            .ok()
            .and_then(|p| RevisionToken::from_path(&p))
            .unwrap_or_default()
    }

    fn disk_freshness(&self, id: &str) -> SessionFreshnessStamp {
        let mut stamp = SessionFreshnessStamp::default();
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
                if let Ok(Some((len, ms))) = store.stat_session_meta(id) {
                    stamp.bytes = stamp.bytes.saturating_add(len);
                    stamp.mtime_ms = stamp.mtime_ms.max(ms);
                }
                for kind in ["transcript", "presentation"] {
                    if let Ok(Some((len, ms))) = store.stat_session_doc(id, kind) {
                        stamp.bytes = stamp.bytes.saturating_add(len);
                        stamp.mtime_ms = stamp.mtime_ms.max(ms);
                    }
                }
            }
            let tpath = super::blob_store::default_telemetry_db_path_for(self.root());
            if tpath.exists() {
                if let Ok(db) = super::telemetry_db::TelemetryDb::open_shared(tpath) {
                    if let Some((updated_at_ms, _rev)) = db.session_telemetry_revision(id) {
                        stamp.mtime_ms = stamp.mtime_ms.max(updated_at_ms);
                    }
                }
            }
            return stamp;
        }
        for path in [
            self.snapshot_path(id),
            self.jsonl_path(id),
            self.presentation_path(id),
            self.meta_path(id),
            self.telemetry_path(id),
        ]
        .into_iter()
        .flatten()
        {
            fold_freshness(&path, &mut stamp);
        }
        #[cfg(feature = "codeintel")]
        {
            let tpath = super::blob_store::default_telemetry_db_path_for(self.root());
            if tpath.exists() {
                if let Ok(db) = super::telemetry_db::TelemetryDb::open_shared(tpath) {
                    if let Some((updated_at_ms, _rev)) = db.session_telemetry_revision(id) {
                        stamp.mtime_ms = stamp.mtime_ms.max(updated_at_ms);
                    }
                }
            }
        }
        stamp
    }

    fn transcript_state(&self, id: &str) -> TranscriptFileState {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            return match super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .and_then(|s| s.stat_session_doc(id, "transcript"))
            {
                Ok(Some((0, _))) => TranscriptFileState::Empty,
                Ok(Some(_)) => TranscriptFileState::Present,
                Ok(None) => TranscriptFileState::Missing,
                Err(_) => TranscriptFileState::Unreadable,
            };
        }
        let Ok(path) = self.jsonl_path(id) else {
            return TranscriptFileState::Invalid;
        };
        match fs::symlink_metadata(path) {
            Ok(metadata) if !metadata.file_type().is_file() => TranscriptFileState::Unsafe,
            Ok(metadata) if metadata.len() == 0 => TranscriptFileState::Empty,
            Ok(_) => TranscriptFileState::Present,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                TranscriptFileState::Missing
            }
            Err(_) => TranscriptFileState::Unreadable,
        }
    }

    fn transcript_exists_confined(&self, id: &str) -> SessionResult<bool> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir).map_err(
                |source| SessionStoreError::Io {
                    path: data_dir.clone(),
                    source,
                },
            )?;
            return Ok(store
                .stat_session_doc(id, "transcript")
                .map_err(|source| SessionStoreError::Io {
                    path: data_dir,
                    source,
                })?
                .is_some());
        }
        let path = self.jsonl_path(id)?;
        if !path.starts_with(self.root()) {
            return Err(SessionStoreError::InvalidId {
                id: id.to_string(),
                reason: "referenced session path escapes project root",
            });
        }
        Ok(path.is_file())
    }

    fn has_precompact(&self, id: &str) -> bool {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
                return store
                    .stat_session_doc(id, "precompact")
                    .ok()
                    .flatten()
                    .is_some();
            }
        }
        self.precompact_path(id).ok().is_some_and(|p| p.exists())
    }

    fn has_ready_precompact(
        &self,
        id: &str,
        messages: &[Message],
        used_tokens: u32,
        rt: &ContextCompactionRuntimeConfig,
        budget: u32,
        mcp_enabled: bool,
        mcp_servers: &[String],
    ) -> bool {
        let Ok(pre_path) = self.precompact_path(id) else {
            return false;
        };
        crate::compaction::has_ready_sidecar_on_disk(
            &pre_path,
            messages,
            used_tokens,
            rt,
            budget,
            mcp_enabled,
            mcp_servers,
        )
    }

    fn invalidate_precompact_if_stale(&self, id: &str, messages: &[Message]) {
        if let Ok(pre_path) = self.precompact_path(id) {
            let arch = self.artifacts_dir(id).ok();
            crate::compaction::invalidate_precompute_sidecar_if_stale_at(
                &pre_path,
                arch.as_deref(),
                messages,
            );
        }
    }

    fn remove_precompact(&self, id: &str) {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
                let _ = store.delete_session_doc(id, "precompact");
            }
            return;
        }
        if let Ok(path) = self.precompact_path(id) {
            let _ = fs::remove_file(path);
        }
    }

    fn read_images_sidecar_bytes(&self, id: &str) -> Option<Vec<u8>> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir).ok()?;
            return store.load_session_doc(id, "images").ok().flatten();
        }
        let path = self.path_for(id, "images.json").ok()?;
        fs::read(path).ok()
    }

    fn write_images_sidecar_bytes(&self, id: &str, bytes: &[u8]) -> SessionResult<()> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir).map_err(
                |source| SessionStoreError::Io {
                    path: data_dir.clone(),
                    source,
                },
            )?;
            return store
                .save_session_doc(id, "images", bytes)
                .map_err(|source| SessionStoreError::Io {
                    path: data_dir,
                    source,
                });
        }
        let path = self.path_for(id, "images.json")?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| SessionStoreError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let seq = SIDECAR_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!(".{id}.images.{}.{seq}.tmp", std::process::id()));
        let write_res = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(bytes)?;
            file.sync_data()
        })();
        if let Err(source) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(SessionStoreError::Io { path: tmp, source });
        }
        #[cfg(windows)]
        let rename_res = match fs::rename(&tmp, &path) {
            Ok(()) => Ok(()),
            Err(_) => {
                let _ = fs::remove_file(&path);
                fs::rename(&tmp, &path)
            }
        };
        #[cfg(not(windows))]
        let rename_res = fs::rename(&tmp, &path);
        if let Err(source) = rename_res {
            let _ = fs::remove_file(&tmp);
            return Err(SessionStoreError::Io { path, source });
        }
        Ok(())
    }

    fn load_meta(&self, id: &str) -> SessionResult<SessionMeta> {
        self.read_meta(id)
    }

    fn save_meta(&self, meta: &SessionMeta) -> SessionResult<()> {
        self.write_meta(meta)
    }

    fn load_session_snapshot(&self, id: &str) -> SessionResult<SessionSnapshot> {
        self.load_snapshot(id)
    }

    fn save_session_snapshot(&self, id: &str, snapshot: &SessionSnapshot) -> SessionResult<()> {
        self.save_snapshot(id, snapshot)
    }

    fn delete_session(&self, lease: &SessionLease) -> SessionResult<()> {
        self.delete(lease)
    }
}

impl TimelineReader for SessionManager {
    fn display_cache_key(&self, id: &str) -> String {
        cache_key_for(self.root(), id)
    }

    fn display_revision(&self, id: &str) -> Option<DisplayRevision> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir).ok()?;
            let (log_len, log_ms) = store.stat_session_doc(id, "display_log").ok()??;
            let (meta_len, meta_ms) = store.stat_session_doc(id, "display_meta").ok()??;
            return Some(DisplayRevision {
                log: RevisionToken {
                    size_bytes: log_len,
                    mtime_ms: log_ms,
                    mtime_ns: u128::from(log_ms) * 1_000_000,
                },
                meta: RevisionToken {
                    size_bytes: meta_len,
                    mtime_ms: meta_ms,
                    mtime_ns: u128::from(meta_ms) * 1_000_000,
                },
            });
        }
        let log_path = self.display_path(id).ok()?;
        let meta_path = self.display_meta_path(id).ok()?;
        Some(DisplayRevision {
            log: RevisionToken::from_path(&log_path)?,
            meta: RevisionToken::from_path(&meta_path)?,
        })
    }

    fn display_exceeds_bytes(&self, id: &str, max_bytes: usize) -> bool {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
                return store
                    .stat_session_doc(id, "display_log")
                    .ok()
                    .flatten()
                    .is_some_and(|(len, _)| len > max_bytes as u64);
            }
        }
        self.display_path(id)
            .ok()
            .and_then(|path| fs::metadata(path).ok())
            .is_some_and(|metadata| metadata.len() > max_bytes as u64)
    }

    fn read_display_tail_from_index(
        &self,
        id: &str,
        index: &[DisplayIndexRow],
        start: usize,
    ) -> Option<Vec<DisplayRecord>> {
        let total = index.len();
        let indexed_start = index.get(start)?;
        #[cfg(feature = "codeintel")]
        let bytes = if let Some((data_dir, _)) =
            super::sqlite_engine::sqlite_context_for_bucket(self.root())
        {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir).ok()?;
            store
                .load_session_doc_from_offset(id, "display_log", indexed_start.offset)
                .ok()??
        } else {
            let path = self.display_path(id).ok()?;
            let mut file = fs::File::open(path).ok()?;
            file.seek(SeekFrom::Start(indexed_start.offset)).ok()?;
            let mut buf = Vec::new();
            file.read_to_end(&mut buf).ok()?;
            buf
        };
        #[cfg(not(feature = "codeintel"))]
        let bytes = {
            let path = self.display_path(id).ok()?;
            let mut file = fs::File::open(path).ok()?;
            file.seek(SeekFrom::Start(indexed_start.offset)).ok()?;
            let mut buf = Vec::new();
            file.read_to_end(&mut buf).ok()?;
            buf
        };
        #[cfg(feature = "codeintel")]
        let blobs = super::blob_store::GlobalBlobStore::for_sessions_root(self.root()).ok();
        let records: Vec<DisplayRecord> = bytes
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .filter_map(|line| {
                let mut record = serde_json::from_slice::<DisplayRecord>(line).ok()?;
                #[cfg(feature = "codeintel")]
                if let Some(store) = &blobs {
                    store.hydrate_display_images(&mut record.images);
                }
                Some(record)
            })
            .collect();
        if records.len() != total - start {
            return None;
        }
        // A stale/same-length index must not paint the wrong window: verify every
        // parsed record against the index identity (seq + role + id).
        for (offset, record) in records.iter().enumerate() {
            let indexed = &index[start + offset];
            if record.seq != indexed.seq
                || !record.role.eq_ignore_ascii_case(&indexed.role)
                || record.id != indexed.id
            {
                return None;
            }
        }
        Some(records)
    }

    fn read_display_all(
        &self,
        id: &str,
    ) -> SessionResult<Option<(DisplayMeta, Vec<DisplayRecord>)>> {
        self.read_display(id)
    }

    fn transcript_cache_key(&self, id: &str) -> String {
        cache_key_for(self.root(), id)
    }

    fn transcript_revision(&self, id: &str) -> Option<RevisionToken> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(self.root()) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir).ok()?;
            let (size_bytes, mtime_ms) = store.stat_session_doc(id, "transcript").ok()??;
            return Some(RevisionToken {
                size_bytes,
                mtime_ms,
                mtime_ns: u128::from(mtime_ms) * 1_000_000,
            });
        }
        let path = self.jsonl_path(id).ok()?;
        RevisionToken::from_path(&path)
    }

    fn read_transcript_turns_all(&self, id: &str) -> SessionResult<Vec<TurnRecord>> {
        self.read_transcript_turns(id)
    }
}

impl TelemetryRepo for SessionManager {
    fn append_tool_metric_record(&self, id: &str, record: &ToolMetricRecord) -> SessionResult<()> {
        self.append_tool_metric(id, record)
    }

    fn read_tool_metric_records(&self, id: &str) -> SessionResult<Vec<ToolMetricRecord>> {
        self.read_tool_metrics_events(id)
    }

    fn append_model_switch_record(
        &self,
        id: &str,
        record: &ModelSwitchRecord,
    ) -> SessionResult<()> {
        self.append_model_switch(id, record)
    }

    fn read_model_switch_records(&self, id: &str) -> SessionResult<Vec<ModelSwitchRecord>> {
        self.read_model_switches(id)
    }

    fn read_eval_trace_records(&self, id: &str) -> SessionResult<Vec<TraceRecord>> {
        read_trace_records_fs(self, id)
    }
}

#[cfg(feature = "tools")]
impl BlobStore for crate::tools::output_artifact::ArtifactStore {
    fn put(&self, bytes: &[u8]) -> std::io::Result<String> {
        Self::put(self, bytes)
    }

    fn get(&self, id: &str, offset: usize, limit: usize) -> std::io::Result<Option<Vec<u8>>> {
        Self::get(self, id, offset, limit)
    }

    fn pin(&self, id: &str) -> std::io::Result<()> {
        Self::pin(self, id)
    }

    fn unpin(&self, id: &str) -> std::io::Result<()> {
        Self::unpin(self, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_repo_images_sidecar_roundtrip_and_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        assert!(!mgr.has_existing_session("s1"));
        assert_eq!(mgr.transcript_state("s1"), TranscriptFileState::Missing);
        assert!(mgr.write_images_sidecar_bytes("../escape", b"{}").is_err());
        assert!(mgr.read_images_sidecar_bytes("../escape").is_none());

        mgr.write_images_sidecar_bytes("s1", br#"{"sets":[]}"#)
            .unwrap();
        assert_eq!(
            mgr.read_images_sidecar_bytes("s1").as_deref(),
            Some(&br#"{"sets":[]}"#[..])
        );
    }

    #[test]
    fn timeline_reader_revisions_and_cache_key_stay_opaque() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        assert!(mgr.display_revision("s1").is_none());
        assert!(mgr.transcript_revision("s1").is_none());
        assert!(mgr.display_cache_key("s1").ends_with("\u{1f}s1"));
        assert!(!mgr.transcript_exists_confined("s1").unwrap());
        assert!(mgr.transcript_exists_confined("../escape").is_err());
    }
}
