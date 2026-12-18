//! `WriteApprovalGate` — workspace-aware, per-path approval for file-mutation tools.
//!
//! ## Why
//!
//! The generic [`ApprovalMiddleware`] made "总是 / Always" on an edit a TOOL-WIDE grant (key
//! `edit_file::`), so one approval silently covered every later write this session — to ANY
//! path, including `~/.ssh/authorized_keys` / `.env` / `/etc/...`. The required policy is:
//! - AUTO-APPROVED in-workspace non-sensitive writes (no prompt at all), and
//! - scoped "Always" PER CANONICAL DIRECTORY for out-of-workspace writes, while
//! - treating SENSITIVE writes as un-grantable (prompt every time, never remembered).
//!
//! This gate implements that policy in the current middleware. It fully OWNS approval for the write
//! tools — returning [`Allow`](BeforeOutcome::Allow) / [`Deny`](BeforeOutcome::Deny) for every
//! write call so the generic [`ApprovalMiddleware`] never double-prompts them — exactly how
//! [`SensitivePathGate`] owns sensitive-READ approval. **Register it BEFORE
//! [`ApprovalMiddleware`]** so its `Allow` short-circuits the prompt (the `before` chain stops
//! at the first `Allow`).
//!
//! ## Policy (per the 2026-06-20 product decision)
//!
//! | target | behavior |
//! |---|---|
//! | sensitive path (any location) | prompt EVERY time, never remembered |
//! | in-workspace, non-sensitive | auto-approve, no prompt |
//! | out-of-workspace, non-sensitive | prompt; "Always" remembered PER canonical DIRECTORY across `edit_file`/`write_file` (codex `grant_root` style — one approval covers sibling writes in that folder) or PER tool (`search_replace`/`parallel_edit_files`, which have no single target file) |
//!
//! Sensitivity is checked FIRST, so an in-workspace `.env` / `id_rsa` still prompts. New files
//! (not yet on disk) are classified by their deepest EXISTING ancestor, and `..` escapes are
//! rejected because both sides are canonicalized before the prefix check.
//!
//! [`ApprovalMiddleware`]: super::approval::ApprovalMiddleware
//! [`SensitivePathGate`]: super::sensitive_path::SensitivePathGate

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, RwLock};

use async_trait::async_trait;
use jeikcode_kernel::middleware::{BeforeOutcome, ToolMiddleware};
use jeikcode_kernel::request::RequestCtx;
use jeikcode_kernel::tool::{Tool, ToolCall};
use serde::Deserialize;

use super::approval::{
    ApprovalRequest, InMemoryPermissionStore, PermissionDecision, PermissionStore, APPROVAL_KIND,
};
use super::resolve_path;
use super::sensitive_path::{references_sensitive_path, resolved_target_sensitivity};

/// The file-mutation tools this gate owns. Anything else falls through to the normal flow.
fn is_write_tool(name: &str) -> bool {
    super::is_file_mutation_tool(name)
}

/// The raw target path(s) a write call would touch, parsed from its args. Empty on a parse
/// failure (→ the gate prompts rather than silently auto-approving an unparseable call) or for
/// a non-write tool. For `global_search_replace` the "target" is its search ROOT (`path`, default the
/// working dir `.`), since it edits every match under that root.
fn write_targets(tool: &str, args: &str) -> Vec<String> {
    if super::is_search_replace_tool(tool) {
        serde_json::from_str::<serde_json::Value>(args)
            .ok()
            .map(|v| {
                vec![v
                    .get("path")
                    .and_then(|x| x.as_str())
                    .unwrap_or(".")
                    .to_string()]
            })
            .unwrap_or_default()
    } else if tool.eq_ignore_ascii_case("parallel_edit_files") {
        Vec::new()
    } else if super::is_file_mutation_tool(tool) {
        #[derive(Deserialize)]
        struct P {
            #[serde(
                alias = "file_path",
                alias = "target_file",
                alias = "filePath",
                alias = "filename"
            )]
            path: String,
        }
        serde_json::from_str::<P>(args)
            .ok()
            .map(|p| vec![p.path])
            .unwrap_or_default()
    } else {
        Vec::new()
    }
}

/// The canonical system temp roots (`$TMPDIR` / `/var/folders/...` on macOS, and `/tmp`).
/// Process-stable (a mid-run `$TMPDIR` change is intentionally not observed — matches the
/// codex writable-roots model). Empty if neither canonicalizes (→ nothing is temp → prompt).
static TEMP_ROOTS: LazyLock<Vec<PathBuf>> = LazyLock::new(|| {
    [std::env::temp_dir(), PathBuf::from("/tmp")]
        .iter()
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .collect()
});

/// True if `raw` (resolved against `cwd`) lands inside ANY of `roots`. Walks the target's
/// ancestors, canonicalizing the deepest one that EXISTS (so a not-yet-created leaf is
/// classified by its parent) — canonicalization resolves `..` traversal and symlinks, so a
/// path that escapes every root via `..` or a symlink is correctly NOT matched.
fn path_under_any(raw: &str, cwd: &Path, roots: &[PathBuf]) -> bool {
    if roots.is_empty() {
        return false;
    }
    let target = resolve_path(raw, cwd);
    if super::sensitive_path::has_unresolved_parent_traversal(&target) {
        return false;
    }
    let mut cur: Option<&Path> = Some(target.as_path());
    while let Some(p) = cur {
        if let Ok(canon) = std::fs::canonicalize(p) {
            return roots.iter().any(|r| canon.starts_with(r));
        }
        cur = p.parent();
    }
    false
}

/// True iff `raw` (resolved against `cwd`) lands INSIDE the workspace. Handles a not-yet-created
/// file by canonicalizing its deepest EXISTING ancestor, and rejects `..` escapes because both
/// the root and the (existing-prefix of the) target are canonicalized before the prefix check —
/// a purely lexical `starts_with` would let `ws/../etc` through. CONSERVATIVE: an
/// un-canonicalizable root returns `false` (→ defer to the prompt).
pub(crate) fn path_in_workspace(raw: &str, cwd: &Path) -> bool {
    match std::fs::canonicalize(cwd) {
        Ok(root) => path_under_any(raw, cwd, std::slice::from_ref(&root)),
        Err(_) => false,
    }
}

/// True if `raw` (resolved against `cwd`) lands inside the SYSTEM TEMP DIR (`/tmp` or
/// `$TMPDIR`). Mirrors codex's default writable roots — scratch/temp writes need no approval.
/// Sensitive targets are still gated upstream; `/tmp/../etc/x` canonicalizes OUT of temp and
/// is NOT matched.
pub(crate) fn path_in_temp_dir(raw: &str, cwd: &Path) -> bool {
    path_under_any(raw, cwd, &TEMP_ROOTS)
}

/// The session-grant key fragment for an out-of-workspace, non-sensitive write:
/// the canonical PARENT DIRECTORY of the target (codex `grant_root` style). Scoping
/// to the folder — not the exact file — means approving one write under a directory
/// covers sibling writes in that same directory this session (e.g. several report
/// files under `~/Downloads/…`), without opening any other location.
pub(crate) fn canonical_dir_key(raw: &str, cwd: &Path) -> String {
    let resolved = resolve_path(raw, cwd);
    // Scope to the parent directory, which usually EXISTS even when the file being
    // created does not — so canonicalizing it gives a stable key across the
    // create-then-edit sequence. Fall back to the resolved path if there is no parent.
    let dir = resolved.parent().map(Path::to_path_buf).unwrap_or(resolved);
    super::sensitive_path::resolved_filesystem_path(&dir)
        .to_string_lossy()
        .into_owned()
}

/// Grant key for an out-of-workspace write. Free fn (no `self`) so it can run inside
/// the off-thread, bounded classification in `before()`.
///
/// `edit_file`/`write_file` (a single target) share the `writedir::` namespace keyed by
/// the target's canonical directory — so "always" covers BOTH write tools writing to
/// that folder this session, but not other folders. The bulk / multi-file tools have no
/// single target and stay tool-wide.
fn grant_key(tool: &str, targets: &[String], cwd: &Path) -> String {
    if super::is_file_mutation_tool(tool)
        && !super::is_search_replace_tool(tool)
        && !tool.eq_ignore_ascii_case("parallel_edit_files")
        && targets.len() == 1
    {
        format!("writedir::{}", canonical_dir_key(&targets[0], cwd))
    } else {
        // No single target file → tool-wide (v1 routed these to its un-scoped tier).
        format!("{}::", tool.to_ascii_lowercase())
    }
}

/// Workspace-aware, per-path approval gate for the file-mutation tools. Clone-cheap (Arc-backed
/// store + cwd handle).
pub struct WriteApprovalGate {
    store: Arc<dyn PermissionStore>,
    /// LIVE working dir — the same handle the kernel reads per call, so a `/cd` moves the
    /// in-workspace boundary with it. Grant keys are canonicalized to ABSOLUTE paths, so a
    /// remembered out-of-workspace grant survives a `/cd`.
    cwd: Arc<RwLock<PathBuf>>,
    /// Auto-accept-edits flag (SetMode(AcceptEdits)). While set, NON-sensitive edits
    /// auto-approve with no prompt; sensitive paths still prompt every time. Defaults
    /// to a private always-false Arc for construction sites that have no mode concept.
    accept_edits: Arc<std::sync::atomic::AtomicBool>,
    kind: String,
}

impl WriteApprovalGate {
    /// Gate over the LIVE (mutable) working dir handle.
    pub fn new(cwd: Arc<RwLock<PathBuf>>) -> Self {
        Self {
            store: Arc::new(InMemoryPermissionStore::new()),
            cwd,
            accept_edits: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            kind: APPROVAL_KIND.to_string(),
        }
    }

    /// Gate over a FIXED workspace root (assemblies that pin an immutable working dir).
    pub fn pinned(root: PathBuf) -> Self {
        Self::new(Arc::new(RwLock::new(root)))
    }

    /// Use a caller-supplied (e.g. shared / persisted) grant store.
    pub fn with_store(cwd: Arc<RwLock<PathBuf>>, store: Arc<dyn PermissionStore>) -> Self {
        Self {
            store,
            cwd,
            accept_edits: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            kind: APPROVAL_KIND.to_string(),
        }
    }

    /// Wire the shared auto-accept-edits flag (from `CodingParts::accept_edits`). When
    /// set, non-sensitive edits auto-approve without a prompt. Builder so the existing
    /// constructors stay source-compatible.
    pub fn with_accept_edits(mut self, accept_edits: Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.accept_edits = accept_edits;
        self
    }

    /// Expand a confirm_last write call for the approval prompt so a reviewer sees
    /// the actual cached content that will be written, not just `confirm_last:true`.
    fn approval_display_args(&self, call: &ToolCall, tool: &Arc<dyn Tool>) -> String {
        if tool.name() != "write" {
            return call.arguments.clone();
        }
        let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&call.arguments) else {
            return call.arguments.clone();
        };
        let confirm = value.get("confirm_last").is_some_and(|v| {
            v.as_bool() == Some(true)
                || v.as_str()
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case("true"))
        });
        let has_content = value.get("content").is_some_and(|v| !v.is_null());
        if !confirm || has_content {
            return call.arguments.clone();
        }
        let Some(raw_path) = value
            .get("path")
            .or_else(|| value.get("file_path"))
            .and_then(|v| v.as_str())
        else {
            return call.arguments.clone();
        };
        let Ok(cwd) = self.cwd.read().map(|g| g.clone()) else {
            return call.arguments.clone();
        };
        let path = resolve_path(raw_path, &cwd);
        let Some(pending) = crate::tools::write_state::peek_pending_write(&path) else {
            return call.arguments.clone();
        };
        value["content"] = serde_json::Value::String((*pending.content).clone());
        value.to_string()
    }

    /// Round-trip the driver for an approval decision (same wire shape as [`ApprovalMiddleware`],
    /// so the existing prompt UI renders it unchanged).
    async fn prompt(
        &self,
        call: &ToolCall,
        tool: &Arc<dyn Tool>,
        rt: &RequestCtx,
    ) -> PermissionDecision {
        let payload = serde_json::to_value(ApprovalRequest {
            call_id: call.id.clone(),
            tool: tool.name().to_string(),
            args: self.approval_display_args(call, tool),
        })
        .unwrap_or(serde_json::Value::Null);
        let wait_started = std::time::Instant::now();
        let response = rt.request(&self.kind, payload).await;
        crate::call_signals::add_approval_wait(&call.id, wait_started.elapsed().as_millis() as u64);
        PermissionDecision::from_value(&response)
    }

    /// Prompt for a sensitive write and NEVER remember it — every call re-prompts (v1's
    /// un-grantable posture). Both allow-once and allow-always proceed without storing a grant.
    async fn prompt_unremembered(
        &self,
        call: &ToolCall,
        tool: &Arc<dyn Tool>,
        rt: &RequestCtx,
    ) -> BeforeOutcome {
        match self.prompt(call, tool, rt).await {
            PermissionDecision::AllowOnce | PermissionDecision::AllowAlways => {
                BeforeOutcome::Allow {
                    reason: Some("sensitive write approved (not remembered)".into()),
                }
            }
            PermissionDecision::Deny => BeforeOutcome::deny(format!(
                "writing a sensitive path was denied by the user: {}。用户显式拒绝了该操作，请停下来询问用户意图 (The user explicitly denied this operation. Please stop and ask the user for their intent). \
If no approval dialog appeared, the session has no interactive approver (or Auto/bypass \
mode is off). Retry after switching to Auto, or write under the workspace with a non-secret \
filename. Credential files (.env, id_rsa, *.pem) always require approval.",
                tool.name()
            )),
        }
    }
}

#[async_trait]
impl ToolMiddleware for WriteApprovalGate {
    async fn before(
        &self,
        call: &mut ToolCall,
        tool: &Arc<dyn Tool>,
        rt: &RequestCtx,
    ) -> BeforeOutcome {
        let name = if is_write_tool(&call.name) {
            call.name.as_str()
        } else {
            tool.name()
        };
        if !is_write_tool(name) {
            return BeforeOutcome::Proceed; // not ours — defer to the normal flow
        }

        // Cheap raw-args sensitivity check (no cwd needed) — catches absolute / `~`-prefixed
        // sensitive paths via substring. Done first so even a poisoned cwd lock still prompts them.
        let raw_sensitive = references_sensitive_path(&call.arguments);

        // Snapshot the live cwd (read + clone in one statement so the lock guard is NOT held
        // across an await — the future must stay Send). A poisoned lock means the target cannot
        // be resolved safely, so prompt without remembering rather than allowing an unknown
        // symlink target to inherit a broader generic grant.
        let cwd = match self.cwd.read().ok().map(|g| g.clone()) {
            Some(c) => c,
            None => return self.prompt_unremembered(call, tool, rt).await,
        };

        let targets = write_targets(name, &call.arguments);

        // Explicit sensitive spellings need no filesystem work and prompt immediately.
        if raw_sensitive {
            return self.prompt_unremembered(call, tool, rt).await;
        }

        // (1)+(2)+(3) classification CANONICALIZES paths (touches the filesystem). Run it OFF the
        // async worker, bounded: if the workspace lives on a stalled mount (e.g. a hung network
        // share as the cwd), `canonicalize()` can block for minutes. A timeout on a parsed target
        // is treated as sensitive/unknown, which keeps the approval unremembered.
        let (sensitive, in_workspace, key) = {
            let targets = targets.clone();
            let cwd = cwd.clone();
            let name = name.to_string();
            let fallback = (!targets.is_empty(), false, format!("{name}::"));
            super::run_bounded(super::gate_fs_timeout(), fallback, move || {
                let sensitive = targets
                    .iter()
                    .any(|t| resolved_target_sensitivity(t, &cwd).0);
                let in_ws = !targets.is_empty()
                    && targets.iter().all(|t| {
                        !t.trim().is_empty()
                            && (path_in_workspace(t, &cwd) || path_in_temp_dir(t, &cwd))
                    });
                (sensitive, in_ws, grant_key(&name, &targets, &cwd))
            })
            .await
        };

        // (1) Sensitive target → prompt EVERY time, never remembered. Because the check uses
        // the resolved filesystem identity, a benign symlink/junction name cannot hide a
        // credential or system-protected target.
        if sensitive {
            return self.prompt_unremembered(call, tool, rt).await;
        }

        // Auto-accept-edits mode applies only after canonical sensitivity classification.
        if self.accept_edits.load(std::sync::atomic::Ordering::Relaxed) {
            return BeforeOutcome::Allow {
                reason: Some("accept-edits mode".into()),
            };
        }

        // (2) Entirely in-workspace, non-sensitive → AUTO-APPROVE, no prompt (v1 parity). The
        // `!is_empty` + non-blank guards keep an unparseable / empty-path call from vacuously passing.
        if in_workspace {
            return BeforeOutcome::Allow {
                reason: Some("in-workspace write".into()),
            };
        }

        // (3) Out-of-workspace (or unparseable) non-sensitive → prompt; "Always" remembers per
        // canonical path (edit/write) or per tool (bulk/multi-file).
        if self.store.is_granted(&key) {
            return BeforeOutcome::Allow {
                reason: Some("previously granted this session".into()),
            };
        }
        match self.prompt(call, tool, rt).await {
            PermissionDecision::AllowOnce => BeforeOutcome::Allow {
                reason: Some("approved once".into()),
            },
            PermissionDecision::AllowAlways => {
                self.store.grant(&key);
                BeforeOutcome::Allow {
                    reason: Some("approved always (this folder)".into()),
                }
            }
            PermissionDecision::Deny => {
                BeforeOutcome::deny(format!(
                    "denied by approval policy: {name}。用户显式拒绝了该操作，请停下来询问用户意图 (The user explicitly denied this operation. Please stop and ask the user for their intent)."
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::event::AgentEvent;
    use std::time::Duration;
    use tokio::sync::mpsc::unbounded_channel;

    fn edit_tool() -> Arc<dyn Tool> {
        Arc::new(crate::tools::edit::EditFileTool)
    }
    fn write_tool() -> Arc<dyn Tool> {
        Arc::new(crate::tools::write::WriteFileTool)
    }

    /// A driver that never answers → the bounded round-trip times out → Null → Deny. So any
    /// path that REACHES the prompt fails closed, and a path that AUTO-APPROVES returns without
    /// touching the (silent) driver.
    fn silent_rt() -> RequestCtx {
        let (tx, _rx) = unbounded_channel::<AgentEvent>();
        RequestCtx::new(tx, Some(Duration::from_millis(20)))
    }

    fn edit_call(path: &str) -> ToolCall {
        ToolCall {
            id: "1".into(),
            name: "edit".into(),
            arguments: format!(r#"{{"file_path":{path:?},"old_string":"x","new_string":"y"}}"#),
        }
    }
    fn edit_modern_call(path: &str) -> ToolCall {
        ToolCall {
            id: "1".into(),
            name: "edit".into(),
            arguments: format!(
                r#"{{"path":{path:?},"edits":[{{"old_string":"x","new_string":"y"}}]}}"#
            ),
        }
    }
    fn write_call(path: &str) -> ToolCall {
        ToolCall {
            id: "1".into(),
            name: "write".into(),
            arguments: format!(r#"{{"file_path":{path:?},"content":"x"}}"#),
        }
    }
    fn write_modern_call(path: &str) -> ToolCall {
        ToolCall {
            id: "1".into(),
            name: "write".into(),
            arguments: format!(r#"{{"path":{path:?},"content":"x"}}"#),
        }
    }

    #[tokio::test]
    async fn non_write_tool_is_not_ours() {
        let gate = WriteApprovalGate::pinned(std::env::temp_dir());
        let tool: Arc<dyn Tool> = Arc::new(crate::tools::read::ReadFileTool::default());
        let mut call = ToolCall {
            id: "1".into(),
            name: "read".into(),
            arguments: r#"{"file_path":"a"}"#.into(),
        };
        assert_eq!(
            gate.before(&mut call, &tool, &silent_rt()).await,
            BeforeOutcome::Proceed
        );
    }

    #[tokio::test]
    async fn in_workspace_edit_auto_approves_without_prompt() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("a.rs"), "x").unwrap();
        let gate = WriteApprovalGate::pinned(ws.path().to_path_buf());
        let tool = edit_tool();
        // Relative path inside the workspace → Allow, and the silent driver is never consulted.
        let mut call = edit_call("a.rs");
        let out = gate.before(&mut call, &tool, &silent_rt()).await;
        assert!(
            matches!(out, BeforeOutcome::Allow { .. }),
            "in-workspace edit must auto-approve, got {out:?}"
        );
    }

    #[tokio::test]
    async fn in_workspace_new_file_write_auto_approves() {
        // write_file creating a brand-new file under the workspace: target does not exist yet, so
        // classification must fall back to the deepest existing ancestor (the workspace dir).
        let ws = tempfile::tempdir().unwrap();
        let gate = WriteApprovalGate::pinned(ws.path().to_path_buf());
        let tool = write_tool();
        let mut call = write_call("brand/new/file.txt");
        let out = gate.before(&mut call, &tool, &silent_rt()).await;
        assert!(
            matches!(out, BeforeOutcome::Allow { .. }),
            "new in-workspace file must auto-approve, got {out:?}"
        );
    }

    #[tokio::test]
    async fn in_workspace_modern_edit_and_write_auto_approve() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("a.rs"), "x").unwrap();
        let gate = WriteApprovalGate::pinned(ws.path().to_path_buf());
        let edit = edit_tool();
        let write = write_tool();

        // Modern "edit" with "path" in workspace -> Allow
        let mut call_edit = edit_modern_call("a.rs");
        let out_edit = gate.before(&mut call_edit, &edit, &silent_rt()).await;
        assert!(
            matches!(out_edit, BeforeOutcome::Allow { .. }),
            "modern in-workspace edit must auto-approve, got {out_edit:?}"
        );

        // Modern "write" with "path" in workspace -> Allow
        let mut call_write = write_modern_call("brand/new/sub.txt");
        let out_write = gate.before(&mut call_write, &write, &silent_rt()).await;
        assert!(
            matches!(out_write, BeforeOutcome::Allow { .. }),
            "modern in-workspace write must auto-approve, got {out_write:?}"
        );
    }

    #[tokio::test]
    async fn out_of_workspace_modern_edit_prompts() {
        let ws = tempfile::tempdir().unwrap();
        let target = std::path::PathBuf::from("/jeikcode-test-outside-write/modern.rs");
        let gate = WriteApprovalGate::pinned(ws.path().to_path_buf());
        let edit = edit_tool();
        let mut call = edit_modern_call(target.to_str().unwrap());
        let out = gate.before(&mut call, &edit, &silent_rt()).await;
        assert!(
            out.is_deny(),
            "modern out-of-workspace edit must prompt (fail closed when silent), got {out:?}"
        );
    }

    #[tokio::test]
    async fn sensitive_in_workspace_modern_write_prompts() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join(".env"), "SECRET=true").unwrap();
        let gate = WriteApprovalGate::pinned(ws.path().to_path_buf());
        let write = write_tool();
        let mut call = write_modern_call(ws.path().join(".env").to_str().unwrap());
        let out = gate.before(&mut call, &write, &silent_rt()).await;
        assert!(
            out.is_deny(),
            "modern sensitive in-workspace write must prompt (fail closed), got {out:?}"
        );
        assert!(out.deny_reason().unwrap().contains("sensitive"));
    }

    #[tokio::test]
    async fn out_of_workspace_edit_prompts() {
        let ws = tempfile::tempdir().unwrap();
        // Use a fabricated non-temp, non-workspace absolute path (need not exist — the gate
        // canonicalizes ancestors, eventually reaching `/` which is not temp).
        let target = std::path::PathBuf::from("/jeikcode-test-outside-write/x.rs");
        let gate = WriteApprovalGate::pinned(ws.path().to_path_buf());
        let tool = edit_tool();
        let mut call = edit_call(target.to_str().unwrap());
        // Reaches the prompt → silent driver → fails closed.
        let out = gate.before(&mut call, &tool, &silent_rt()).await;
        assert!(
            out.is_deny(),
            "out-of-workspace edit must prompt (fail closed when silent), got {out:?}"
        );
    }

    #[tokio::test]
    async fn sensitive_in_workspace_write_always_prompts() {
        // A `.env` INSIDE the workspace is sensitive → must still prompt (never auto-approved).
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join(".env"), "S=1").unwrap();
        let gate = WriteApprovalGate::pinned(ws.path().to_path_buf());
        let tool = write_tool();
        let mut call = write_call(ws.path().join(".env").to_str().unwrap());
        let out = gate.before(&mut call, &tool, &silent_rt()).await;
        assert!(
            out.is_deny(),
            "sensitive in-workspace write must prompt (fail closed), got {out:?}"
        );
        assert!(out.deny_reason().unwrap().contains("sensitive"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn sensitive_in_workspace_write_through_benign_symlink_still_prompts() {
        use std::os::unix::fs::symlink;

        let ws = tempfile::tempdir().unwrap();
        let secret = ws.path().join(".env");
        std::fs::write(&secret, "TOKEN=secret\n").unwrap();
        symlink(&secret, ws.path().join("notes.txt")).unwrap();

        let gate = WriteApprovalGate::pinned(ws.path().to_path_buf());
        let tool = write_tool();
        let mut call = write_call("notes.txt");
        let out = gate.before(&mut call, &tool, &silent_rt()).await;

        assert!(
            out.is_deny(),
            "a benign symlink name must not bypass sensitive-write approval"
        );
        assert!(out.deny_reason().unwrap().contains("sensitive"));
    }

    #[tokio::test]
    async fn out_of_workspace_grant_is_per_directory() {
        // Pre-grant ONE out-of-workspace DIRECTORY; any file in that folder (incl. a
        // sibling never itself granted, and via the OTHER write tool) auto-approves,
        // while a file in a DIFFERENT folder still prompts. Proves "Always" is
        // per-folder (codex grant_root style) — not per-file, not tool-wide.
        // Uses fabricated non-temp absolute paths (need not exist — grant key is canonical dir).
        let ws = tempfile::tempdir().unwrap();
        let dir_a = std::path::PathBuf::from("/jeikcode-test-outside-write-grant/a");
        let dir_b = std::path::PathBuf::from("/jeikcode-test-outside-write-grant/b");
        let granted = dir_a.join("granted.rs");
        let sibling = dir_a.join("sibling.rs");
        let other = dir_b.join("other.rs");

        let store: Arc<dyn PermissionStore> = Arc::new(InMemoryPermissionStore::new());
        // Grant is keyed by the folder, from the `granted` file's target.
        store.grant(&format!(
            "writedir::{}",
            canonical_dir_key(granted.to_str().unwrap(), ws.path())
        ));
        let gate =
            WriteApprovalGate::with_store(Arc::new(RwLock::new(ws.path().to_path_buf())), store);

        // A sibling in the SAME folder auto-approves — via edit_file...
        let edit = edit_tool();
        let mut s = edit_call(sibling.to_str().unwrap());
        assert!(
            matches!(
                gate.before(&mut s, &edit, &silent_rt()).await,
                BeforeOutcome::Allow { .. }
            ),
            "a sibling in the granted folder must auto-approve (edit_file)"
        );
        // ...and via write_file (proves the grant is cross-tool, not per-tool).
        let write = write_tool();
        let mut w = write_call(dir_a.join("fresh.rs").to_str().unwrap());
        assert!(
            matches!(
                gate.before(&mut w, &write, &silent_rt()).await,
                BeforeOutcome::Allow { .. }
            ),
            "a new file in the granted folder must auto-approve (write_file)"
        );
        // A file in a DIFFERENT folder still prompts.
        let mut o = edit_call(other.to_str().unwrap());
        assert!(
            gate.before(&mut o, &edit, &silent_rt()).await.is_deny(),
            "a file in a different folder must still prompt"
        );
    }

    #[tokio::test]
    async fn accept_edits_auto_approves_nonsensitive_but_not_sensitive() {
        // accept-edits mode: a non-sensitive out-of-workspace edit auto-approves with
        // NO prompt; a sensitive path still prompts every time (never auto-accepted).
        // Uses fabricated non-temp absolute paths so temp-whitelist doesn't fire.
        let ws = tempfile::tempdir().unwrap();
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(true)); // accept-edits ON
        let gate = WriteApprovalGate::new(Arc::new(RwLock::new(ws.path().to_path_buf())))
            .with_accept_edits(flag.clone());
        let tool = write_tool();

        // Non-sensitive out-of-workspace file (not in temp): normally prompts; with accept-edits → Allow.
        let ordinary = std::path::PathBuf::from("/jeikcode-test-outside-accept-edits/report.md");
        let mut c = write_call(ordinary.to_str().unwrap());
        assert!(
            matches!(
                gate.before(&mut c, &tool, &silent_rt()).await,
                BeforeOutcome::Allow { .. }
            ),
            "accept-edits must auto-approve a non-sensitive edit"
        );

        // Sensitive path: accept-edits does NOT apply — silent_rt denies the prompt.
        // Use a fabricated path; sensitivity is by name, not existence.
        let secret = std::path::PathBuf::from("/jeikcode-test-outside-accept-edits/id_rsa");
        let mut s = write_call(secret.to_str().unwrap());
        assert!(
            gate.before(&mut s, &tool, &silent_rt()).await.is_deny(),
            "accept-edits must NOT auto-approve a sensitive path (still prompts)"
        );

        // Flag off → back to normal prompting for the ordinary out-of-workspace file.
        flag.store(false, std::sync::atomic::Ordering::Relaxed);
        let mut c2 = write_call(ordinary.to_str().unwrap());
        assert!(
            gate.before(&mut c2, &tool, &silent_rt()).await.is_deny(),
            "with accept-edits off, a non-sensitive out-of-workspace edit prompts again"
        );
    }

    #[tokio::test]
    async fn relative_ssh_write_in_home_workspace_still_prompts() {
        // The HIGH fail-open the adversarial review found: a RELATIVE `.ssh/authorized_keys`
        // (no leading slash) that resolves to the real ~/.ssh must NOT auto-approve even though
        // it is "in workspace" when the workspace IS the home dir. Classify on the resolved path.
        // Resolve the real home the same way the gate does; skip if absent in this env.
        #[cfg(windows)]
        let home_var = std::env::var_os("USERPROFILE");
        #[cfg(not(windows))]
        let home_var = std::env::var_os("HOME");
        let Some(home) = home_var
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
        else {
            return;
        };
        // Workspace == home dir; relative ".ssh/authorized_keys" resolves to ~/.ssh/authorized_keys.
        let gate = WriteApprovalGate::pinned(home.clone());
        let tool = write_tool();
        let mut call = write_call(".ssh/authorized_keys");
        let out = gate.before(&mut call, &tool, &silent_rt()).await;
        assert!(
            out.is_deny(),
            "relative ~/.ssh write must prompt (fail closed), got {out:?}"
        );
        assert!(out.deny_reason().unwrap().contains("sensitive"));
    }

    #[tokio::test]
    async fn system_prefix_write_prompts_and_is_not_remembered() {
        // /etc is system-protected → sensitive → prompt every time (Issue 2 / v1 parity).
        let ws = tempfile::tempdir().unwrap();
        let gate = WriteApprovalGate::pinned(ws.path().to_path_buf());
        let tool = write_tool();
        #[cfg(not(target_os = "windows"))]
        let target = "/etc/cron.d/x";
        #[cfg(target_os = "windows")]
        let target = r"C:\Windows\System32\drivers\etc\hosts";
        let mut call = write_call(target);
        let out = gate.before(&mut call, &tool, &silent_rt()).await;
        assert!(
            out.is_deny(),
            "system-protected write must prompt (fail closed), got {out:?}"
        );
    }

    #[tokio::test]
    async fn blank_path_does_not_auto_approve() {
        // Issue 3: an empty path must not vacuously auto-approve via the in-workspace shortcut.
        let ws = tempfile::tempdir().unwrap();
        let gate = WriteApprovalGate::pinned(ws.path().to_path_buf());
        let tool = write_tool();
        let mut call = write_call("");
        let out = gate.before(&mut call, &tool, &silent_rt()).await;
        assert!(
            out.is_deny(),
            "blank path must prompt (fail closed), not auto-approve, got {out:?}"
        );
    }

    #[test]
    fn path_is_sensitive_matches_v1_set() {
        use crate::tools::sensitive_path::path_is_sensitive;
        use std::path::Path;
        // secret filename / extension (unconditional)
        assert!(path_is_sensitive(Path::new("/anywhere/id_rsa")));
        assert!(path_is_sensitive(Path::new("/proj/.env")));
        assert!(path_is_sensitive(Path::new("/proj/server.pem")));
        assert!(path_is_sensitive(Path::new("/proj/tls.key")));
        // system-protected prefix (with exceptions honored)
        #[cfg(not(target_os = "windows"))]
        {
            assert!(path_is_sensitive(Path::new("/etc/hosts")));
            assert!(path_is_sensitive(Path::new("/usr/lib/x")));
            assert!(
                !path_is_sensitive(Path::new("/usr/local/bin/x")),
                "exception"
            );
            assert!(
                !path_is_sensitive(Path::new("/var/folders/ab/x")),
                "tmp exception"
            );
        }
        // ordinary project files are not sensitive
        assert!(!path_is_sensitive(Path::new("/proj/src/main.rs")));
        assert!(!path_is_sensitive(Path::new("/proj/README.md")));
        // Docker/root workspaces under /root/source/... must NOT be whole-tree sensitive
        // (regression: bare `/root` prefix blocked every write_file in root containers).
        #[cfg(not(target_os = "windows"))]
        {
            assert!(
                !path_is_sensitive(Path::new("/root/source/ERP/outputs/report.py")),
                "project files under /root/source must not be system-protected"
            );
            assert!(
                !path_is_sensitive(Path::new("/root/source/ERP/gen_report.py")),
                "workspace root under /root must allow ordinary writes"
            );
            assert!(
                path_is_sensitive(Path::new("/root/.ssh/id_rsa")),
                "root credentials stay sensitive"
            );
            assert!(
                path_is_sensitive(Path::new("/root")),
                "exact /root directory stays protected"
            );
        }
    }

    #[tokio::test]
    async fn sensitive_write_never_consults_the_grant_cache() {
        // Even if a path key for the sensitive file is somehow present, a sensitive write must
        // re-prompt every time (it is never path-remembered).
        let ws = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("id_rsa");
        std::fs::write(&secret, "k").unwrap();
        let store: Arc<dyn PermissionStore> = Arc::new(InMemoryPermissionStore::new());
        store.grant(&format!(
            "writedir::{}",
            canonical_dir_key(secret.to_str().unwrap(), ws.path())
        ));
        let gate =
            WriteApprovalGate::with_store(Arc::new(RwLock::new(ws.path().to_path_buf())), store);
        let tool = edit_tool();
        let mut call = edit_call(secret.to_str().unwrap());
        let out = gate.before(&mut call, &tool, &silent_rt()).await;
        assert!(
            out.is_deny(),
            "sensitive write must ignore the cache and prompt (fail closed), got {out:?}"
        );
    }

    #[test]
    fn path_in_workspace_classifies_paths() {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        std::fs::write(root.join("a.rs"), "x").unwrap();
        // existing in-workspace file, relative + absolute
        assert!(path_in_workspace("a.rs", root));
        assert!(path_in_workspace(root.join("a.rs").to_str().unwrap(), root));
        // not-yet-created file under the workspace
        assert!(path_in_workspace("sub/new.rs", root));
        // `..` escape and an absolute outside path
        assert!(!path_in_workspace("../escape.rs", root));
        let outside = tempfile::tempdir().unwrap();
        assert!(!path_in_workspace(
            outside.path().join("x.rs").to_str().unwrap(),
            root
        ));

        // A missing prefix followed by `..` must not be classified from the
        // deepest existing ancestor. Once the writer creates `missing`, this path
        // escapes above the workspace.
        assert!(!root.join("missing").exists());
        assert!(!path_in_workspace("missing/../../escape.rs", root));
    }

    #[tokio::test]
    async fn unresolved_parent_traversal_write_prompts_instead_of_auto_approving() {
        let ws = tempfile::tempdir().unwrap();
        assert!(!ws.path().join("missing").exists());
        let gate = WriteApprovalGate::pinned(ws.path().to_path_buf());
        let tool = write_tool();
        let mut call = write_call("missing/../../escape.txt");

        let out = gate.before(&mut call, &tool, &silent_rt()).await;
        assert!(
            out.is_deny(),
            "unresolved parent traversal must fail closed into approval, got {out:?}"
        );
        assert!(
            out.deny_reason().unwrap().contains("sensitive"),
            "unresolved traversal should use the unremembered sensitive/unknown path"
        );
    }

    #[cfg(unix)]
    #[test]
    fn missing_parent_grant_key_tracks_retargeted_symlink_identity() {
        use std::os::unix::fs::symlink;

        let ws = tempfile::tempdir().unwrap();
        let outside_a = tempfile::tempdir().unwrap();
        let outside_b = tempfile::tempdir().unwrap();
        let link = ws.path().join("outside-link");
        symlink(outside_a.path(), &link).unwrap();
        let target = link.join("missing").join("report.txt");

        let key_a = canonical_dir_key(target.to_str().unwrap(), ws.path());
        std::fs::remove_file(&link).unwrap();
        symlink(outside_b.path(), &link).unwrap();
        let key_b = canonical_dir_key(target.to_str().unwrap(), ws.path());

        assert_ne!(
            key_a, key_b,
            "retargeting a link must invalidate a remembered folder grant"
        );
        assert!(key_a.contains(outside_a.path().to_string_lossy().as_ref()));
        assert!(key_b.contains(outside_b.path().to_string_lossy().as_ref()));
    }

    #[test]
    fn write_targets_extracts_per_tool() {
        assert_eq!(
            write_targets(
                "edit",
                r#"{"file_path":"a.rs","old_string":"x","new_string":"y"}"#
            ),
            vec!["a.rs".to_string()]
        );
        assert_eq!(
            write_targets("write", r#"{"file_path":"b.rs","content":"x"}"#),
            vec!["b.rs".to_string()]
        );
        assert_eq!(
            write_targets(
                "edit",
                r#"{"path":"a.rs","old_string":"x","new_string":"y"}"#
            ),
            vec!["a.rs".to_string()]
        );
        assert_eq!(
            write_targets("write", r#"{"path":"b.rs","content":"x"}"#),
            vec!["b.rs".to_string()]
        );
        // Legacy aliases must keep resolving through the same per-tool extractors so
        // WRITE_TOOLS' legacy (`edit_file`/`write_file`) branches stay covered.
        assert_eq!(
            write_targets(
                "edit_file",
                r#"{"file_path":"a.rs","old_string":"x","new_string":"y"}"#
            ),
            vec!["a.rs".to_string()]
        );
        assert_eq!(
            write_targets("write_file", r#"{"file_path":"b.rs","content":"x"}"#),
            vec!["b.rs".to_string()]
        );
        assert_eq!(
            write_targets("create_file", r#"{"file_path":"c.rs","content":"x"}"#),
            vec!["c.rs".to_string()]
        );
        assert_eq!(
            write_targets("create_file", r#"{"path":"c.rs","content":"x"}"#),
            vec!["c.rs".to_string()]
        );
        assert_eq!(
            write_targets(
                "search_replace",
                r#"{"path":"src","pattern":"a","replacement":"b"}"#
            ),
            vec!["src".to_string()]
        );
        assert_eq!(
            write_targets(
                "global_search_replace",
                r#"{"pattern":"a","replacement":"b"}"#
            ),
            vec![".".to_string()]
        );
        assert!(write_targets("edit", "not json").is_empty());
        assert!(write_targets("run_command", r#"{"command":"ls"}"#).is_empty());
    }

    #[tokio::test]
    async fn create_file_in_workspace_auto_approves_and_sensitive_prompts() {
        let ws = tempfile::tempdir().unwrap();
        let gate = WriteApprovalGate::pinned(ws.path().to_path_buf());
        let tool = write_tool();

        let mut ok_call = ToolCall {
            id: "1".into(),
            name: "create_file".into(),
            arguments: r#"{"file_path":"src/new.rs","content":"fn main() {}"}"#.into(),
        };
        let out = gate.before(&mut ok_call, &tool, &silent_rt()).await;
        assert!(
            matches!(out, BeforeOutcome::Allow { .. }),
            "in-workspace create_file must auto-approve, got {out:?}"
        );

        let mut env_call = ToolCall {
            id: "2".into(),
            name: "create_file".into(),
            arguments: r#"{"path":".env","content":"SECRET=1"}"#.into(),
        };
        let out_env = gate.before(&mut env_call, &tool, &silent_rt()).await;
        assert!(
            out_env.is_deny(),
            "sensitive create_file must prompt (fail closed), got {out_env:?}"
        );
        assert!(out_env.deny_reason().unwrap().contains("sensitive"));
    }

    #[tokio::test]
    async fn search_replace_in_workspace_auto_approves() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(ws.path().join("src")).unwrap();
        let gate = WriteApprovalGate::pinned(ws.path().to_path_buf());
        let tool = edit_tool();

        let mut in_ws = ToolCall {
            id: "1".into(),
            name: "search_replace".into(),
            arguments: r#"{"path":"src","pattern":"old","replacement":"new"}"#.into(),
        };
        let out = gate.before(&mut in_ws, &tool, &silent_rt()).await;
        assert!(
            matches!(out, BeforeOutcome::Allow { .. }),
            "in-workspace search_replace must auto-approve, got {out:?}"
        );

        let mut default_root = ToolCall {
            id: "2".into(),
            name: "global_search_replace".into(),
            arguments: r#"{"pattern":"old","replacement":"new"}"#.into(),
        };
        let out_default = gate.before(&mut default_root, &tool, &silent_rt()).await;
        assert!(
            matches!(out_default, BeforeOutcome::Allow { .. }),
            "global_search_replace defaulting to '.' in workspace must auto-approve, got {out_default:?}"
        );

        let outside = std::path::PathBuf::from("/jeikcode-test-outside-write/sub");
        let mut out_ws = ToolCall {
            id: "3".into(),
            name: "search_replace".into(),
            arguments: format!(
                r#"{{"path":{:?},"pattern":"old","replacement":"new"}}"#,
                outside.to_str().unwrap()
            ),
        };
        let out_outside = gate.before(&mut out_ws, &tool, &silent_rt()).await;
        assert!(
            out_outside.is_deny(),
            "out-of-workspace search_replace must prompt (fail closed), got {out_outside:?}"
        );
    }
}
