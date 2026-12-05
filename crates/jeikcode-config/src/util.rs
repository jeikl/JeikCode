//! Small self-contained helpers config needs, vendored from `jeikcode-core` so this
//! crate stays a leaf (no core dependency). Behavior-identical copies:
//!   - [`real_home_dir`] mirrors `jeikcode_core::tool::real_home_dir` — and is now
//!     the ONE home-resolution rule the whole workspace delegates to (effective
//!     uid, never `SUDO_USER`); see its docs for why.

use std::path::{Path, PathBuf};

/// Stable bucket key shared by session storage and project-scoped trust data.
/// The `PathBuf` hash is part of the existing on-disk format and must not be
/// replaced with a plain string hash.
pub fn stable_project_hash(path: &Path) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    // The same project can arrive as `E:\\code\\x`, `E:/code/x`, or
    // `\\\\?\\E:\\code\\x` (std::fs::canonicalize on Windows). The verbatim
    // prefix is an IO namespace marker, not project identity; strip it before
    // hashing or every window creates a second empty project bucket.
    let raw = path.to_string_lossy();
    let raw = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix("//?/"))
        .unwrap_or(&raw);
    let mut normalized = raw.replace('\\', "/");
    if normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }
    #[cfg(windows)]
    let normalized = normalized.to_lowercase();

    let mut hasher = DefaultHasher::new();
    PathBuf::from(normalized).hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// The SINGLE source of truth for "which home directory do we anchor on".
///
/// Deliberately resolves the **effective** user's home (`getpwuid_r(geteuid())` on
/// Unix) and never consults `SUDO_USER`. The previous sudo-aware rule ("under
/// `sudo`, redirect to the invoking user's home") made the data root depend on HOW
/// a process was started rather than WHO it runs as, which split one machine's
/// data across two trees: `sudo -i` / `sudo` kept `SUDO_USER`, a systemd unit or
/// `su` did not, so sessions / config / auth / prompts landed in both
/// `/home/<user>/.jeikcode` and `/root/.jeikcode` depending on the entry point.
///
/// Anchoring on the effective uid makes every entry point (plain shell, `sudo`,
/// `sudo -i`, `su`, a systemd unit, a root login shell) resolve to exactly ONE
/// root — `/root/.jeikcode` when running as root, the user's own tree otherwise —
/// matching how `git`, `ssh`, `docker` and `npm` already behave.
///
/// `$HOME` is consulted only as a fallback for a uid the passwd database cannot
/// answer (containers with no `/etc/passwd` entry, non-Unix).
pub fn real_home_dir() -> Option<PathBuf> {
    #[cfg(unix)]
    if let Some(home) = effective_uid_passwd().and_then(|pw| pw.home) {
        return Some(home);
    }
    dirs::home_dir()
}

/// 返回当前有效 UID 在 passwd 数据库中的用户名；查不到或非 Unix 平台返回 `None`。
/// 调用方再按需回退 `USER` / `LOGNAME`，避免 `User=` 与 `real_home_dir()` 身份错配。
pub fn effective_username() -> Option<String> {
    #[cfg(unix)]
    if let Some(username) = effective_uid_passwd().and_then(|pw| pw.username) {
        return Some(username);
    }
    None
}

#[cfg(unix)]
struct EffectivePasswd {
    username: Option<String>,
    home: Option<PathBuf>,
}

/// 从 passwd 数据库读取当前有效 UID（`geteuid()`）的用户名与主目录（`getpwuid_r`，线程安全）。
/// 查无记录时返回 `None`，由调用方回退环境变量。
#[cfg(unix)]
fn effective_uid_passwd() -> Option<EffectivePasswd> {
    use std::ffi::CStr;
    use std::ptr;

    // SAFETY: getpwuid_r 是线程安全的 passwd 查询；读取 pw_name/pw_dir 前已校验 ret == 0、
    // result 非空以及字段指针非空，且 buf 生命周期覆盖整个调用。
    unsafe {
        let mut pwd: libc::passwd = std::mem::zeroed();
        let mut buf = vec![0u8; 4096];
        let mut result: *mut libc::passwd = ptr::null_mut();

        let ret = libc::getpwuid_r(
            libc::geteuid(),
            &mut pwd,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut result,
        );

        if ret == 0 && !result.is_null() {
            let username = (!pwd.pw_name.is_null())
                .then(|| CStr::from_ptr(pwd.pw_name).to_string_lossy().into_owned())
                .filter(|s| !s.is_empty());
            let home = (!pwd.pw_dir.is_null())
                .then(|| CStr::from_ptr(pwd.pw_dir).to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            return Some(EffectivePasswd { username, home });
        }
    }
    None
}

/// Heuristic: does this model name look vision-capable? Verbatim copy of
/// `jeikcode_capabilities::provider::model_suggests_vision`. Fallback only —
/// preferred path is explicit `supports_vision` on the model/provider config;
/// openai/claude/anthropic default to false when unset (opt-in; see
/// [`crate::config::provider::resolve_supports_vision`]). MUST stay in sync
/// with the capabilities copy.
pub fn model_name_suggests_vision(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("vision")
        || n.contains("-vl")
        || n.contains("vl-")
        || n.contains("ocr")
        || n.contains("-4v")
        || n.contains("-4.1v")
        || n.starts_with("gpt-4o")
        || n.starts_with("claude-3")
        || n.starts_with("claude-4")
        || n.starts_with("claude-5")
        || n.starts_with("claude-6")
        || n.starts_with("claude-7")
        || n.starts_with("claude-sonnet")
        || n.starts_with("claude-opus")
        || n.starts_with("claude-haiku")
        || n.starts_with("gemini")
        || n.starts_with("pixtral")
        || n.contains("llava")
        || n.contains("qvq")
}

/// 返回全局偏好根目录（`<config_dir>/preferences`）。
pub fn preferences_dir_in(config_dir: &Path) -> PathBuf {
    config_dir.join("preferences")
}

/// 返回项目偏好根目录（`<project_root>/.jeikcode/preferences`）。
pub fn project_preferences_dir(project_root: &Path) -> PathBuf {
    project_root.join(".jeikcode").join("preferences")
}

/// 幂等地将旧版文件迁移至目标路径：
/// - 目标已存在、旧文件不存在或路径相同时直接跳过并返回 `false`；
/// - 优先原子 `fs::rename`，跨卷失败时通过同目录临时文件 `persist_noclobber` 落盘后再删除旧文件；
/// - 并发场景下若目标已被其他线程/进程先创建，保证不覆盖目标且安全退出。
pub fn migrate_legacy_file(legacy: &Path, target: &Path) -> bool {
    if legacy == target || target.exists() || !legacy.is_file() {
        return false;
    }
    let Some(parent) = target.parent() else {
        return false;
    };
    if !parent.as_os_str().is_empty() && std::fs::create_dir_all(parent).is_err() {
        return false;
    }
    if target.exists() {
        return false;
    }
    if std::fs::rename(legacy, target).is_ok() {
        return true;
    }
    if target.exists() {
        return false;
    }
    let Ok(bytes) = std::fs::read(legacy) else {
        return false;
    };
    let Ok(mut tmp) = tempfile::NamedTempFile::new_in(parent) else {
        return false;
    };
    if std::io::Write::write_all(&mut tmp, &bytes).is_err() {
        return false;
    }
    if std::io::Write::flush(&mut tmp).is_err() {
        return false;
    }
    match tmp.persist_noclobber(target) {
        Ok(_) => {
            let _ = std::fs::remove_file(legacy);
            true
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn stable_project_hash_keeps_existing_disk_key() {
        // This fixture literal is part of the on-disk key contract: intentionally
        // renaming it MUST update the golden in the same commit. The previous
        // atomcode -> jeikcode rename left the golden stale and was initially
        // misread as a Rust 1.93 hash change.
        assert_eq!(
            stable_project_hash(Path::new("/tmp/stable-project-hash-fixture")),
            "6d9c2b29f6bff579"
        );
    }

    #[test]
    fn verbatim_prefix_does_not_change_project_hash() {
        assert_eq!(
            stable_project_hash(Path::new(r"\\?\E:\code\jeikcode")),
            stable_project_hash(Path::new(r"E:\code\jeikcode"))
        );
        assert_eq!(
            stable_project_hash(Path::new("//?/E:/code/jeikcode")),
            stable_project_hash(Path::new("E:/code/jeikcode"))
        );
    }

    #[test]
    fn migrate_legacy_file_moves_and_respects_existing_target() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("memory.md");
        let target = preferences_dir_in(dir.path()).join("memory.md");
        std::fs::write(&legacy, "- legacy line\n").unwrap();

        assert!(migrate_legacy_file(&legacy, &target));
        assert!(!legacy.exists());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "- legacy line\n");

        // 若旧路径与目标路径同时存在，绝不覆盖目标文件
        std::fs::write(&legacy, "- new stale legacy\n").unwrap();
        std::fs::write(&target, "- keep target\n").unwrap();
        assert!(!migrate_legacy_file(&legacy, &target));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "- keep target\n");
    }

    #[cfg(unix)]
    #[test]
    fn effective_uid_lookup_resolves_username_and_home() {
        if let Some(pw) = effective_uid_passwd() {
            assert_eq!(effective_username(), pw.username);
            if let Some(home) = pw.home {
                assert_eq!(real_home_dir(), Some(home));
            }
        }
    }
}
