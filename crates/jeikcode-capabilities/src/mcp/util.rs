//! Small platform/path helpers for the MCP capability — local replacements for
//! the `jeikcode-core` helpers the ported code used (`Config::config_dir`,
//! `tool::real_home_dir`, `process_utils::suppress_console_window`), so this
//! module depends only on the kernel (L0), never on core.

use std::path::PathBuf;

/// The user's home directory — the **effective** user's, from the single
/// workspace-wide rule (`jeikcode_config::util::real_home_dir`). This module used to
/// keep its own `dirs::home_dir()` copy, which disagreed with
/// `Config::config_dir()` under some launch paths and split `~`-expanded MCP
/// config paths across two trees.
pub(crate) fn home_dir() -> Option<PathBuf> {
    jeikcode_config::util::real_home_dir()
}

/// The jeikcode config dir — delegates to the crate-shared [`crate::paths::config_dir`]
/// (one home for the rule, one place to document it).
pub(crate) fn config_dir() -> PathBuf {
    crate::paths::config_dir()
}

/// Apply `CREATE_NO_WINDOW` to a spawned stdio MCP server on Windows so it does
/// not flash a console window. Re-exported from the crate-shared
/// [`crate::process_utils`] so there is one implementation (this was a duplicate).
pub(crate) use crate::process_utils::suppress_console_window;
