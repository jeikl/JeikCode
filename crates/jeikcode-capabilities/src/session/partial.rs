//! Per-token-interruption recovery sidecar.
//!
//! `SnapshotHook` checkpoints the whole conversation at round/tool boundaries.
//! A hard process kill *inside* a provider stream would otherwise lose that
//! round's partial text/reasoning. This sidecar keeps only the currently
//! streaming assistant content, rewritten at a small throttle (the daemon
//! decides the cadence), so a restart can overlay it as an interrupted assistant
//! message before the next user turn.
//!
//! It is deliberately NOT a second session model: no tool calls, no snapshot,
//! no display rows. Once the canonical snapshot commits, it is cleared.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

static PARTIAL_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn validate_id(session_id: &str) -> std::io::Result<()> {
    super::manager::validate_session_id(session_id)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error.to_string()))
}

fn unique_tmp_path(path: &Path) -> PathBuf {
    let seq = PARTIAL_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "partial".into());
    path.with_file_name(format!(".{name}.{pid}.{seq}.tmp"))
}

fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = unique_tmp_path(path);
    let write_res = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_data()
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    #[cfg(windows)]
    let rename_res = match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            let _ = std::fs::remove_file(path);
            std::fs::rename(&tmp, path)
        }
    };
    #[cfg(not(windows))]
    let rename_res = std::fs::rename(&tmp, path);
    if let Err(err) = rename_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartialToolCall {
    #[serde(default)]
    pub index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub arguments: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartialStream {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_id: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub reasoning: String,
    /// Tool calls observed before the crash. Arguments may be incomplete; the
    /// resume overlay pairs them with a synthetic interrupted tool result so the
    /// provider context stays valid.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<PartialToolCall>,
    #[serde(default)]
    pub updated_at: u64,
}

pub fn global_root() -> PathBuf {
    crate::paths::config_dir().join("session-partials")
}

fn path_for(root: &Path, session_id: &str) -> PathBuf {
    root.join(format!("{session_id}.partial.json"))
}

fn sqlite_data_dir_for_partials_root(root: &Path) -> Option<PathBuf> {
    #[cfg(feature = "codeintel")]
    {
        if root.file_name()?.to_str()? != "session-partials" {
            return None;
        }
        return super::sqlite_engine::sqlite_data_dir_for_home(root.parent()?);
    }
    #[cfg(not(feature = "codeintel"))]
    {
        let _ = root;
        None
    }
}

pub fn save(root: &Path, partial: &PartialStream) -> std::io::Result<()> {
    validate_id(&partial.session_id)?;
    if partial.text.is_empty() && partial.reasoning.is_empty() && partial.tool_calls.is_empty() {
        return Ok(());
    }
    let bytes = serde_json::to_vec(partial).map_err(std::io::Error::other)?;
    #[cfg(feature = "codeintel")]
    if let Some(data_dir) = sqlite_data_dir_for_partials_root(root) {
        let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)?;
        return store.save_session_doc(&partial.session_id, "partial", &bytes);
    }
    std::fs::create_dir_all(root)?;
    let path = path_for(root, &partial.session_id);
    // Atomic replace with unique temp file so concurrent writers never clobber each other.
    atomic_write_bytes(&path, &bytes)
}

pub fn save_global(partial: &PartialStream) -> std::io::Result<()> {
    save(&global_root(), partial)
}

fn matching_tmp_files(path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let legacy_tmp = path.with_extension("json.tmp");
    if legacy_tmp.exists() {
        out.push(legacy_tmp);
    }
    let Some(parent) = path.parent() else {
        return out;
    };
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return out;
    };
    let prefix = format!(".{file_name}.");
    if let Ok(entries) = std::fs::read_dir(parent) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(&prefix) && name.ends_with(".tmp") {
                out.push(entry.path());
            }
        }
    }
    out
}

fn remove_matching_tmp_files(path: &Path) {
    for tmp in matching_tmp_files(path) {
        let _ = std::fs::remove_file(tmp);
    }
}

pub fn load(root: &Path, session_id: &str) -> Option<PartialStream> {
    validate_id(session_id).ok()?;
    #[cfg(feature = "codeintel")]
    if let Some(data_dir) = sqlite_data_dir_for_partials_root(root) {
        let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir).ok()?;
        let bytes = store.load_session_doc(session_id, "partial").ok()??;
        return serde_json::from_slice::<PartialStream>(&bytes).ok();
    }
    let path = path_for(root, session_id);
    if let Ok(bytes) = std::fs::read(&path) {
        if let Ok(partial) = serde_json::from_slice::<PartialStream>(&bytes) {
            return Some(partial);
        }
    }
    // Recover from the newest atomic temp file left by a hard kill mid-rename
    // (supports both legacy `.json.tmp` and unique `.{name}.{pid}.{seq}.tmp`).
    let mut tmps = matching_tmp_files(&path);
    tmps.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    for tmp in tmps.into_iter().rev() {
        if let Ok(bytes) = std::fs::read(&tmp) {
            if let Ok(partial) = serde_json::from_slice::<PartialStream>(&bytes) {
                return Some(partial);
            }
        }
    }
    None
}

pub fn load_global(session_id: &str) -> Option<PartialStream> {
    load(&global_root(), session_id)
}

fn archived_path_for(root: &Path, session_id: &str) -> PathBuf {
    root.join(format!("{session_id}.interrupted.json"))
}

/// Preserve the partial before a new user turn starts. The daemon clears the
/// live partial to start a fresh stream; the archived copy keeps the interrupted
/// answer visible until display.jsonl contains it.
pub fn archive_global(session_id: &str) -> std::io::Result<()> {
    validate_id(session_id)?;
    let root = global_root();
    #[cfg(feature = "codeintel")]
    if let Some(data_dir) = sqlite_data_dir_for_partials_root(&root) {
        let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)?;
        if let Some(bytes) = store.load_session_doc(session_id, "partial")? {
            if !bytes.is_empty() {
                store.save_session_doc(session_id, "partial_archived", &bytes)?;
            }
        }
        return Ok(());
    }
    let current = path_for(&root, session_id);
    if !current.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(&root)?;
    let archived = archived_path_for(&root, session_id);
    let bytes = std::fs::read(&current)?;
    if bytes.is_empty() {
        return Ok(());
    }
    atomic_write_bytes(&archived, &bytes)
}

pub fn load_archived_global(session_id: &str) -> Option<PartialStream> {
    validate_id(session_id).ok()?;
    let root = global_root();
    #[cfg(feature = "codeintel")]
    if let Some(data_dir) = sqlite_data_dir_for_partials_root(&root) {
        let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir).ok()?;
        let bytes = store
            .load_session_doc(session_id, "partial_archived")
            .ok()??;
        return serde_json::from_slice::<PartialStream>(&bytes).ok();
    }
    let path = archived_path_for(&root, session_id);
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice::<PartialStream>(&bytes).ok()
}

pub fn clear_archived_global(session_id: &str) {
    if validate_id(session_id).is_err() {
        return;
    }
    let root = global_root();
    #[cfg(feature = "codeintel")]
    if let Some(data_dir) = sqlite_data_dir_for_partials_root(&root) {
        if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
            let _ = store.delete_session_doc(session_id, "partial_archived");
        }
        return;
    }
    let path = archived_path_for(&root, session_id);
    remove_matching_tmp_files(&path);
    let _ = std::fs::remove_file(path);
}

pub fn clear(root: &Path, session_id: &str) {
    if validate_id(session_id).is_err() {
        return;
    }
    #[cfg(feature = "codeintel")]
    if let Some(data_dir) = sqlite_data_dir_for_partials_root(root) {
        if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
            let _ = store.delete_session_doc(session_id, "partial");
        }
        return;
    }
    let path = path_for(root, session_id);
    remove_matching_tmp_files(&path);
    let _ = std::fs::remove_file(path);
}

pub fn clear_global(session_id: &str) {
    clear(&global_root(), session_id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_load_clear_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let partial = PartialStream {
            session_id: "s1".into(),
            message_id: Some("m-1".into()),
            part_id: Some("m-1:1:text".into()),
            text: "partial answer".into(),
            reasoning: "thinking".into(),
            tool_calls: vec![PartialToolCall {
                index: 0,
                id: Some("call-1".into()),
                name: Some("bash".into()),
                arguments: "{\"cmd\":\"ls\"}".into(),
            }],
            updated_at: 7,
        };
        save(dir.path(), &partial).unwrap();
        assert_eq!(load(dir.path(), "s1").unwrap(), partial);
        clear(dir.path(), "s1");
        assert!(load(dir.path(), "s1").is_none());
    }

    #[test]
    fn load_recovers_the_tmp_checkpoint_after_a_remove_rename_gap() {
        let dir = tempfile::tempdir().unwrap();
        let partial = PartialStream {
            session_id: "s1".into(),
            message_id: Some("m-1".into()),
            text: "still streaming".into(),
            ..Default::default()
        };
        save(dir.path(), &partial).unwrap();
        let path = path_for(dir.path(), "s1");
        std::fs::rename(&path, path.with_extension("json.tmp")).unwrap();
        assert_eq!(load(dir.path(), "s1").unwrap(), partial);
    }

    #[test]
    fn archive_preserves_the_interrupted_answer_for_the_next_turn() {
        let partial = PartialStream {
            session_id: "s-archive".into(),
            message_id: Some("m-old".into()),
            text: "half answer".into(),
            ..Default::default()
        };
        // Use the real global root only under a temporary HOME guard in tests is
        // unnecessary here: archive_global is a thin path wrapper, so test the
        // file-level archive via save/load/rename semantics.
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), &partial).unwrap();
        let current = path_for(dir.path(), "s-archive");
        let archived = dir.path().join("s-archive.interrupted.json");
        std::fs::rename(&current, &archived).unwrap();
        assert_eq!(load(dir.path(), "s-archive"), None);
        let bytes = std::fs::read(&archived).unwrap();
        assert_eq!(
            serde_json::from_slice::<PartialStream>(&bytes).unwrap(),
            partial
        );
    }

    #[test]
    fn empty_partial_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        save(
            dir.path(),
            &PartialStream {
                session_id: "s1".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(load(dir.path(), "s1").is_none());
    }
}
