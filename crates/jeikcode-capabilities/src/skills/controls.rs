//! Persisted enable/disable state for skills, split into two standardized scopes that
//! mirror the MCP model:
//!
//! - **GLOBAL**: `$JEIKCODE_HOME/skills/disabled.json` (migrated automatically from `skills.json`)
//! - **PROJECT**: `<project>/.jeikcode/skills/disabled.json` (migrated automatically from `.jeikcode/skills.json`)
//!
//! A skill is DISABLED when EITHER scope lists its registry name (e.g. `skills:foo`).
//! Both files share ONE standard schema:
//!
//! ```json
//! { "disabled": ["skills:foo", "plugin:bar"] }
//! ```
//!
//! The store is non-destructive — it never edits a user's `SKILL.md`; disabling is a
//! pure overlay. Removing the id (or the whole file) re-enables the skill.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths::config_dir;

/// The standard on-disk shape (identical for the global and project files).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StateFile {
    #[serde(default)]
    disabled: BTreeSet<String>,
}

/// `<home>/skills/disabled.json`
pub fn global_state_path_in(home: &Path) -> PathBuf {
    home.join("skills").join("disabled.json")
}

/// `$JEIKCODE_HOME/skills/disabled.json`
pub fn global_state_path() -> PathBuf {
    global_state_path_in(&config_dir())
}

/// `<project>/.jeikcode/skills/disabled.json`
pub fn project_state_path(project_dir: &Path) -> PathBuf {
    project_dir
        .join(".jeikcode")
        .join("skills")
        .join("disabled.json")
}

fn merge_legacy_state_file(legacy: &Path, target: &Path) {
    if !legacy.is_file() {
        return;
    }
    if !target.is_file() {
        jeikcode_config::util::migrate_legacy_file(legacy, target);
        return;
    }
    let mut merged = read_set(target);
    let legacy_entries = read_set(legacy);
    let before = merged.len();
    merged.extend(legacy_entries);
    if merged.len() == before || write_set(target, &merged).is_ok() {
        if let Err(err) = std::fs::remove_file(legacy) {
            tracing::warn!(
                "[skills] failed to remove legacy `{}` after merging: {err}",
                legacy.display()
            );
        }
    }
}

/// 确保全局技能禁用清单已从旧版 `skills.json` 幂等迁移至 `skills/disabled.json`。
pub fn migrate_global_state_in(home: &Path) {
    let legacy = home.join("skills.json");
    let target = global_state_path_in(home);
    merge_legacy_state_file(&legacy, &target);
}

/// 确保项目技能禁用清单已从旧版 `.jeikcode/skills.json` 幂等迁移至 `.jeikcode/skills/disabled.json`。
pub fn migrate_project_state(project_dir: &Path) {
    let legacy = project_dir.join(".jeikcode").join("skills.json");
    let target = project_state_path(project_dir);
    merge_legacy_state_file(&legacy, &target);
}

fn read_set(path: &Path) -> BTreeSet<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return BTreeSet::new();
    };
    let clean = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let stripped = crate::control::strip_json_comments(clean);
    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        return BTreeSet::new();
    }
    match serde_json::from_str::<StateFile>(trimmed) {
        Ok(file) => file.disabled,
        Err(err) => {
            tracing::warn!(
                "[skills] failed to parse disabled state `{}`: {err}",
                path.display()
            );
            BTreeSet::new()
        }
    }
}

/// Disabled skill ids recorded in `<home>/skills/disabled.json`.
pub fn load_global_in(home: &Path) -> BTreeSet<String> {
    migrate_global_state_in(home);
    read_set(&global_state_path_in(home))
}

/// Disabled skill ids recorded in the GLOBAL scope file.
pub fn load_global() -> BTreeSet<String> {
    load_global_in(&config_dir())
}

/// Disabled skill ids recorded in the PROJECT scope file.
pub fn load_project(project_dir: &Path) -> BTreeSet<String> {
    migrate_project_state(project_dir);
    read_set(&project_state_path(project_dir))
}

/// The union the runtime applies: a skill disabled at EITHER scope is disabled.
pub fn load_disabled(project_dir: &Path) -> BTreeSet<String> {
    let mut set = load_global();
    set.extend(load_project(project_dir));
    set
}

/// Check if a skill name is considered disabled given a set of disabled IDs.
///
/// Matches within namespace boundaries:
/// - Exact match: `disabled.contains(name)`
/// - Local skills (`skills:foo` or bare `foo`): match both `skills:foo` and legacy bare `foo`
/// - Plugin skills (`plugin:foo` where namespace != `skills`): require exact `plugin:foo` match
pub fn is_skill_disabled(disabled: &BTreeSet<String>, skill_name: &str) -> bool {
    if disabled.is_empty() || skill_name.trim().is_empty() {
        return false;
    }
    if disabled.contains(skill_name) {
        return true;
    }
    match skill_name.split_once(':') {
        Some(("skills", bare)) => disabled.contains(bare),
        Some((_plugin_ns, _bare)) => false,
        None => disabled.contains(&format!("skills:{skill_name}")),
    }
}

/// Set (or clear) the disabled flag for `skill_id` at the chosen scope using an explicit config root.
pub fn set_disabled_in(
    home: &Path,
    project_dir: &Path,
    skill_id: &str,
    global: bool,
    disabled: bool,
) -> Result<(), String> {
    if skill_id.trim().is_empty() {
        return Err("skill id must not be empty".into());
    }
    let path = if global {
        migrate_global_state_in(home);
        global_state_path_in(home)
    } else {
        migrate_project_state(project_dir);
        project_state_path(project_dir)
    };
    let mut set = read_set(&path);
    if disabled {
        set.insert(skill_id.to_string());
    } else {
        set.remove(skill_id);
        match skill_id.split_once(':') {
            Some(("skills", bare)) => {
                set.remove(bare);
            }
            None => {
                set.remove(&format!("skills:{skill_id}"));
            }
            _ => {}
        }
    }
    write_set(&path, &set)
}

/// Set (or clear) the disabled flag for `skill_id` at the chosen scope. Creates the file
/// (and its parent directory) as needed. When enabling, the id is removed; an empty file
/// stays behind so the scope remains explicit.
pub fn set_disabled(
    project_dir: &Path,
    skill_id: &str,
    global: bool,
    disabled: bool,
) -> Result<(), String> {
    set_disabled_in(&config_dir(), project_dir, skill_id, global, disabled)
}

fn write_set(path: &Path, set: &BTreeSet<String>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
    }
    let file = StateFile {
        disabled: set.clone(),
    };
    let text = serde_json::to_string_pretty(&file).map_err(|error| error.to_string())?;
    std::fs::write(path, format!("{text}\n"))
        .map_err(|error| format!("write {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[serial_test::serial]
    fn toggles_each_scope_independently_and_unions_on_load() {
        let config = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // 线程级 home（不再全局写 env）。
        let _home = jeikcode_config::test_util::IsolatedHome::at(config.path());

        // Global disable of one skill, project disable of another.
        set_disabled(project.path(), "skills:alpha", true, true).unwrap();
        set_disabled(project.path(), "skills:beta", false, true).unwrap();

        assert!(load_global().contains("skills:alpha"));
        assert!(!load_global().contains("skills:beta"));
        assert!(load_project(project.path()).contains("skills:beta"));

        // Effective set is the union of both scopes.
        let union = load_disabled(project.path());
        assert!(union.contains("skills:alpha") && union.contains("skills:beta"));

        // Enabling at the owning scope removes the id.
        set_disabled(project.path(), "skills:alpha", true, false).unwrap();
        assert!(!load_global().contains("skills:alpha"));
        assert!(load_disabled(project.path()).contains("skills:beta"));
    }

    #[test]
    #[serial_test::serial]
    fn missing_files_read_as_empty() {
        let config = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(config.path());
        assert!(load_global().is_empty());
        assert!(load_project(project.path()).is_empty());
        assert!(load_disabled(project.path()).is_empty());
    }

    #[test]
    fn is_skill_disabled_matches_bare_and_qualified() {
        let mut disabled = BTreeSet::new();
        disabled.insert("skills:jeik-web-fetch".to_string());
        disabled.insert("plugin-a:custom-tool".to_string());
        disabled.insert("bare-disabled".to_string());

        // 1. Local skill qualified in disabled matches bare & skills:-prefixed local names
        assert!(is_skill_disabled(&disabled, "jeik-web-fetch"));
        assert!(is_skill_disabled(&disabled, "skills:jeik-web-fetch"));
        assert!(!is_skill_disabled(&disabled, "plugin-a:jeik-web-fetch"));

        // 2. Plugin qualified in disabled stays isolated from bare/local skills
        assert!(!is_skill_disabled(&disabled, "custom-tool"));
        assert!(!is_skill_disabled(&disabled, "skills:custom-tool"));
        assert!(is_skill_disabled(&disabled, "plugin-a:custom-tool"));

        // 3. Legacy bare entry in disabled matches local bare & skills:-prefixed, not plugins
        assert!(is_skill_disabled(&disabled, "bare-disabled"));
        assert!(is_skill_disabled(&disabled, "skills:bare-disabled"));
        assert!(!is_skill_disabled(&disabled, "plugin-a:bare-disabled"));

        // 4. Non-disabled skills
        assert!(!is_skill_disabled(&disabled, "find-skills"));
        assert!(!is_skill_disabled(&disabled, "skills:find-skills"));
        assert!(!is_skill_disabled(&disabled, "other-plugin:different"));
    }

    #[test]
    fn reenable_clears_legacy_bare_alias_and_migrates_with_merge() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join("skills")).unwrap();
        std::fs::write(
            home.path().join("skills/disabled.json"),
            r#"{"disabled":["alpha"]}"#,
        )
        .unwrap();
        std::fs::write(
            home.path().join("skills.json"),
            "\u{feff}{\"disabled\":[\"skills:beta\"]}",
        )
        .unwrap();

        let loaded = load_global_in(home.path());
        assert!(loaded.contains("alpha"));
        assert!(loaded.contains("skills:beta"));
        assert!(!home.path().join("skills.json").exists());

        set_disabled_in(home.path(), project.path(), "skills:alpha", true, false).unwrap();
        let after = load_global_in(home.path());
        assert!(!after.contains("alpha"));
        assert!(!after.contains("skills:alpha"));
        assert!(after.contains("skills:beta"));
    }

    #[test]
    fn skills_state_migrates_legacy_skills_json_into_skills_disabled_json() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();

        std::fs::write(
            home.path().join("skills.json"),
            r#"{"disabled":["skills:alpha"]}"#,
        )
        .unwrap();
        std::fs::create_dir_all(project.path().join(".jeikcode")).unwrap();
        std::fs::write(
            project.path().join(".jeikcode").join("skills.json"),
            r#"{"disabled":["skills:beta"]}"#,
        )
        .unwrap();

        let g = load_global_in(home.path());
        let p = load_project(project.path());
        assert!(g.contains("skills:alpha"));
        assert!(p.contains("skills:beta"));
        assert!(home.path().join("skills/disabled.json").is_file());
        assert!(project
            .path()
            .join(".jeikcode/skills/disabled.json")
            .is_file());
        assert!(!home.path().join("skills.json").exists());
        assert!(!project.path().join(".jeikcode/skills.json").exists());
    }
}
