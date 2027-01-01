//! Install-location detection mirroring scripts/install.sh and install.ps1.

// `Path` only appears in `unix_rc_paths_for_home`, which is gated to
// `cfg(unix)` for the production path and `cfg(all(not(unix), test))`
// for the cross-platform test stub. A Windows non-test build sees
// neither, so the import would be flagged unused.
#[cfg(any(unix, test))]
use std::path::Path;
use std::path::PathBuf;

/// Return the jeikcode data root (`$JEIKCODE_HOME` when set, or
/// `~/.jeikcode/` by default). Routes through [`jeikcode_config::config::Config::config_dir`]
/// so install/setup/skill/plugin/uninstall all agree on a single root —
/// previously this module looked at a separate `JEIKCODE_HOME_OVERRIDE`
/// variable, which let users customise their data dir but then lose track
/// of it at uninstall time. One variable, one semantics.
pub fn jeikcode_dir() -> PathBuf {
    jeikcode_config::config::Config::config_dir()
}

/// Filenames inside `$JEIKCODE_HOME/` that the uninstaller knows about, grouped.
pub struct UninstallManifest {
    pub credential_files: &'static [&'static str],
    pub state_files: &'static [&'static str],
    pub state_dirs: &'static [&'static str],
    pub state_prefixes: &'static [&'static str],
}

pub fn uninstall_manifest() -> UninstallManifest {
    UninstallManifest {
        credential_files: &[
            "auth.toml",
            "mcp_auth.toml",
            "mcp.json",
            "config.toml",
            "hooks.json",
            "desktop-settings.json",
            "AGENTS.md",
            "JEIKCODE.md",
        ],
        state_files: &[
            "history",
            "recent_dirs.txt",
            "mcp_trust.json",
            "provider-activity.json",
            "provider-capabilities.json",
            "sidebar-projects.json",
            "git-bindings.json",
            "git-poll-state.json",
            "webui-listen.json",
            ".last_seen_version",
            ".runtime_state",
        ],
        state_dirs: &[
            "data",
            "sessions",
            "session-inputs",
            "session-partials",
            "session-compat",
            "state",
            "cache",
            "runtime",
            "logs",
            "eval",
            "image-cache",
            "preferences",
            "notifications",
            "certs",
            "schedules",
            "services",
            "staged",
            "plugins",
            "commands",
            "skills",
            "prompts",
            "thesaurus",
            "teaches",
        ],
        state_prefixes: &[],
    }
}

#[cfg(unix)]
pub struct UnixRcPaths {
    pub zshrc: PathBuf,
    pub bashrc: PathBuf,
    pub profile: PathBuf,
}

#[cfg(unix)]
pub fn unix_rc_paths() -> UnixRcPaths {
    let home = jeikcode_config::util::real_home_dir().unwrap_or_else(|| PathBuf::from("."));
    unix_rc_paths_for_home(&home)
}

#[cfg(unix)]
pub fn unix_rc_paths_for_home(home: &Path) -> UnixRcPaths {
    UnixRcPaths {
        zshrc: home.join(".zshrc"),
        bashrc: home.join(".bashrc"),
        profile: home.join(".profile"),
    }
}

// Test-only counterpart so the test compiles cross-platform.
#[cfg(all(not(unix), test))]
pub struct UnixRcPaths {
    pub zshrc: PathBuf,
    pub bashrc: PathBuf,
    pub profile: PathBuf,
}
#[cfg(all(not(unix), test))]
pub fn unix_rc_paths_for_home(home: &Path) -> UnixRcPaths {
    UnixRcPaths {
        zshrc: home.join(".zshrc"),
        bashrc: home.join(".bashrc"),
        profile: home.join(".profile"),
    }
}

/// Default Windows install-dir candidates (matches install.ps1).
#[cfg(windows)]
pub fn windows_install_dir_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = std::env::var_os("JEIKCODE_PREFIX") {
        out.push(PathBuf::from(p));
    }
    if let Some(p) = std::env::var_os("LOCALAPPDATA") {
        out.push(PathBuf::from(p).join("JeikCode"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    #[test]
    #[serial]
    fn jeikcode_dir_follows_home() {
        // `jeikcode_dir()` is exactly the resolved config root. With the thread-local
        // home override the derivation must follow it (no process env involved).
        let dir = tempfile::tempdir().unwrap();
        let _home = jeikcode_config::test_util::IsolatedHome::at(dir.path());
        assert_eq!(jeikcode_dir(), dir.path());
    }

    #[test]
    #[serial]
    fn jeikcode_home_env_wins() {
        // Unified semantics: the resolved home IS the data root.
        let _home = jeikcode_config::test_util::IsolatedHome::at("/tmp/override");
        assert_eq!(jeikcode_dir(), std::path::PathBuf::from("/tmp/override"));
    }

    #[test]
    fn manifest_groups_credentials_correctly() {
        let m = uninstall_manifest();
        for f in ["auth.toml", "mcp.json", "config.toml", "JEIKCODE.md"] {
            assert!(m.credential_files.contains(&f), "missing {f}");
        }
    }

    #[test]
    fn manifest_groups_state_correctly() {
        let m = uninstall_manifest();
        for f in [
            "history",
            "recent_dirs.txt",
            "mcp_trust.json",
            "provider-activity.json",
            "provider-capabilities.json",
            "sidebar-projects.json",
            "git-bindings.json",
            "git-poll-state.json",
            "webui-listen.json",
            ".last_seen_version",
            ".runtime_state",
        ] {
            assert!(m.state_files.contains(&f), "missing {f}");
        }
        for d in [
            "data",
            "sessions",
            "session-inputs",
            "session-partials",
            "session-compat",
            "state",
            "cache",
            "runtime",
            "logs",
            "eval",
            "image-cache",
            "preferences",
            "notifications",
            "certs",
            "schedules",
            "services",
            "staged",
            "plugins",
            "commands",
            "skills",
            "prompts",
            "thesaurus",
            "teaches",
        ] {
            assert!(m.state_dirs.contains(&d), "missing {d}");
        }
    }

    #[test]
    fn rc_files_includes_zshrc_and_bashrc() {
        let rc = unix_rc_paths_for_home(std::path::Path::new("/Users/test"));
        assert_eq!(rc.zshrc, std::path::Path::new("/Users/test/.zshrc"));
        assert_eq!(rc.bashrc, std::path::Path::new("/Users/test/.bashrc"));
        assert_eq!(rc.profile, std::path::Path::new("/Users/test/.profile"));
    }
}
