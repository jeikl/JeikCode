//! `UserWrapHook` — applies template wrapping to the user's latest query using `user-wrap.md`.
//!
//! # Purpose
//! Allows users or projects to define custom wrapper formatting (e.g. prompt structuring,
//! safety disclaimers, or project-specific query wrapping) around the user's raw input:
//!
//! ```markdown
//! 用户提问：【{{input}}】
//! 请你根据用户的信息，不能回答政治相关的问题。
//! ```
//!
//! # Resolution Hierarchy (Precedence)
//! 1. Project-level: `<working_dir>/.jeikcode/preferences/user-wrap.md` (auto-migrated from `.jeikcode/user-wrap.md`)
//! 2. Project-level fallback: `<working_dir>/user-wrap.md`
//! 3. Global-level: `~/.jeikcode/preferences/user-wrap.md` (auto-migrated from `~/.jeikcode/user-wrap.md`)
//!
//! If a project-level file exists, it overrides the global configuration completely.
//!
//! # Execution Guarantees
//! - **Last Real User Message Only**: Only executes when a user query is submitted (`user_prompt_submit`).
//! - **Prefix Stability**: Does not alter system messages, synthetic context, memory, skills, or tool outputs.
//! - **Hot Reload**: mtime + length cached; an edit on disk is picked up on the
//!   next `user_prompt_submit` without restart.

use async_trait::async_trait;
use jeikcode_kernel::hook::LifecycleHooks;
use std::path::{Path, PathBuf};

/// Hook that wraps the user's latest prompt using `user-wrap.md`.
#[derive(Clone, Debug)]
pub struct UserWrapHook {
    working_dir: PathBuf,
}

impl UserWrapHook {
    pub fn new(working_dir: impl Into<PathBuf>) -> Self {
        Self {
            working_dir: working_dir.into(),
        }
    }

    /// Resolve the active `user-wrap.md` path according to precedence rules.
    pub fn resolve_wrap_file(&self) -> Option<PathBuf> {
        Self::resolve_wrap_file_for(&self.working_dir)
    }

    /// Resolve the active `user-wrap.md` path for a given working directory and explicit config root.
    pub fn resolve_wrap_file_for_in(working_dir: &Path, home: &Path) -> Option<PathBuf> {
        // 1. 项目私有偏好目录：<working_dir>/.jeikcode/preferences/user-wrap.md（自动迁移 .jeikcode/user-wrap.md）
        let p1_pref =
            jeikcode_config::util::project_preferences_dir(working_dir).join("user-wrap.md");
        let p1_legacy = working_dir.join(".jeikcode").join("user-wrap.md");
        jeikcode_config::util::migrate_legacy_file(&p1_legacy, &p1_pref);
        if p1_pref.is_file() {
            return Some(p1_pref);
        }

        // 2. 项目根目录兼容回退：<working_dir>/user-wrap.md
        let p2 = working_dir.join("user-wrap.md");
        if p2.is_file() {
            return Some(p2);
        }

        // 3. 全局偏好目录：~/.jeikcode/preferences/user-wrap.md（自动迁移 ~/.jeikcode/user-wrap.md）
        let g_pref = jeikcode_config::util::preferences_dir_in(home).join("user-wrap.md");
        let g_legacy = home.join("user-wrap.md");
        jeikcode_config::util::migrate_legacy_file(&g_legacy, &g_pref);
        if g_pref.is_file() {
            return Some(g_pref);
        }

        None
    }

    /// Resolve the active `user-wrap.md` path for a given working directory.
    pub fn resolve_wrap_file_for(working_dir: &Path) -> Option<PathBuf> {
        let home = crate::session::config_dir();
        Self::resolve_wrap_file_for_in(working_dir, &home)
    }

    /// Wrap the given user input text using the template from `user-wrap.md`.
    pub fn wrap_input(&self, input: &str) -> String {
        let Some(path) = self.resolve_wrap_file() else {
            return input.to_string();
        };

        let Some(content) = crate::session::mtime_file::read_trimmed_cached(&path) else {
            return input.to_string();
        };

        apply_wrap_template(&content, input)
    }

    /// Extract the raw user input from a potentially wrapped message text
    /// using the active `user-wrap.md` template for display purposes (UI/TUI/WebUI).
    pub fn unwrap_input(&self, wrapped: &str) -> String {
        Self::unwrap_input_for(&self.working_dir, wrapped)
    }

    /// Extract the raw user input from a potentially wrapped message text
    /// using an explicit config root (isolated-test friendly).
    pub fn unwrap_input_for_in(working_dir: &Path, home: &Path, wrapped: &str) -> String {
        // StatusReminderHook and CodeToolsFirstHook append reminders to the bottom
        // of the real user block. Strip internal reminder suffixes before restoring
        // history, titles, or UI text.
        let wrapped = strip_reminder_suffixes(wrapped);
        let Some(path) = Self::resolve_wrap_file_for_in(working_dir, home) else {
            return wrapped.to_string();
        };

        let Some(content) = crate::session::mtime_file::read_trimmed_cached(&path) else {
            return wrapped.to_string();
        };

        unwrap_with_template(&content, wrapped)
    }

    /// Extract the raw user input from a potentially wrapped message text
    /// for a given working directory.
    pub fn unwrap_input_for(working_dir: &Path, wrapped: &str) -> String {
        let home = crate::session::config_dir();
        Self::unwrap_input_for_in(working_dir, &home, wrapped)
    }
}

fn unwrap_with_template(template: &str, wrapped: &str) -> String {
    if template.is_empty() || template == "{{input}}" {
        return wrapped.to_string();
    }

    if template.contains("{{input}}") {
        let parts: Vec<&str> = template.split("{{input}}").collect();
        let prefix = parts[0];
        let suffix = parts[parts.len() - 1];
        let mut text = wrapped;
        if !prefix.is_empty() {
            if let Some(rest) = text.strip_prefix(prefix) {
                text = rest;
            } else if let Some(rest) = text.strip_prefix(prefix.trim_end()) {
                text = rest;
            } else if let Some(rest) = text.strip_prefix(prefix.trim()) {
                text = rest;
            } else {
                return wrapped.to_string();
            }
        }
        if !suffix.is_empty() {
            if let Some(rest) = text.strip_suffix(suffix) {
                text = rest;
            } else if let Some(rest) = text.strip_suffix(suffix.trim_start()) {
                text = rest;
            } else if let Some(rest) = text.strip_suffix(suffix.trim()) {
                text = rest;
            } else {
                return wrapped.to_string();
            }
        }
        if parts.len() > 2 {
            // Multiple `{{input}}` occurrences expand identically: extract the first segment
            // separated by the first non-empty internal delimiter when present.
            let sep = parts[1];
            if !sep.is_empty() {
                if let Some((first, _)) = text.split_once(sep) {
                    return first.to_string();
                }
            }
        }
        text.to_string()
    } else {
        let prefix = format!("{template}\n\n");
        if let Some(rest) = wrapped.strip_prefix(&prefix) {
            rest.to_string()
        } else if let Some(rest) = wrapped.strip_prefix(template) {
            rest.trim_start().to_string()
        } else {
            wrapped.to_string()
        }
    }
}

fn apply_wrap_template(template: &str, input: &str) -> String {
    if template.is_empty() {
        return input.to_string();
    }
    if template.contains("{{input}}") {
        template.replace("{{input}}", input)
    } else {
        format!("{template}\n\n{input}")
    }
}

fn strip_reminder_suffixes(text: &str) -> &str {
    let mut current = text.trim_end();
    loop {
        let stripped_bp = crate::reminder::strip_trailing_back_process_blocks(current);
        if stripped_bp.len() != current.len() {
            current = stripped_bp;
            continue;
        }
        let trimmed = current;
        let sid_needle = format!(
            "\n\n<system-reminder>\n{}",
            super::status_reminder::SESSION_ID_PREFIX
        );
        let date_pos = trimmed.rfind("\n\n<system-reminder>\nCurrent date:");
        let sid_pos = trimmed.rfind(&sid_needle);
        if let Some(start) = [date_pos, sid_pos].into_iter().flatten().max() {
            if trimmed[start + 2..].ends_with("</system-reminder>") {
                current = trimmed[..start].trim_end();
                continue;
            }
        }
        if let Some(start) = trimmed.rfind("\n\n<strong-reminder>") {
            if trimmed[start + 2..].ends_with("</strong-reminder>") {
                current = trimmed[..start].trim_end();
                continue;
            }
        }
        break;
    }
    current
}

#[async_trait]
impl LifecycleHooks for UserWrapHook {
    async fn user_prompt_submit(&self, text: &mut String) -> Result<(), String> {
        let wrapped = self.wrap_input(text);
        *text = wrapped;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_wrap_input_no_file() {
        let temp = TempDir::new().unwrap();
        let hook = UserWrapHook::new(temp.path());
        assert_eq!(hook.wrap_input("hello world"), "hello world");
        assert_eq!(hook.unwrap_input("hello world"), "hello world");
    }

    #[test]
    fn test_wrap_and_unwrap_input_with_template() {
        let temp = TempDir::new().unwrap();
        let wrap_file = temp.path().join("user-wrap.md");
        std::fs::write(&wrap_file, "用户提问：【{{input}}】\n请严格遵守规则。").unwrap();

        let hook = UserWrapHook::new(temp.path());
        let wrapped = hook.wrap_input("你好");
        assert_eq!(wrapped, "用户提问：【你好】\n请严格遵守规则。");

        let unwrapped = hook.unwrap_input(&wrapped);
        assert_eq!(unwrapped, "你好");
    }

    #[test]
    fn test_unwrap_strips_trailing_system_reminder_and_back_process_while_keeping_inline_example() {
        let temp = TempDir::new().unwrap();
        let wrap_file = temp.path().join("user-wrap.md");
        std::fs::write(&wrap_file, "用户提问：【{{input}}】\n请严格遵守规则。").unwrap();

        let hook = UserWrapHook::new(temp.path());
        let raw_input = "处理一下 <back_process>fake</back_process> 示例文本";
        let wrapped = hook.wrap_input(raw_input);
        let with_tails = format!(
            "{wrapped}\n\n{}\n\n{}",
            crate::reminder::system_reminder("Current date: 2026-12-15 10:51:11 (Tue, +08:00)"),
            crate::reminder::back_process_block(
                "- command 1: `cargo test`, status: running, kind: promoted_foreground, stop_id: task_id=job_1 / WinPID=1234, hard_limit: 3600s, log_path: /tmp/a.log\nnotice: If any listed process disappears in a later turn, it has already stopped."
            )
        );
        assert_eq!(hook.unwrap_input(&with_tails), raw_input);
    }

    #[test]
    fn test_wrap_input_project_jeikcode_dir_precedence() {
        let temp = TempDir::new().unwrap();
        let jeikcode_dir = temp.path().join(".jeikcode");
        std::fs::create_dir_all(&jeikcode_dir).unwrap();

        let p1 = jeikcode_dir.join("user-wrap.md");
        std::fs::write(&p1, "Project JeikCode: {{input}}").unwrap();

        let p2 = temp.path().join("user-wrap.md");
        std::fs::write(&p2, "Project Root: {{input}}").unwrap();

        let hook = UserWrapHook::new(temp.path());
        assert_eq!(hook.wrap_input("test"), "Project JeikCode: test");
        assert_eq!(hook.unwrap_input("Project JeikCode: test"), "test");
    }

    #[test]
    fn test_wrap_input_without_placeholder_appends() {
        let temp = TempDir::new().unwrap();
        let wrap_file = temp.path().join("user-wrap.md");
        std::fs::write(&wrap_file, "PREFIX HEADER").unwrap();

        let hook = UserWrapHook::new(temp.path());
        let wrapped = hook.wrap_input("query");
        assert_eq!(wrapped, "PREFIX HEADER\n\nquery");
        assert_eq!(hook.unwrap_input(&wrapped), "query");
    }

    #[tokio::test]
    async fn test_user_prompt_submit_lifecycle() {
        let temp = TempDir::new().unwrap();
        let wrap_file = temp.path().join("user-wrap.md");
        std::fs::write(&wrap_file, "Wrapped: [{{input}}]").unwrap();

        let hook = UserWrapHook::new(temp.path());
        let mut text = "original".to_string();
        hook.user_prompt_submit(&mut text).await.unwrap();
        assert_eq!(text, "Wrapped: [original]");
        assert_eq!(hook.unwrap_input(&text), "original");
    }

    #[test]
    fn unwrap_strips_appended_date_and_strong_reminder() {
        let temp = TempDir::new().unwrap();
        let hook = UserWrapHook::new(temp.path());
        let stored =
            "original\n\n<strong-reminder>\n还有，请使用 code_explore\n</strong-reminder>\n\n<system-reminder>\nCurrent date: 2026-08-27 (Thu)\n</system-reminder>";
        assert_eq!(hook.unwrap_input(stored), "original");
    }

    #[test]
    fn unwrap_strips_date_and_long_bash_list_in_the_same_reminder() {
        let temp = TempDir::new().unwrap();
        let hook = UserWrapHook::new(temp.path());
        let stored = "你好\n\n<system-reminder>\nCurrent date: 2026-09-01 (Tue)\n\
暂存长bash列表：ninja（如果长bash运行效果不达预期，可通过 long_bash_keyword_actions action=delete 取消）\n\
</system-reminder>";
        assert_eq!(hook.unwrap_input(stored), "你好");
    }

    #[test]
    fn wrap_hot_reloads_when_the_file_changes() {
        crate::session::mtime_file::clear_cache_for_tests();
        let temp = TempDir::new().unwrap();
        let wrap_file = temp.path().join("user-wrap.md");
        std::fs::write(&wrap_file, "V1: {{input}}").unwrap();
        let hook = UserWrapHook::new(temp.path());
        assert_eq!(hook.wrap_input("hi"), "V1: hi");
        std::fs::write(&wrap_file, "V2: {{input}}").unwrap();
        assert_eq!(hook.wrap_input("hi"), "V2: hi");
    }

    #[test]
    fn resolves_preferences_dir_and_migrates_legacy_user_wrap() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();

        // 1. 全局旧路径 ~/.jeikcode/user-wrap.md 自动迁移至 ~/.jeikcode/preferences/user-wrap.md
        let legacy_global = home.path().join("user-wrap.md");
        std::fs::write(&legacy_global, "GLOBAL: [{{input}}]").unwrap();
        let resolved = UserWrapHook::resolve_wrap_file_for_in(proj.path(), home.path())
            .expect("global wrap resolves");
        assert!(
            resolved.ends_with("preferences/user-wrap.md")
                || resolved.ends_with("preferences\\user-wrap.md")
        );
        assert!(!legacy_global.exists());
        assert_eq!(
            UserWrapHook::unwrap_input_for_in(proj.path(), home.path(), "GLOBAL: [hi]"),
            "hi"
        );

        // 2. 项目 .jeikcode/user-wrap.md 自动迁移至 .jeikcode/preferences/user-wrap.md 并覆盖全局与根目录回退
        let legacy_proj = proj.path().join(".jeikcode").join("user-wrap.md");
        std::fs::create_dir_all(legacy_proj.parent().unwrap()).unwrap();
        std::fs::write(&legacy_proj, "PROJ_PREF: [{{input}}]").unwrap();
        std::fs::write(proj.path().join("user-wrap.md"), "PROJ_ROOT: [{{input}}]").unwrap();

        let resolved_proj = UserWrapHook::resolve_wrap_file_for_in(proj.path(), home.path())
            .expect("project wrap resolves");
        assert!(resolved_proj.starts_with(proj.path().join(".jeikcode").join("preferences")));
        assert!(!legacy_proj.exists());
    }
}
