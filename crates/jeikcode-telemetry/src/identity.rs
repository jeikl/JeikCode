//! Device identity. `device_id` persists in `$JEIKCODE_HOME/device_id`.

use anyhow::{Context, Result};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub fn load_or_create(jeikcode_dir: &Path) -> Result<Uuid> {
    let path = jeikcode_dir.join("device_id");
    match fs::read_to_string(&path) {
        Ok(s) => Uuid::parse_str(s.trim())
            .with_context(|| format!("device_id file corrupt at {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(jeikcode_dir)
                .with_context(|| format!("creating {}", jeikcode_dir.display()))?;
            let id = Uuid::new_v4();
            fs::write(&path, id.to_string())
                .with_context(|| format!("writing {}", path.display()))?;
            Ok(id)
        }
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// The effective user's home directory.
///
/// NOTE: this crate is the workspace's lowest layer (`jeikcode-config` depends on
/// it), so it cannot delegate to `jeikcode_config::util::real_home_dir` — that
/// would be a dependency cycle. Callers that need the authoritative rule (which
/// resolves the effective uid through the passwd database) MUST call
/// `jeikcode_config::util::real_home_dir` instead; this fallback exists only for
/// telemetry's own internals.
///
/// It deliberately does NOT consult `SUDO_USER`: the data root must depend on WHO
/// the process runs as, never on HOW it was launched.
pub fn real_home_dir() -> Option<PathBuf> {
    dirs::home_dir()
}

/// Return the JeikCode data directory, respecting the `JEIKCODE_HOME`
/// environment variable. When `JEIKCODE_HOME` is set, it IS the data root
/// (no `.jeikcode` suffix is appended). Otherwise `$HOME/.jeikcode`, or
/// `./.jeikcode` when `$HOME` cannot be resolved.
pub fn default_jeikcode_dir() -> PathBuf {
    if let Some(p) = env::var("JEIKCODE_HOME").ok().filter(|s| !s.is_empty()) {
        PathBuf::from(p)
    } else {
        let home = real_home_dir().unwrap_or_else(|| PathBuf::from("."));
        home.join(".jeikcode")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn creates_on_first_call_then_reads_same_id() {
        let dir = TempDir::new().unwrap();
        let id1 = load_or_create(dir.path()).unwrap();
        let id2 = load_or_create(dir.path()).unwrap();
        assert_eq!(id1, id2);
        assert!(dir.path().join("device_id").exists());
    }

    #[test]
    fn rejects_corrupt_file() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("device_id"), "not-a-uuid").unwrap();
        assert!(load_or_create(dir.path()).is_err());
    }

    #[test]
    fn trims_whitespace_in_file() {
        let dir = TempDir::new().unwrap();
        let id = Uuid::new_v4();
        std::fs::write(dir.path().join("device_id"), format!("{}\n\n", id)).unwrap();
        let got = load_or_create(dir.path()).unwrap();
        assert_eq!(id, got);
    }
}
