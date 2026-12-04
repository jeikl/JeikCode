//! `MemoryStore` — ported VERBATIM from `jeikcode_core::config::memory` (the only
//! change: `global()` resolves the root via [`super::config_dir`] instead of
//! `Config::config_dir`, the standard L1 decoupling). Byte-compatible with
//! production's `memory.md` files: same `- ` bullet format, same 64KB tail-read cap,
//! same merged-prompt header and 4000-char truncation — old and new stacks read and
//! write the same memory (caveat for `sudo`: see [`super::config_dir`]).

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const MAX_MEMORY_FILE_SIZE: u64 = 64 * 1024;
const DEFAULT_CHAR_LIMIT: usize = 4000;

pub struct MemoryStore {
    path: PathBuf,
}

/// Resolve the project-scope memory file. `override_dir` = the value of
/// `JEIKCODE_PROJECT_MEMORY_DIR` (None/empty → default ".jeikcode"). A relative value
/// nests under `project_root`; an absolute value is used as-is (std `Path::join`
/// semantics). `memory.md` is appended in either case.
fn project_memory_path(project_root: &Path, override_dir: Option<&str>) -> PathBuf {
    if let Some(d) = override_dir.filter(|s| !s.is_empty()) {
        return project_root.join(d).join("memory.md");
    }
    jeikcode_config::util::project_preferences_dir(project_root).join("memory.md")
}

impl MemoryStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// 解析并自动迁移全局记忆文件（`~/.jeikcode/memory.md` -> `~/.jeikcode/preferences/memory.md`）。
    pub fn global_in(config_dir: &Path) -> Self {
        let legacy = config_dir.join("memory.md");
        let target = jeikcode_config::util::preferences_dir_in(config_dir).join("memory.md");
        jeikcode_config::util::migrate_legacy_file(&legacy, &target);
        Self::new(target)
    }

    pub fn global() -> Self {
        let dir = super::config_dir();
        Self::global_in(&dir)
    }

    /// 解析并自动迁移项目记忆文件（`.jeikcode/memory.md` -> `.jeikcode/preferences/memory.md`）。
    pub fn project_in(project_root: &Path, override_dir: Option<&str>) -> Self {
        let target = project_memory_path(project_root, override_dir);
        if override_dir.filter(|s| !s.is_empty()).is_none() {
            let legacy = project_root.join(".jeikcode").join("memory.md");
            jeikcode_config::util::migrate_legacy_file(&legacy, &target);
        }
        Self::new(target)
    }

    /// Project-scope store. Honors `JEIKCODE_PROJECT_MEMORY_DIR`; defaults to `.jeikcode/preferences`.
    pub fn project(project_root: &Path) -> Self {
        let override_dir = std::env::var("JEIKCODE_PROJECT_MEMORY_DIR").ok();
        Self::project_in(project_root, override_dir.as_deref())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Vec<String> {
        let content = match fs::metadata(&self.path) {
            Ok(meta) => {
                if meta.len() > MAX_MEMORY_FILE_SIZE {
                    let bytes = fs::read(&self.path).unwrap_or_default();
                    let start = bytes.len().saturating_sub(MAX_MEMORY_FILE_SIZE as usize);
                    // Scan forward to the next newline to avoid splitting UTF-8 chars
                    let safe_start = bytes[start..]
                        .iter()
                        .position(|&b| b == b'\n')
                        .map(|pos| start + pos + 1)
                        .unwrap_or(start);
                    String::from_utf8_lossy(&bytes[safe_start..]).to_string()
                } else {
                    fs::read_to_string(&self.path).unwrap_or_default()
                }
            }
            Err(_) => return Vec::new(),
        };
        content
            .lines()
            .filter_map(|line| line.trim().strip_prefix("- ").map(str::to_string))
            .collect()
    }

    pub fn append(&self, content: &str) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }

        // Read existing content to check if we need a leading newline
        let existing = fs::read_to_string(&self.path).unwrap_or_default();
        let needs_newline = !existing.is_empty() && !existing.ends_with('\n');

        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;

        if needs_newline {
            writeln!(file)?;
        }
        writeln!(file, "- {}", content.trim())
    }

    /// Append `content` only if no existing entry equals it (trimmed, ASCII-case-insensitive;
    /// non-ASCII compares exactly). Returns `Ok(true)` if written, `Ok(false)` if skipped as a
    /// duplicate. Near-duplicates are NOT detected — only exact repeats are skipped, so a
    /// genuinely new fact is never silently swallowed.
    pub fn append_deduped(&self, content: &str) -> io::Result<bool> {
        let trimmed = content.trim();
        let dup = self
            .load()
            .iter()
            .any(|e| e.trim().eq_ignore_ascii_case(trimmed));
        if dup {
            return Ok(false);
        }
        self.append(trimmed)?;
        Ok(true)
    }

    pub fn remove_matching(&self, keyword: &str) -> io::Result<Vec<String>> {
        let content = fs::read_to_string(&self.path).unwrap_or_default();
        let keyword_lower = keyword.to_lowercase();
        let mut removed = Vec::new();
        let mut kept = Vec::new();

        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("- ") && trimmed.to_lowercase().contains(&keyword_lower) {
                removed.push(trimmed[2..].to_string());
            } else {
                kept.push(line.to_string());
            }
        }

        if !removed.is_empty() {
            let mut out = kept.join("\n");
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            fs::write(&self.path, out)?;
        }

        Ok(removed)
    }

    pub fn find_matching(&self, keyword: &str) -> Vec<String> {
        let keyword_lower = keyword.to_lowercase();
        self.load()
            .into_iter()
            .filter(|entry| entry.to_lowercase().contains(&keyword_lower))
            .collect()
    }

    pub fn merged_for_prompt(
        global: &MemoryStore,
        project: &MemoryStore,
        project_name: &str,
    ) -> String {
        let global_entries = global.load();
        let project_entries = project.load();

        if global_entries.is_empty() && project_entries.is_empty() {
            return String::new();
        }

        let mut result = String::from("<memory>\n");

        if !global_entries.is_empty() {
            result.push_str("\n[Global]\n");
            for entry in &global_entries {
                result.push_str(&format!("- {}\n", entry));
            }
        }

        if !project_entries.is_empty() {
            result.push_str(&format!("\n[Project: {}]\n", project_name));
            for entry in &project_entries {
                result.push_str(&format!("- {}\n", entry));
            }
        }

        result.push_str("</memory>");
        if result.chars().count() > DEFAULT_CHAR_LIMIT {
            let truncated: String = result.chars().take(DEFAULT_CHAR_LIMIT).collect();
            format!(
                "{}\n[...truncated, run /memory to review]\n</memory>",
                truncated
            )
        } else {
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_append_creates_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryStore::new(dir.path().join("sub").join("memory.md"));
        store.append("test entry").unwrap();
        let content = fs::read_to_string(store.path()).unwrap();
        assert_eq!(content, "- test entry\n");
    }

    #[test]
    fn test_append_to_existing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.md");
        fs::write(&path, "- first\n").unwrap();
        let store = MemoryStore::new(path);
        store.append("second").unwrap();
        let entries = store.load();
        assert_eq!(entries, vec!["first", "second"]);
    }

    #[test]
    fn test_load_skips_non_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.md");
        fs::write(&path, "# Header\n\n- real entry\nnot an entry\n- another\n").unwrap();
        let store = MemoryStore::new(path);
        assert_eq!(store.load(), vec!["real entry", "another"]);
    }

    #[test]
    fn test_load_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.md");
        fs::write(&path, "").unwrap();
        let store = MemoryStore::new(path);
        assert!(store.load().is_empty());
    }

    #[test]
    fn test_load_nonexistent() {
        let store = MemoryStore::new(PathBuf::from("/nonexistent/memory.md"));
        assert!(store.load().is_empty());
    }

    #[test]
    fn test_remove_matching_case_insensitive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.md");
        fs::write(&path, "- Use tabs\n- use spaces\n- pnpm only\n").unwrap();
        let store = MemoryStore::new(path);
        let removed = store.remove_matching("use").unwrap();
        assert_eq!(removed, vec!["Use tabs", "use spaces"]);
        assert_eq!(store.load(), vec!["pnpm only"]);
    }

    #[test]
    fn test_remove_matching_no_match() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.md");
        fs::write(&path, "- keep this\n").unwrap();
        let store = MemoryStore::new(path.clone());
        let removed = store.remove_matching("nonexistent").unwrap();
        assert!(removed.is_empty());
        assert_eq!(fs::read_to_string(&path).unwrap(), "- keep this\n");
    }

    #[test]
    fn append_deduped_skips_exact_case_insensitive_duplicate() {
        let tmp = tempfile::tempdir().unwrap();
        let store = MemoryStore::new(tmp.path().join("memory.md"));
        assert_eq!(store.append_deduped("Uses tabs").unwrap(), true);
        assert_eq!(store.append_deduped("uses tabs").unwrap(), false); // 大小写不敏感完全重复 → 跳
        assert_eq!(store.append_deduped("uses spaces").unwrap(), true); // 不同内容 → 写
        assert_eq!(store.load().len(), 2);
    }

    #[test]
    fn project_memory_path_resolves_override() {
        use std::path::Path;
        let root = Path::new("/proj");
        assert_eq!(
            super::project_memory_path(root, None),
            Path::new("/proj/.jeikcode/preferences/memory.md")
        );
        assert_eq!(
            super::project_memory_path(root, Some("")),
            Path::new("/proj/.jeikcode/preferences/memory.md")
        );
        // Relative override nests under project_root.
        assert_eq!(
            super::project_memory_path(root, Some(".myapp")),
            Path::new("/proj/.myapp/memory.md")
        );
        // Absolute override is used as-is (Path::join replaces the base).
        assert_eq!(
            super::project_memory_path(root, Some("/opt/brand/mem")),
            Path::new("/opt/brand/mem/memory.md")
        );
    }

    #[test]
    fn memory_stores_auto_migrate_legacy_paths() {
        let home = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        fs::write(home.path().join("memory.md"), "- cap global\n").unwrap();
        fs::create_dir_all(proj.path().join(".jeikcode")).unwrap();
        fs::write(proj.path().join(".jeikcode/memory.md"), "- cap proj\n").unwrap();

        let g = MemoryStore::global_in(home.path());
        let p = MemoryStore::project_in(proj.path(), None);
        assert_eq!(g.load(), vec!["cap global"]);
        assert_eq!(p.load(), vec!["cap proj"]);
        assert!(home.path().join("preferences/memory.md").is_file());
        assert!(proj
            .path()
            .join(".jeikcode/preferences/memory.md")
            .is_file());
        assert!(!home.path().join("memory.md").exists());
        assert!(!proj.path().join(".jeikcode/memory.md").exists());
    }

    #[test]
    fn test_merged_for_prompt_truncation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.md");
        let long_entry = "x".repeat(5000);
        fs::write(&path, format!("- {}\n", long_entry)).unwrap();
        let store = MemoryStore::new(path);
        let empty = MemoryStore::new(PathBuf::from("/none"));
        let result = MemoryStore::merged_for_prompt(&store, &empty, "p");
        assert!(result.contains("[...truncated"));
        assert!(result.chars().count() < 5000);
    }
}
