//! Lightweight recent-file snapshot store for `edit` cross-file wrong-path hints.
//!
//! Keeps only the single latest snapshot for up to [`MAX_RECENT_FILES`] recently
//! touched canonical files (each capped at [`MAX_TRACKED_TEXT_BYTES`]). Historical
//! multi-version rings and 3-way auto-rebase were retired because rebasing an
//! ambiguous or stale edit onto an older snapshot can silently modify the wrong
//! site; cross-file exact-match sniffing remains read-only and high-value.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

/// Maximum number of recently modified files tracked in memory.
pub const MAX_RECENT_FILES: usize = 8;

/// Cache latest text only up to this size; larger files record only their path
/// and skip in-memory text caching and disk fallback reads.
pub const MAX_TRACKED_TEXT_BYTES: usize = 1024 * 1024;
pub const HARD_SKIP_BYTES: usize = 10 * 1024 * 1024;

/// Snapshot retention policy for one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryPlan {
    /// Retain the latest snapshot text in memory.
    Full,
    /// Above [`MAX_TRACKED_TEXT_BYTES`]; keep only the recent path entry.
    BaseOnly,
    /// Generated/lock/minified or oversized file; keep no snapshot text.
    Skip,
}

/// Decide the snapshot policy before allocating a copy.
pub fn plan_for(path: &Path, len: usize) -> HistoryPlan {
    if is_generated_path(path) || len > HARD_SKIP_BYTES {
        return HistoryPlan::Skip;
    }
    if len > MAX_TRACKED_TEXT_BYTES {
        return HistoryPlan::BaseOnly;
    }
    HistoryPlan::Full
}

fn is_generated_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "cargo.lock"
            | "poetry.lock"
            | "composer.lock"
            | "gemfile.lock"
            | "go.sum"
    ) || lower.ends_with(".min.js")
        || lower.ends_with(".min.css")
        || lower.ends_with(".map")
        || lower.ends_with(".lock")
}

#[derive(Debug, Clone)]
struct RecentFileEntry {
    path: PathBuf,
    latest: Option<Arc<str>>,
}

#[derive(Debug, Default)]
struct RecentFileStore {
    entries: VecDeque<RecentFileEntry>,
}

impl RecentFileStore {
    fn record(&mut self, canonical: PathBuf, latest: Option<Arc<str>>) {
        if let Some(pos) = self.entries.iter().position(|e| e.path == canonical) {
            self.entries.remove(pos);
        }
        self.entries.push_front(RecentFileEntry {
            path: canonical,
            latest,
        });
        while self.entries.len() > MAX_RECENT_FILES {
            self.entries.pop_back();
        }
    }

    fn touch(&mut self, canonical: PathBuf) {
        let existing_latest = self
            .entries
            .iter()
            .position(|e| e.path == canonical)
            .and_then(|pos| self.entries.remove(pos))
            .and_then(|e| e.latest);
        self.entries.push_front(RecentFileEntry {
            path: canonical,
            latest: existing_latest,
        });
        while self.entries.len() > MAX_RECENT_FILES {
            self.entries.pop_back();
        }
    }

    fn candidates_in(&self, exclude: &Path, root: &Path) -> Vec<(PathBuf, Option<Arc<str>>)> {
        self.entries
            .iter()
            .filter(|e| e.path != exclude && e.path.starts_with(root))
            .map(|e| (e.path.clone(), e.latest.clone()))
            .collect()
    }

    fn remove(&mut self, canonical: &Path) {
        if let Some(pos) = self.entries.iter().position(|e| e.path == canonical) {
            self.entries.remove(pos);
        }
    }
}

static RECENT_FILES: LazyLock<Mutex<RecentFileStore>> =
    LazyLock::new(|| Mutex::new(RecentFileStore::default()));

fn canonical_or_self(path: &Path) -> PathBuf {
    crate::pathnorm::canonicalize(path)
        .unwrap_or_else(|_| crate::pathnorm::strip_verbatim_path(path))
}

/// Record the latest snapshot for `path` (bounded to [`MAX_RECENT_FILES`]).
pub fn record_version(path: &Path, content: &str, plan: HistoryPlan) {
    let canonical = canonical_or_self(path);
    // Build the Arc outside the global lock to avoid stalling concurrent sessions.
    let latest = (plan == HistoryPlan::Full && content.len() <= MAX_TRACKED_TEXT_BYTES)
        .then(|| Arc::from(content));
    let mut store = RECENT_FILES.lock().unwrap_or_else(|e| e.into_inner());
    store.record(canonical, latest);
}

/// Record `path` as recently touched without discarding any cached latest snapshot.
pub fn record_modified_file(path: &Path) {
    let canonical = canonical_or_self(path);
    let mut store = RECENT_FILES.lock().unwrap_or_else(|e| e.into_inner());
    store.touch(canonical);
}

/// Check whether `old_string` exists verbatim in another recently modified file.
///
/// Files outside `workspace_root` are ignored: a daemon hosts sessions for
/// multiple projects, and a cross-project hint would leak another project's
/// path.
pub fn find_exact_match_in_recent_files(
    exclude_path: &Path,
    old_string: &str,
    workspace_root: &Path,
) -> Option<PathBuf> {
    if old_string.trim().is_empty() {
        return None;
    }
    let exclude_canonical = canonical_or_self(exclude_path);
    let root = canonical_or_self(workspace_root);

    let candidates = {
        let store = RECENT_FILES.lock().unwrap_or_else(|e| e.into_inner());
        store.candidates_in(&exclude_canonical, &root)
    };

    for (path, latest) in &candidates {
        if let Some(content) = latest {
            if content.contains(old_string) {
                return Some(path.clone());
            }
        }
    }

    // Bounded disk fallback outside the lock for entries whose text wasn't cached.
    for (path, latest) in candidates {
        if latest.is_some() {
            continue;
        }
        let too_large = std::fs::metadata(&path)
            .map(|meta| meta.len() > MAX_TRACKED_TEXT_BYTES as u64)
            .unwrap_or(true);
        if too_large {
            continue;
        }
        if let Ok(content) = std::fs::read_to_string(&path) {
            if content.contains(old_string) {
                return Some(path);
            }
        }
    }
    None
}

/// Remove `path` from the recent-files store (useful in tests or on file deletion).
pub fn clear_history(path: &Path) {
    let canonical = canonical_or_self(path);
    let mut store = RECENT_FILES.lock().unwrap_or_else(|e| e.into_inner());
    store.remove(&canonical);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_skips_generated_and_oversized_files() {
        assert_eq!(
            plan_for(Path::new("package-lock.json"), 10),
            HistoryPlan::Skip
        );
        assert_eq!(plan_for(Path::new("bundle.min.js"), 10), HistoryPlan::Skip);
        assert_eq!(
            plan_for(Path::new("src/main.rs"), MAX_TRACKED_TEXT_BYTES + 1),
            HistoryPlan::BaseOnly
        );
        assert_eq!(
            plan_for(Path::new("src/main.rs"), HARD_SKIP_BYTES + 1),
            HistoryPlan::Skip
        );
        assert_eq!(plan_for(Path::new("src/main.rs"), 1024), HistoryPlan::Full);
    }

    #[test]
    fn recent_file_store_caps_at_eight_entries_and_retains_latest_only() {
        let mut store = RecentFileStore::default();
        for i in 0..12 {
            store.record(
                PathBuf::from(format!("/ws/file_{i}.rs")),
                Some(Arc::from(format!("content_{i}"))),
            );
        }
        // Re-record file_10 with new content; only latest is retained.
        store.record(
            PathBuf::from("/ws/file_10.rs"),
            Some(Arc::from("updated_10")),
        );

        assert_eq!(store.entries.len(), MAX_RECENT_FILES);
        let front = store.entries.front().unwrap();
        assert_eq!(front.path, PathBuf::from("/ws/file_10.rs"));
        assert_eq!(front.latest.as_deref(), Some("updated_10"));
        assert!(store
            .entries
            .iter()
            .all(|e| e.path != PathBuf::from("/ws/file_0.rs")));
        assert!(store
            .entries
            .iter()
            .all(|e| e.path != PathBuf::from("/ws/file_3.rs")));
    }

    #[test]
    fn recent_file_store_finds_exact_match_and_respects_workspace_root() {
        let ws = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let a = ws.path().join("a.rs");
        let b = ws.path().join("b.rs");
        let outside = other.path().join("outside.rs");
        std::fs::write(&a, "fn unique_alpha_token() {}\n").unwrap();
        std::fs::write(&b, "fn beta() {}\n").unwrap();
        std::fs::write(&outside, "fn outside_secret_token() {}\n").unwrap();

        record_version(&a, "fn unique_alpha_token() {}\n", HistoryPlan::Full);
        record_version(
            &outside,
            "fn outside_secret_token() {}\n",
            HistoryPlan::Full,
        );

        let found = find_exact_match_in_recent_files(&b, "unique_alpha_token", ws.path());
        assert_eq!(found.as_deref(), Some(canonical_or_self(&a).as_path()));

        let leaked = find_exact_match_in_recent_files(&b, "outside_secret_token", ws.path());
        assert!(leaked.is_none(), "must not leak files outside workspace");

        // Updating `a` replaces its cached latest snapshot; stale text no longer matches.
        record_version(&a, "fn replaced_token() {}\n", HistoryPlan::Full);
        assert!(find_exact_match_in_recent_files(&b, "unique_alpha_token", ws.path()).is_none());
        assert_eq!(
            find_exact_match_in_recent_files(&b, "replaced_token", ws.path()).as_deref(),
            Some(canonical_or_self(&a).as_path())
        );

        clear_history(&a);
        assert!(find_exact_match_in_recent_files(&b, "replaced_token", ws.path()).is_none());
        clear_history(&outside);
    }
}
