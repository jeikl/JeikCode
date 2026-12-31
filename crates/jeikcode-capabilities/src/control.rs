//! Unified capability enable/disable surface for **MCP servers** and **skills**.
//!
//! Both families expose the SAME model — a [`CapItem`] carrying a GLOBAL and a PROJECT
//! disabled flag (plus the derived `effective_disabled`) — so a host can render one
//! toggle component for both and reflect per-project differences when the active
//! project changes. Each family keeps its own standard config file and scope mapping;
//! this module is the adapter that erases the difference:
//!
//! - **MCP**: `$JEIKCODE_HOME/mcp.json` (GLOBAL) + `<project>/.mcp.json` (PROJECT), each
//!   server's `disabled` key ([`crate::mcp::config`]).
//! - **Skills**: `$JEIKCODE_HOME/skills.json` (GLOBAL) + `<project>/.jeikcode/skills.json`
//!   (PROJECT), a `disabled` name list ([`crate::skills::controls`]).
//!
//! Compiled only when at least one family is present; the endpoint in the daemon layers
//! connection status / folder paths on top of the returned items.

#[cfg(any(feature = "mcp", feature = "skills"))]
use std::path::Path;

/// Which capability family an item belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CapKind {
    Mcp,
    Skill,
}

/// The scope a toggle applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CapScope {
    Global,
    Project,
}

/// One toggleable capability, unified across families.
#[derive(Clone, Debug, serde::Serialize)]
pub struct CapItem {
    pub kind: CapKind,
    /// Stable identity for the toggle endpoint: the MCP server name or the skill's
    /// registry name (e.g. `skills:foo`).
    pub id: String,
    /// Human-facing name (skills show the bare name; MCP shows the server name).
    pub name: String,
    pub description: String,
    /// Disabled via the GLOBAL scope file.
    pub global_disabled: bool,
    /// Disabled via the PROJECT scope file.
    pub project_disabled: bool,
    /// Explicit project-level override (`Some(true)` = disabled, `Some(false)` = enabled,
    /// `None` = inherit global).
    pub project_override: Option<bool>,
    /// The state the runtime actually applies (project overrides global when the
    /// project declares the item; otherwise the global state stands).
    pub effective_disabled: bool,
    /// Skills only: the folder that owns the skill (for "reveal in file explorer").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// Owning config scope (`"global"` or `"workspace"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_scope: Option<&'static str>,
    /// Added/updated epoch-ms timestamp when available (used for newest-first sorting).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<u64>,
}

/// Every configured MCP server with its per-scope disabled state. Empty when the `mcp`
/// feature is not compiled in.
#[cfg(any(feature = "mcp", feature = "skills"))]
pub fn mcp_items(project_dir: &Path) -> Vec<CapItem> {
    #[cfg(feature = "mcp")]
    {
        crate::mcp::config::list_mcp_server_states(project_dir)
            .into_iter()
            .map(|state| CapItem {
                kind: CapKind::Mcp,
                id: state.name.clone(),
                name: state.name,
                description: state.description,
                global_disabled: state.global_disabled,
                project_disabled: state.project_disabled,
                project_override: state.project_override,
                effective_disabled: state.effective_disabled,
                dir: None,
                source_scope: Some(if state.defined_project {
                    "workspace"
                } else {
                    "global"
                }),
                updated_at: state.updated_at,
            })
            .collect()
    }
    #[cfg(not(feature = "mcp"))]
    {
        let _ = project_dir;
        Vec::new()
    }
}

/// Persist a capability's disabled flag at `scope` in the family's standard config file.
#[cfg(any(feature = "mcp", feature = "skills"))]
pub fn set_disabled(
    project_dir: &Path,
    kind: CapKind,
    id: &str,
    scope: CapScope,
    disabled: bool,
) -> Result<(), String> {
    let global = matches!(scope, CapScope::Global);
    match kind {
        CapKind::Mcp => {
            #[cfg(feature = "mcp")]
            {
                crate::mcp::config::set_mcp_server_disabled(project_dir, id, global, disabled)
                    .map_err(|error| error.to_string())
            }
            #[cfg(not(feature = "mcp"))]
            {
                let _ = (project_dir, id, global, disabled);
                Err("MCP support is not compiled into this build".into())
            }
        }
        CapKind::Skill => {
            #[cfg(feature = "skills")]
            {
                crate::skills::controls::set_disabled(project_dir, id, global, disabled)
            }
            #[cfg(not(feature = "skills"))]
            {
                let _ = (project_dir, id, global, disabled);
                Err("skills support is not compiled into this build".into())
            }
        }
    }
}

/// Strip `//` line comments and `/* ... */` block comments from a JSONC document
/// while preserving string literals (`"https://example.com"`), escaped quotes,
/// and newline count for accurate parse diagnostics.
pub fn strip_json_comments(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut in_string = false;

    while i < bytes.len() {
        let b = bytes[i];

        if in_string {
            out.push(b);
            // Consume backslash + next byte together so `\"` never terminates the string.
            if b == b'\\' && i + 1 < bytes.len() {
                out.push(bytes[i + 1]);
                i += 2;
                continue;
            }
            if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        match b {
            b'"' => {
                in_string = true;
                out.push(b);
                i += 1;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    out.push(b' ');
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                out.extend_from_slice(b"  ");
                i += 2;
                while i < bytes.len() {
                    if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                        out.extend_from_slice(b"  ");
                        i += 2;
                        break;
                    }
                    out.push(if bytes[i] == b'\n' { b'\n' } else { b' ' });
                    i += 1;
                }
            }
            _ => {
                out.push(b);
                i += 1;
            }
        }
    }

    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}
