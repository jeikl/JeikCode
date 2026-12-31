//! Persisted enable/disable state for skills, split into two standardized scopes that
//! mirror the MCP model:
//!
//! - **GLOBAL**: `$JEIKCODE_HOME/skills/disabled.json` (migrated automatically from `skills.json`)
//! - **PROJECT**: `<project>/.jeikcode/skills/disabled.json` (migrated automatically from `.jeikcode/skills.json`)
//!
//! Precedence is **project over global**: a project entry in `disabled` disables the skill,
//! a project entry in `enabled` explicitly re-enables a globally-disabled skill, and
//! otherwise the global `disabled` state stands. Both files share one schema:
//!
//! ```json
//! { "disabled": ["skills:foo", "plugin:bar"], "enabled": ["skills:baz"] }
//! ```
//! (`enabled` is omitted when empty.)
//!
//! The store is non-destructive — it never edits a user's `SKILL.md`; disabling is a
//! pure overlay. Removing the id (or the whole file) reverts to inheritance.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths::config_dir;

/// The standard on-disk shape (identical for the global and project files).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SkillScopeState {
    #[serde(default)]
    pub disabled: BTreeSet<String>,
    /// Explicitly enabled skill ids overriding a global `disabled` entry (project scope).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub enabled: BTreeSet<String>,
}

type StateFile = SkillScopeState;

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
    let mut merged = read_state(target);
    let legacy_entries = read_state(legacy);
    let before = (merged.disabled.len(), merged.enabled.len());
    merged.disabled.extend(legacy_entries.disabled);
    merged.enabled.extend(legacy_entries.enabled);
    if (merged.disabled.len(), merged.enabled.len()) == before
        || write_state(target, &merged).is_ok()
    {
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

fn read_state(path: &Path) -> SkillScopeState {
    let Ok(text) = std::fs::read_to_string(path) else {
        return SkillScopeState::default();
    };
    let clean = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let stripped = crate::control::strip_json_comments(clean);
    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        return SkillScopeState::default();
    }
    match serde_json::from_str::<StateFile>(trimmed) {
        Ok(file) => file,
        Err(err) => {
            tracing::warn!(
                "[skills] failed to parse disabled state `{}`: {err}",
                path.display()
            );
            SkillScopeState::default()
        }
    }
}

/// Read persisted `enabled` override IDs without migrating or failing.
pub fn read_enabled_ids(path: &Path) -> BTreeSet<String> {
    read_state(path).enabled
}

/// Full persisted state (`disabled` + `enabled` overrides) in `<home>/skills/disabled.json`.
pub fn load_global_state_in(home: &Path) -> SkillScopeState {
    migrate_global_state_in(home);
    read_state(&global_state_path_in(home))
}

/// Full persisted state (`disabled` + `enabled` overrides) in the GLOBAL scope file.
pub fn load_global_state() -> SkillScopeState {
    load_global_state_in(&config_dir())
}

/// Full persisted state (`disabled` + `enabled` overrides) in the PROJECT scope file.
pub fn load_project_state(project_dir: &Path) -> SkillScopeState {
    migrate_project_state(project_dir);
    read_state(&project_state_path(project_dir))
}

/// Explicit project-level override for `skill_name` (`Some(true)` = disabled,
/// `Some(false)` = enabled, `None` = inherit global).
pub fn skill_project_override(project: &SkillScopeState, skill_name: &str) -> Option<bool> {
    if is_skill_disabled(&project.disabled, skill_name) {
        Some(true)
    } else if is_skill_disabled(&project.enabled, skill_name) {
        Some(false)
    } else {
        None
    }
}

/// Disabled skill ids recorded in `<home>/skills/disabled.json`.
pub fn load_global_in(home: &Path) -> BTreeSet<String> {
    load_global_state_in(home).disabled
}

/// Disabled skill ids recorded in the GLOBAL scope file.
pub fn load_global() -> BTreeSet<String> {
    load_global_in(&config_dir())
}

/// Disabled skill ids recorded in the PROJECT scope file.
pub fn load_project(project_dir: &Path) -> BTreeSet<String> {
    load_project_state(project_dir).disabled
}

/// The effective disabled set the runtime applies (project overrides global):
/// starts from global `disabled`, removes any id explicitly listed in project `enabled`,
/// and adds project `disabled`.
pub fn load_disabled(project_dir: &Path) -> BTreeSet<String> {
    let mut set = load_global_state().disabled;
    let project = load_project_state(project_dir);
    if !project.enabled.is_empty() {
        set.retain(|id| !is_skill_disabled(&project.enabled, id));
    }
    set.extend(project.disabled);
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

fn remove_skill_id_and_alias(set: &mut BTreeSet<String>, skill_id: &str) {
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

fn skills_state_file_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

/// Set (or clear) the disabled flag for `skill_id` at the chosen scope using an explicit config root.
/// Under project-over-global precedence, enabling a globally-disabled skill at project scope
/// records it in `enabled` so it overrides the global disable.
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
    let _guard = skills_state_file_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let path = if global {
        migrate_global_state_in(home);
        global_state_path_in(home)
    } else {
        migrate_project_state(project_dir);
        project_state_path(project_dir)
    };
    let mut state = read_state(&path);
    if global {
        if disabled {
            state.disabled.insert(skill_id.to_string());
            remove_skill_id_and_alias(&mut state.enabled, skill_id);
        } else {
            remove_skill_id_and_alias(&mut state.disabled, skill_id);
        }
    } else if disabled {
        state.disabled.insert(skill_id.to_string());
        remove_skill_id_and_alias(&mut state.enabled, skill_id);
    } else {
        remove_skill_id_and_alias(&mut state.disabled, skill_id);
        let global_state = load_global_state_in(home);
        if is_skill_disabled(&global_state.disabled, skill_id) {
            state.enabled.insert(skill_id.to_string());
        } else {
            remove_skill_id_and_alias(&mut state.enabled, skill_id);
        }
    }
    write_state(&path, &state)
}

/// Remove stale `disabled`/`enabled` references for a deleted skill from global
/// (and optional project) `skills/disabled.json` files.
pub fn remove_skill_references_in(home: &Path, project_dir: Option<&Path>, skill_id: &str) {
    if skill_id.trim().is_empty() {
        return;
    }
    let _guard = skills_state_file_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut paths = vec![global_state_path_in(home)];
    if let Some(dir) = project_dir {
        let project_path = project_state_path(dir);
        if project_path != paths[0] {
            paths.push(project_path);
        }
    }
    for path in paths {
        if !path.is_file() {
            continue;
        }
        let mut state = read_state(&path);
        let before = (state.disabled.len(), state.enabled.len());
        remove_skill_id_and_alias(&mut state.disabled, skill_id);
        remove_skill_id_and_alias(&mut state.enabled, skill_id);
        if (state.disabled.len(), state.enabled.len()) != before {
            let _ = write_state(&path, &state);
        }
    }
}

/// Set (or clear) the disabled flag for `skill_id` at the chosen scope. Creates the file
/// (and its parent directory) as needed.
pub fn set_disabled(
    project_dir: &Path,
    skill_id: &str,
    global: bool,
    disabled: bool,
) -> Result<(), String> {
    set_disabled_in(&config_dir(), project_dir, skill_id, global, disabled)
}

fn write_state(path: &Path, state: &SkillScopeState) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
    }
    let text = serde_json::to_string_pretty(state).map_err(|error| error.to_string())?;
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

        // Effective set follows project-over-global precedence.
        let effective = load_disabled(project.path());
        assert!(effective.contains("skills:alpha") && effective.contains("skills:beta"));

        // Explicitly enabling a globally-disabled skill at project scope overrides global.
        set_disabled(project.path(), "skills:alpha", false, false).unwrap();
        assert!(load_global().contains("skills:alpha"));
        assert!(load_project_state(project.path())
            .enabled
            .contains("skills:alpha"));
        assert!(!load_disabled(project.path()).contains("skills:alpha"));
        assert!(load_disabled(project.path()).contains("skills:beta"));

        // Enabling at the owning global scope removes the id from global disabled.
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
