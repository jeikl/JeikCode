//! `edit` — replace an exact, UNIQUE text fragment in a file (or all of them
//! with `replace_all`). Mutates the filesystem ⇒ always `Risky`.
//!
//! Public schema matches mainstream agent editors: `old_string` / `new_string`,
//! optional same-file `edits` array, optional `replace_all`. Line numbers are
//! hints. Weak-model quirks (stringified arrays, stale line numbers, CRLF /
//! indent / blank-line drift) are repaired internally and are not advertised.
//!
//! # Match pipeline (heal vs diagnose)
//!
//! 1. **Exact** byte/EOL match (O(file + needle)).
//! 2. **Heal** cascade (shared [`NormalizedFile`]: trim / token / comment / block-anchor /
//!    boundary). Sliding windows compare precomputed slices — never allocate a window
//!    `Vec` per line, never run character Levenshtein on a whole hunk.
//! 3. **Diagnose** (user-facing miss only, once): cross-file exact-match hint against
//!    recent files, then read-only mismatch-centered ≤5-line real-code hint with carets.

pub(crate) use super::coerce_eol;
use super::{err, ok, resolve_path};
use crate::tool_feedback::{format_path_not_found, parse_tool_args};
use async_trait::async_trait;
use jeikcode_kernel::tool::{RiskLevel, Tool, ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex as StdMutex, Weak};
use std::time::Duration;
use tokio::sync::OwnedMutexGuard;

pub struct EditFileTool;

#[derive(Deserialize)]
struct Args {
    #[serde(
        alias = "file_path",
        alias = "target_file",
        alias = "filePath",
        alias = "filename"
    )]
    path: String,
    #[serde(
        default,
        alias = "old_str",
        alias = "oldText",
        alias = "search",
        deserialize_with = "deserialize_lenient_string"
    )]
    old_string: String,
    #[serde(
        default,
        alias = "new_str",
        alias = "newText",
        alias = "replace",
        deserialize_with = "deserialize_lenient_string"
    )]
    new_string: String,
    #[serde(default)]
    replace_all: bool,
    #[serde(default, deserialize_with = "deserialize_edits")]
    edits: Vec<EditHunk>,
}

#[derive(Deserialize, Clone, Default)]
pub(crate) struct EditHunk {
    #[serde(default, alias = "old_str", alias = "oldText", alias = "search")]
    pub(crate) old_string: String,
    #[serde(default, alias = "new_str", alias = "newText", alias = "replace")]
    pub(crate) new_string: String,
    #[serde(default)]
    pub(crate) replace_all: bool,
    /// 1-based match index when `old_string` is not unique. 0 means unset.
    #[serde(default)]
    pub(crate) occurrence: u32,
    /// 1-based index from the user's original input order.
    #[serde(skip)]
    pub(crate) original_index: usize,
}

#[async_trait]
impl Tool for EditFileTool {
    fn name(&self) -> &str {
        "edit"
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["edit_file"]
    }
    fn description(&self) -> &str {
        "Modify file content via exact string replacement.\n\
         Copy old_string directly from the latest read output.\n\
         Keep each snippet short and unique.\n\
         Merge nearby changes into one hunk."
    }
    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Path of the file to edit (relative or absolute)." },
                "edits": {
                    "type": "array",
                    "description": "JSON array of replacement edits to apply in sequence.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "old_string": { "type": "string", "description": "Exact text to find and replace." },
                            "new_string": { "type": "string", "description": "Replacement text." },
                            "replace_all": { "type": "boolean", "description": "Replace all occurrences (default false)." },
                            "occurrence": { "type": "integer", "minimum": 1, "description": "1-based match index when old_string appears multiple times (ignored when replace_all is true)." }
                        },
                        "required": ["old_string", "new_string"]
                    }
                },
                "priority": super::priority_schema_property(),
                "require_prior_success": super::require_prior_success_schema_property()
            },
            "required": ["path", "edits"]
        })
    }
    fn execution_priority(&self, args: &str) -> i32 {
        super::parse_execution_priority(args)
    }
    fn require_prior_success(&self, args: &str) -> bool {
        super::parse_require_prior_success(args)
    }
    fn risk(&self, _args: &str) -> RiskLevel {
        RiskLevel::Risky // mutates an existing file
    }
    fn always_grant_scope(&self, _args: &str) -> String {
        // Tool-wide: "总是 / Always" approves every edit this session (v1 parity),
        // not just this one exact file/old/new triple. NOTE: this is only the
        // fallback for the generic ApprovalMiddleware; the coding assembly
        // registers WriteApprovalGate FIRST (assemble.rs), which scopes
        // out-of-workspace edits per canonical directory and always re-prompts
        // for sensitive targets.
        String::new()
    }
    fn coalesce_group_key(&self, _args: &str) -> Option<String> {
        // edit 在 agent.rs 写屏障与 acquire_edit_lock 下已按发射顺序串行落盘；
        // 停用跨调用静默合流，避免单条 hunk 失败连坐同批其他独立调用。
        None
    }
    fn merge_coalesced_args(&self, _args_list: &[&str]) -> Option<String> {
        None
    }
    async fn execute(&self, args: &str, ctx: &ToolContext) -> ToolResult {
        // 调用方是否真的传了非空 `edits[]`（而非便捷形）。必须在归一化前判定：
        // 归一化会把顶层 old/new 对合成进 edits[]，之后无法再区分两者。
        let caller_passed_edits = serde_json::from_str::<serde_json::Value>(args)
            .ok()
            .and_then(|value| value.get("edits").cloned())
            .is_some_and(|edits| edits.as_array().is_some_and(|list| !list.is_empty()));
        // 定位式报错要在**原始 args** 上做：`deserialize_edits` 会把“只有 new_string”的
        // hunk 静默丢掉，解析后就无法再点名是哪一条缺字段了。
        let raw_edits_missing_old_string = serde_json::from_str::<serde_json::Value>(args)
            .ok()
            .and_then(|value| value.get("edits").cloned())
            .and_then(|edits| edits.as_array().cloned())
            .and_then(|list| {
                let missing: Vec<usize> = list
                    .iter()
                    .enumerate()
                    .filter(|(_, hunk)| {
                        hunk.is_object()
                            && ["old_string", "old_str", "oldText", "search"]
                                .iter()
                                .all(|key| {
                                    hunk.get(key)
                                        .and_then(|value| value.as_str())
                                        .map(str::trim)
                                        .unwrap_or("")
                                        .is_empty()
                                })
                    })
                    .map(|(index, _)| index)
                    .collect();
                (!missing.is_empty()).then_some((missing, list.len()))
            });
        // 混合情形（部分 hunk 缺 `old_string`）→ 在入参校验之前就点名第几条，
        // 否则会被笼统的 "each hunk needs old_string and new_string" 抢先拒掉。
        // 全缺则保留既有笼统提示（不改变旧行为）。
        if let Some((missing, total)) = raw_edits_missing_old_string.clone() {
            if missing.len() < total {
                return err(format!(
                    "edit: edits[{}] is missing `old_string` (the exact text to find). \
                     Provide it or drop that hunk — the file was NOT modified.",
                    missing[0]
                ));
            }
        }
        let args = crate::tools::repair::normalize_edit_file_args(args);
        let a: Args = match parse_tool_args(
            "edit",
            &args,
            r#"{"path":"<path>","edits":[{"old_string":"<exact>","new_string":"<replacement>"}]}"#,
        )
        .or_else(|_| {
            parse_tool_args(
                "edit_file",
                &args,
                r#"{"path":"<path>","edits":[{"old_string":"<exact>","new_string":"<replacement>"}]}"#,
            )
        }) {
            Ok(a) => a,
            Err(e) => return e.into_tool_result(),
        };
        // 顶层 `replace_all` 只属于“便捷形”（无 edits[]，顶层 old/new 对）。
        // 一旦调用方用了 `edits[]`，顶层开关会静默失效（仅 hunk 级生效），
        // 造成“我以为全局全替换、实际只替换第一处”——宁可响亮报错也不静默降级。
        if caller_passed_edits && a.replace_all {
            return err(
                "edit: `replace_all` is per-hunk — move it inside `edits[]` \
                 (e.g. edits:[{\"old_string\":…,\"new_string\":…,\"replace_all\":true}]). \
                 The top-level `replace_all` only applies to the single-hunk convenience form \
                 (old_string/new_string without `edits`). The file was NOT modified."
                    .to_string(),
            );
        }
        // 混合情形（部分 hunk 缺 `old_string`）已在入参校验前拦截；这里只保留全缺时的笼统提示。
        if let Some((missing, total)) = raw_edits_missing_old_string {
            if missing.len() == total && total > 1 {
                return err(format!(
                    "edit: edits[{}] is missing `old_string` (the exact text to find). \
                     Provide it or drop that hunk — the file was NOT modified.",
                    missing[0]
                ));
            }
        }
        let hunks: Vec<EditHunk> = if !a.edits.is_empty() {
            a.edits
        } else if !a.old_string.is_empty() || !a.new_string.is_empty() {
            vec![EditHunk {
                old_string: a.old_string,
                new_string: a.new_string,
                replace_all: a.replace_all,
                occurrence: 0,
                original_index: 1,
            }]
        } else {
            Vec::new()
        };
        if hunks.is_empty()
            || hunks
                .iter()
                .all(|h| h.old_string.is_empty() && h.new_string.is_empty())
        {
            return err(
                "edit: provide a non-empty `edits` array with `old_string` and `new_string`."
                    .to_string(),
            );
        }
        // 定位式报错：直接点名第几条 hunk 缺哪个字段（`edits[N]`），让模型一次重试命中，
        // 而不是回看整段 payload 猜是哪一条（否则只能拿到 "not found" 这类误导性错误）。
        // 到此处已排除“全部 hunk 都空”的情形。
        for (index, hunk) in hunks.iter().enumerate() {
            if hunk.old_string.is_empty() {
                return err(format!(
                    "edit: edits[{index}] is missing `old_string` (the exact text to find). \
                     Provide it or drop that hunk — the file was NOT modified."
                ));
            }
        }
        let path = resolve_path(&a.path, &ctx.working_dir);
        // Snapshot + decode ONCE. The same snapshot is used for matching, for the
        // no-op check, and for the pre-write fingerprint comparison.
        let snapshot = match read_edit_snapshot(&path, &a.path, &ctx.working_dir).await {
            Ok(snapshot) => snapshot,
            Err(e) => return err(e),
        };

        // CPU-bound heal / diagnose / 3-way rebase MUST NOT run on the async worker:
        // the old Levenshtein diagnostic pinned the runtime for minutes, so Esc/Ctrl-C
        // (ctx.cancel) could not be polled — a user-visible deadlock. spawn_blocking
        // plus cooperative cancel checks keep the event loop live. The timeout is a
        // last-resort guard: a timed-out task never writes (writes happen below).
        let cancel = ctx.cancel.clone();
        let path_cpu = path.clone();
        let workspace_root = ctx.working_dir.clone();
        let text_for_cpu = snapshot.text.clone();
        let hunks_for_retry = hunks.clone();
        let applied = match tokio::time::timeout(
            Duration::from_secs(30),
            tokio::task::spawn_blocking(move || {
                apply_hunks_cpu(&path_cpu, text_for_cpu, hunks, &cancel, &workspace_root)
            }),
        )
        .await
        {
            Ok(Ok(Ok(v))) => v,
            Ok(Ok(Err(e))) => return err(e),
            Ok(Err(e)) => return err(format!("edit: apply task failed: {e}")),
            Err(_) => {
                return err(
                    "edit: timed out while applying hunks; the file was NOT modified.".to_string(),
                )
            }
        };
        if applied.total == 0 && applied.buf == snapshot.text {
            let skip_note = if applied.skipped.is_empty() {
                String::new()
            } else {
                format!(" skipped hunks: {}.", applied.skipped.join(", "))
            };
            return ok(format!(
                "edit: no replacements applied; the file was not modified.{skip_note}"
            ));
        }

        // Serialize the read-modify-write window. Re-read AFTER acquiring the lock:
        // another session/process may have changed the file while we were healing.
        let lock_key = crate::pathnorm::path_case_key(&snapshot.canonical);
        let _lock = match acquire_edit_lock(&lock_key, &ctx.cancel).await {
            Ok(lock) => lock,
            Err(e) => return err(e),
        };
        let fresh = match read_edit_snapshot(&path, &a.path, &ctx.working_dir).await {
            Ok(snapshot) => snapshot,
            Err(e) => return err(e),
        };
        // A concurrent rename/symlink retarget changes the file the lock protects.
        // Fail closed instead of writing to an unguarded new target.
        if crate::pathnorm::path_case_key(&fresh.canonical)
            != crate::pathnorm::path_case_key(&snapshot.canonical)
        {
            return err(
                "edit: the target file changed identity while editing; retry the edit. \
                 The file was NOT modified."
                    .to_string(),
            );
        }
        let (final_applied, write_stat, write_encoding, diff_base) = if fresh.bytes
            == snapshot.bytes
        {
            (
                applied,
                fresh.stat.clone(),
                fresh.encoding,
                snapshot.text.clone(),
            )
        } else {
            // The file changed after our snapshot. Re-apply the same hunks to the
            // fresh content instead of overwriting the other writer.
            let cancel = ctx.cancel.clone();
            let path_cpu = path.clone();
            let workspace_root = ctx.working_dir.clone();
            let text_for_cpu = fresh.text.clone();
            let retry = match tokio::time::timeout(
                    Duration::from_secs(30),
                    tokio::task::spawn_blocking(move || {
                        apply_hunks_cpu(
                            &path_cpu,
                            text_for_cpu,
                            hunks_for_retry,
                            &cancel,
                            &workspace_root,
                        )
                    }),
                )
                .await
                {
                    Ok(Ok(Ok(v))) => v,
                    Ok(Ok(Err(e))) => return err(e),
                    Ok(Err(e)) => return err(format!("edit: apply task failed: {e}")),
                    Err(_) => {
                        return err(
                            "edit: timed out while re-applying hunks after a concurrent change; the file was NOT modified."
                                .to_string(),
                        )
                    }
                };
            if retry.failed_hunks.is_empty() && retry.total == 0 && retry.buf == fresh.text {
                let skip_note = if retry.skipped.is_empty() {
                    String::new()
                } else {
                    format!(" skipped hunks: {}.", retry.skipped.join(", "))
                };
                return ok(format!(
                        "edit: the file changed concurrently; after re-reading, no replacements were needed. The file was NOT modified.{skip_note}"
                    ));
            }
            (
                retry,
                fresh.stat.clone(),
                fresh.encoding,
                fresh.text.clone(),
            )
        };

        let bytes = match crate::tools::encoding::encode(&final_applied.buf, write_encoding) {
            Some(bytes) => bytes,
            None => {
                return err(format!(
                    "edit: cannot re-encode the edit to {}'s original encoding; the file was \
                     NOT modified. Convert it to UTF-8 first.",
                    crate::pathnorm::to_display(&path)
                ))
            }
        };
        // Write to the CANONICAL target: renaming over a symlink path would replace
        // the link itself instead of the file the user asked to edit.
        let write_path = fresh.canonical.clone();
        let path_atomic = write_path.clone();
        let stat_atomic = write_stat.clone();
        let bytes_atomic = bytes.clone();
        match tokio::task::spawn_blocking(move || {
            atomic_replace(&path_atomic, &bytes_atomic, &stat_atomic)
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return err(e),
            Err(e) => return err(format!("edit: write task failed: {e}")),
        }
        // The write critical section is over. Release the per-file lock BEFORE
        // history/diff work so a slow copy cannot stall other sessions.
        drop(_lock);

        // Record the newly edited version under the same size policy.
        let plan = crate::tools::edit_history::plan_for(&path, final_applied.buf.len());
        crate::tools::edit_history::record_version(&path, &final_applied.buf, plan);
        crate::tools::write_state::record_edit(&path);
        #[cfg(feature = "codeintel")]
        crate::codeintel::notify_code_index_file_changed(&path, Some(&final_applied.buf));
        let diff = build_compact_diff(&diff_base, &final_applied.buf, Some(&path));
        let kind_note = if final_applied.kinds.len() == 1 {
            if final_applied.kinds[0] == "exact" {
                String::new()
            } else {
                format!(" ({})", final_applied.kinds[0])
            }
        } else {
            format!(
                " ({} hunks: {})",
                final_applied.kinds.len(),
                final_applied.kinds.join(", ")
            )
        };

        let mut out = String::new();
        if !final_applied.failed_hunks.is_empty() {
            let failed_indices: Vec<usize> = final_applied
                .failed_hunks
                .iter()
                .map(|f| f.json_index)
                .collect();
            out.push_str(&format!(
                "Partially applied: {}/{} hunks succeeded. The file WAS modified.\n",
                final_applied.applied_indices.len(),
                final_applied.total_hunks,
            ));
            out.push_str(&format!(
                "Applied: {}\n",
                format_edit_index_list(&final_applied.applied_indices)
            ));
            out.push_str(&format!(
                "Failed: {}\n",
                format_edit_index_list(&failed_indices)
            ));
            if !final_applied.excluded_indices.is_empty() {
                out.push_str(&format!(
                    "Excluded (overlaps/depends on failed): {}\n",
                    format_edit_index_list(&final_applied.excluded_indices)
                ));
            }
            if !final_applied.skipped.is_empty() {
                out.push_str("skipped hunks: ");
                out.push_str(&final_applied.skipped.join(", "));
                out.push('\n');
            }
            if !final_applied.auto_healed_old_strings.is_empty() {
                let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
                let latest_str = final_applied.auto_healed_old_strings.join("\n---\n");
                out.push_str(&format!(
                    "\n⚠️ **[Auto-heal Note]**: A conflict in old_string was safely resolved and applied. If future edits touch this section, use the latest content below:\n```{ext}\n{latest_str}\n```\n"
                ));
            }
            for (fail_num, failed) in final_applied.failed_hunks.iter().enumerate() {
                out.push_str(&format!(
                    "\n[Failure {}] edits[{}]:\n{}\n",
                    fail_num + 1,
                    failed.json_index,
                    failed.diagnostic.trim()
                ));
            }
            if !diff.is_empty() {
                out.push('\n');
                out.push_str(&diff);
            }
            return err(out);
        }

        if !final_applied.auto_healed_old_strings.is_empty() {
            let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
            let latest_str = final_applied.auto_healed_old_strings.join("\n---\n");
            out.push_str(&format!(
                "⚠️ **[Auto-heal Note]**: A conflict in old_string was safely resolved and applied. If future edits touch this section, use the latest content below:\n```{ext}\n{latest_str}\n```\n\nEdit applied successfully!\n\n"
            ));
        }

        if !final_applied.skipped.is_empty() {
            out.push_str("skipped hunks: ");
            out.push_str(&final_applied.skipped.join(", "));
            out.push('\n');
        }
        out.push_str(&format!(
            "The file {} has been updated successfully ({} replacement{}{kind_note}). Edited successfully.",
            crate::pathnorm::to_display(&path),
            final_applied.total,
            if final_applied.total == 1 { "" } else { "s" },
        ));
        if !diff.is_empty() {
            out.push('\n');
            out.push_str(&diff);
        }
        return ok(out);
    }
}

struct FailedHunkReport {
    json_index: usize,
    diagnostic: String,
}

struct HunkApplyResult {
    buf: String,
    total: usize,
    kinds: Vec<&'static str>,
    auto_healed_old_strings: Vec<String>,
    skipped: Vec<String>,
    applied_indices: Vec<usize>,
    failed_hunks: Vec<FailedHunkReport>,
    excluded_indices: Vec<usize>,
    total_hunks: usize,
}

/// Format sorted 0-based `edits` indices without repeating the `edits[` prefix.
/// Collapses contiguous runs of length ≥3 when more than 12 indices are listed.
fn format_edit_index_list(indices: &[usize]) -> String {
    let mut sorted = indices.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    if sorted.is_empty() {
        return "edits[]".to_string();
    }
    if sorted.len() <= 12 {
        let joined = sorted
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        return format!("edits[{joined}]");
    }
    let mut parts = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let start = sorted[i];
        let mut end = start;
        while i + 1 < sorted.len() && sorted[i + 1] == end + 1 {
            i += 1;
            end = sorted[i];
        }
        let len = end - start + 1;
        if len >= 3 {
            parts.push(format!("{start}-{end}"));
        } else if len == 2 {
            parts.push(start.to_string());
            parts.push(end.to_string());
        } else {
            parts.push(start.to_string());
        }
        i += 1;
    }
    format!("edits[{}]", parts.join(", "))
}

fn compute_line_starts(content: &str) -> Vec<usize> {
    let mut line_starts = Vec::new();
    let mut byte_cursor = 0usize;
    for seg in content.split('\n') {
        line_starts.push(byte_cursor);
        byte_cursor += seg.len() + 1;
    }
    line_starts
}

/// Locate all 0-based half-open line spans `[start, end)` for literal substring
/// occurrences of `needle` in `content`.
fn find_literal_match_spans(
    content: &str,
    line_starts: &[usize],
    line_count: usize,
    needle: &str,
) -> Vec<(usize, usize)> {
    if needle.is_empty() || line_count == 0 {
        return Vec::new();
    }
    let byte_to_line = |byte_pos: usize| -> usize {
        match line_starts.binary_search(&byte_pos) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
    };
    let mut spans = Vec::new();
    let mut from = 0usize;
    while let Some(rel) = content[from..].find(needle) {
        let start_b = from + rel;
        let end_b = start_b + needle.len();
        let start_line = byte_to_line(start_b).min(line_count - 1);
        let last_b = end_b.saturating_sub(1).max(start_b);
        let end_line = (byte_to_line(last_b) + 1).min(line_count);
        spans.push((start_line, end_line.max(start_line + 1)));
        from = start_b + needle.len().max(1);
    }
    spans
}

/// Probe all 0-based half-open line spans touched by `hunk` strictly in original
/// `content` coordinates, covering every matcher tier used by `apply_text_hunk`
/// (exact / EOL-coerced, stripped arrow prefix, line-trimmed fuzzy, token-normalized,
/// comment-style, block-anchor, and trimmed-boundary).
fn probe_hunk_original_spans(
    content: &str,
    orig_norm: &NormalizedFile<'_>,
    line_starts: &[usize],
    hunk: &EditHunk,
) -> Vec<(usize, usize)> {
    let line_count = orig_norm.lines.len();
    if hunk.old_string.is_empty() || line_count == 0 {
        return Vec::new();
    }
    let mut literal = find_literal_match_spans(content, line_starts, line_count, &hunk.old_string);
    if literal.is_empty() {
        let file_eol = if orig_norm.has_crlf { "\r\n" } else { "\n" };
        let coerced = coerce_eol(&hunk.old_string, file_eol);
        if coerced != hunk.old_string {
            literal = find_literal_match_spans(content, line_starts, line_count, &coerced);
        }
    }
    if !literal.is_empty() {
        if !hunk.replace_all && hunk.occurrence >= 1 {
            let idx = hunk.occurrence as usize - 1;
            if let Some(&span) = literal.get(idx) {
                return vec![span];
            }
        }
        return literal;
    }

    if let Some(clean_old) = strip_line_prefix_hints(&hunk.old_string) {
        let mut clean_hunk = hunk.clone();
        clean_hunk.old_string = clean_old;
        clean_hunk.new_string =
            strip_line_prefix_hints(&hunk.new_string).unwrap_or_else(|| hunk.new_string.clone());
        let nested = probe_hunk_original_spans(content, orig_norm, line_starts, &clean_hunk);
        if !nested.is_empty() {
            return nested;
        }
    }

    let fuzzy = find_fuzzy_spans(orig_norm, &hunk.old_string);
    if !fuzzy.is_empty() {
        return fuzzy;
    }
    let token = find_token_normalized_spans(orig_norm, &hunk.old_string);
    if !token.is_empty() {
        return token;
    }
    let comment = find_comment_style_spans(orig_norm, &hunk.old_string);
    if !comment.is_empty() {
        return comment;
    }
    let anchor = find_block_anchor_spans(orig_norm, &hunk.old_string);
    if !anchor.is_empty() {
        return anchor;
    }
    find_trimmed_boundary_spans(orig_norm, &hunk.old_string, &hunk.new_string)
}

fn spans_overlap(a: (usize, usize), b: (usize, usize)) -> bool {
    a.0 < b.1 && b.0 < a.1
}

/// Sync heal / diagnose / rebase. Runs on `spawn_blocking` so it cannot pin the
/// async worker. Polls `cancel` between hunks and between history snapshots.
///
/// Two-phase execution for partial success:
/// 1. Trial-apply all hunks (after disambiguation + topological sort) to classify
///    matched vs failed hunks and detect overlap conflicts.
/// 2. If some matched and some failed, conservatively exclude any hunk that
///    overlaps or depends on a failed hunk, then cleanly replay only the kept
///    subset from the original `content` with original caller `occurrence` values.
fn apply_hunks_cpu(
    path: &std::path::Path,
    content: String,
    hunks: Vec<EditHunk>,
    cancel: &tokio_util::sync::CancellationToken,
    workspace_root: &std::path::Path,
) -> Result<HunkApplyResult, String> {
    if cancel.is_cancelled() {
        return Err("edit: cancelled.".into());
    }
    let history_plan = crate::tools::edit_history::plan_for(path, content.len());
    crate::tools::edit_history::record_version(path, &content, history_plan);

    let mut raw_hunks = hunks;
    for (idx, h) in raw_hunks.iter_mut().enumerate() {
        if h.original_index == 0 {
            h.original_index = idx + 1;
        }
    }
    let total_hunks = raw_hunks.len();

    let mut working = raw_hunks.clone();
    // 强化 3：在多 hunk 情形下，利用已有明确锚定点的行号区间对多匹配的 hunk 做拓扑消歧
    disambiguate_hunks_topologically(&content, &mut working, cancel);
    if working.len() > 1 {
        working = sort_hunks_topologically(&content, &working, cancel);
    }
    if cancel.is_cancelled() {
        return Err("edit: cancelled.".into());
    }

    let mut test_buf = content.clone();
    let mut preflight_total = 0usize;
    let mut preflight_kinds: Vec<&'static str> = Vec::new();
    let mut preflight_healed: Vec<String> = Vec::new();
    let mut skipped_json_indices: std::collections::HashSet<usize> =
        std::collections::HashSet::new();
    let mut applied_json_indices: Vec<usize> = Vec::new();
    let mut failed_hunks: Vec<FailedHunkReport> = Vec::new();

    let line_starts = compute_line_starts(&content);

    #[derive(Debug, Clone)]
    struct AppliedHunkInfo {
        original_index: usize,
        json_index: usize,
        new_string: String,
    }
    let mut applied_records: Vec<AppliedHunkInfo> = Vec::new();
    let mut working_occurrences: HashMap<usize, u32> = HashMap::new();

    for (i, h) in working.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err("edit: cancelled.".into());
        }
        let orig_idx = if h.original_index > 0 {
            h.original_index
        } else {
            i + 1
        };
        let json_idx = orig_idx.saturating_sub(1);
        working_occurrences.insert(json_idx, h.occurrence);

        if !h.old_string.is_empty() && h.old_string == h.new_string {
            preflight_kinds.push("skipped-identical");
            skipped_json_indices.insert(json_idx);
            continue;
        }
        match apply_hunk(
            Some(path),
            &test_buf,
            &h.old_string,
            &h.new_string,
            h.replace_all,
            h.occurrence,
            workspace_root,
        ) {
            Ok(matched) => {
                applied_records.push(AppliedHunkInfo {
                    original_index: orig_idx,
                    json_index: json_idx,
                    new_string: h.new_string.clone(),
                });
                applied_json_indices.push(json_idx);
                test_buf = matched.updated;
                preflight_total += matched.replacements;
                preflight_kinds.push(matched.kind);
                if let Some(actual) = matched.actual_matched {
                    preflight_healed.push(actual);
                }
            }
            Err(e) => {
                if cancel.is_cancelled() {
                    return Err("edit: cancelled.".into());
                }
                failed_hunks.push(FailedHunkReport {
                    json_index: json_idx,
                    diagnostic: e,
                });
            }
        }
    }

    let mut sorted_skipped: Vec<usize> = skipped_json_indices.iter().copied().collect();
    sorted_skipped.sort_unstable();
    let preflight_skipped: Vec<String> = sorted_skipped
        .into_iter()
        .map(|idx| format!("edits[{idx}] (identical old/new)"))
        .collect();

    if failed_hunks.is_empty() {
        applied_json_indices.sort_unstable();
        return Ok(HunkApplyResult {
            buf: test_buf,
            total: preflight_total,
            kinds: preflight_kinds,
            auto_healed_old_strings: preflight_healed,
            skipped: preflight_skipped,
            applied_indices: applied_json_indices,
            failed_hunks: Vec::new(),
            excluded_indices: Vec::new(),
            total_hunks,
        });
    }

    // Build conservative original-file spans across ALL matcher tiers before
    // cascade conflict detection and Phase 2 exclusion propagation.
    let failed_set: std::collections::HashSet<usize> =
        failed_hunks.iter().map(|f| f.json_index).collect();
    let orig_norm = NormalizedFile::new(&content);
    let mut orig_spans: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
    let mut unlocated_succeeded: std::collections::HashSet<usize> =
        std::collections::HashSet::new();
    for h in &raw_hunks {
        let json_idx = h.original_index.saturating_sub(1);
        if skipped_json_indices.contains(&json_idx) {
            continue;
        }
        let mut probe = h.clone();
        if !failed_set.contains(&json_idx) {
            if let Some(&occ) = working_occurrences.get(&json_idx) {
                probe.occurrence = occ;
            }
        }
        let mut spans = probe_hunk_original_spans(&content, &orig_norm, &line_starts, &probe);
        if spans.is_empty() {
            if failed_set.contains(&json_idx) {
                if let Some(diag) = locate_mismatch_diagnostic(&orig_norm, &h.old_string) {
                    spans.push(diag.line_span);
                }
            } else {
                // Never commit a succeeded hunk whose original-file span could not
                // be verified (it cannot safely participate in overlap checks).
                unlocated_succeeded.insert(json_idx);
            }
        }
        orig_spans.insert(json_idx, spans);
    }

    // 级联冲突识别：使用原始文件坐标系下统一探测出的区间，覆盖精确与所有模糊/愈合层。
    let mut cascade_causes: std::collections::HashSet<usize> = std::collections::HashSet::new();
    for failed in failed_hunks.iter_mut() {
        let victim_orig_idx = failed.json_index + 1;
        let Some(victim_hunk) = raw_hunks
            .iter()
            .find(|h| h.original_index.saturating_sub(1) == failed.json_index)
        else {
            continue;
        };
        let Some(v_spans) = orig_spans.get(&failed.json_index) else {
            continue;
        };
        if v_spans.is_empty() {
            continue;
        }
        let hit = applied_records.iter().find_map(|app| {
            let a_spans = orig_spans.get(&app.json_index)?;
            for &a in a_spans {
                for &b in v_spans {
                    if spans_overlap(a, b) {
                        return Some((app, a, b));
                    }
                }
            }
            None
        });
        if let Some((cause, a, b)) = hit {
            let inter_start = a.0.max(b.0) + 1;
            let inter_end = a.1.min(b.1);
            cascade_causes.insert(cause.json_index);
            failed.diagnostic = format_cascade_conflict_diagnostic(
                cause.original_index,
                victim_orig_idx,
                (a.0 + 1, a.1),
                (b.0 + 1, b.1),
                (inter_start, inter_end),
                &cause.new_string,
                &victim_hunk.old_string,
                &test_buf,
                Some(path),
                workspace_root,
            );
        }
    }

    failed_hunks.sort_by_key(|f| f.json_index);

    if applied_json_indices.is_empty() {
        if total_hunks == 1 {
            return Err(format!(
                "edit: failed. The file was NOT modified. {}",
                failed_hunks[0].diagnostic
            ));
        }
        let failed_ids: Vec<usize> = failed_hunks.iter().map(|f| f.json_index).collect();
        let mut report = format!(
            "All hunks failed. The file was NOT modified.\nFailed: {}\n",
            format_edit_index_list(&failed_ids)
        );
        if !preflight_skipped.is_empty() {
            report.push_str(&format!(
                "skipped hunks: {}\n",
                preflight_skipped.join(", ")
            ));
        }
        for (fail_num, failed) in failed_hunks.iter().enumerate() {
            report.push_str(&format!(
                "\n[Failure {}] edits[{}]:\n{}\n",
                fail_num + 1,
                failed.json_index,
                failed.diagnostic.trim()
            ));
        }
        return Err(report);
    }

    // Phase 2: propagate exclusions to a fixed point, then cleanly replay only
    // the surviving subset from the original file content.
    let mut blocked: std::collections::HashSet<usize> = failed_set.clone();
    blocked.extend(cascade_causes.iter().copied());
    blocked.extend(unlocated_succeeded.iter().copied());
    loop {
        let mut added = false;
        let blocked_snapshot: Vec<usize> = blocked.iter().copied().collect();
        for h in &raw_hunks {
            let v = h.original_index.saturating_sub(1);
            if blocked.contains(&v) || skipped_json_indices.contains(&v) {
                continue;
            }
            let Some(v_spans) = orig_spans.get(&v) else {
                continue;
            };
            let overlaps_blocked = blocked_snapshot.iter().any(|u| {
                orig_spans.get(u).is_some_and(|u_spans| {
                    u_spans
                        .iter()
                        .any(|&a| v_spans.iter().any(|&b| spans_overlap(a, b)))
                })
            });
            if overlaps_blocked {
                blocked.insert(v);
                added = true;
            }
        }
        if !added {
            break;
        }
    }

    let replay_result = loop {
        if cancel.is_cancelled() {
            return Err("edit: cancelled.".into());
        }
        let mut kept: Vec<EditHunk> = raw_hunks
            .iter()
            .filter(|h| {
                let json_idx = h.original_index.saturating_sub(1);
                !blocked.contains(&json_idx) && !skipped_json_indices.contains(&json_idx)
            })
            .cloned()
            .collect();
        if kept.is_empty() {
            break None;
        }
        disambiguate_hunks_topologically(&content, &mut kept, cancel);
        if kept.len() > 1 {
            kept = sort_hunks_topologically(&content, &kept, cancel);
        }

        let mut clean_buf = content.clone();
        let mut clean_total = 0usize;
        let mut clean_kinds: Vec<&'static str> = Vec::new();
        let mut clean_healed: Vec<String> = Vec::new();
        let mut clean_applied_indices: Vec<usize> = Vec::new();
        let mut newly_blocked: Vec<usize> = Vec::new();

        for h in &kept {
            if cancel.is_cancelled() {
                return Err("edit: cancelled.".into());
            }
            let json_idx = h.original_index.saturating_sub(1);
            match apply_hunk(
                Some(path),
                &clean_buf,
                &h.old_string,
                &h.new_string,
                h.replace_all,
                h.occurrence,
                workspace_root,
            ) {
                Ok(matched) => {
                    clean_buf = matched.updated;
                    clean_total += matched.replacements;
                    clean_kinds.push(matched.kind);
                    clean_applied_indices.push(json_idx);
                    if let Some(actual) = matched.actual_matched {
                        clean_healed.push(actual);
                    }
                }
                Err(_) => {
                    if cancel.is_cancelled() {
                        return Err("edit: cancelled.".into());
                    }
                    newly_blocked.push(json_idx);
                }
            }
        }

        if !newly_blocked.is_empty() {
            for idx in newly_blocked {
                blocked.insert(idx);
            }
            continue;
        }
        if clean_applied_indices.is_empty() || clean_buf == content {
            break None;
        }
        clean_applied_indices.sort_unstable();
        let mut excluded_indices: Vec<usize> = blocked
            .iter()
            .copied()
            .filter(|idx| !failed_set.contains(idx))
            .collect();
        excluded_indices.sort_unstable();
        break Some(HunkApplyResult {
            buf: clean_buf,
            total: clean_total,
            kinds: clean_kinds,
            auto_healed_old_strings: clean_healed,
            skipped: preflight_skipped.clone(),
            applied_indices: clean_applied_indices,
            failed_hunks: std::mem::take(&mut failed_hunks),
            excluded_indices,
            total_hunks,
        });
    };

    if let Some(res) = replay_result {
        return Ok(res);
    }

    let mut excluded_indices: Vec<usize> = blocked
        .iter()
        .copied()
        .filter(|idx| !failed_set.contains(idx))
        .collect();
    excluded_indices.sort_unstable();
    let failed_ids: Vec<usize> = failed_hunks.iter().map(|f| f.json_index).collect();
    let headline = if excluded_indices.is_empty() {
        "All hunks failed. The file was NOT modified.\n"
    } else {
        "All hunks failed or were excluded due to conflicts. The file was NOT modified.\n"
    };
    let mut report = String::from(headline);
    report.push_str(&format!(
        "Failed: {}\n",
        format_edit_index_list(&failed_ids)
    ));
    if !excluded_indices.is_empty() {
        report.push_str(&format!(
            "Excluded (overlaps/depends on failed): {}\n",
            format_edit_index_list(&excluded_indices)
        ));
    }
    if !preflight_skipped.is_empty() {
        report.push_str(&format!(
            "skipped hunks: {}\n",
            preflight_skipped.join(", ")
        ));
    }
    for (fail_num, failed) in failed_hunks.iter().enumerate() {
        report.push_str(&format!(
            "\n[Failure {}] edits[{}]:\n{}\n",
            fail_num + 1,
            failed.json_index,
            failed.diagnostic.trim()
        ));
    }
    Err(report)
}

fn deserialize_lenient_string<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(d)?;
    match value {
        None | Some(serde_json::Value::Null) => Ok(String::new()),
        Some(serde_json::Value::String(s)) => Ok(s),
        // Sibling hunk objects / numbers must not fail the whole parse after a
        // partial shape-normalize miss; hunks are recovered from `edits`.
        Some(_) => Ok(String::new()),
    }
}

/// Hidden compatibility: the public schema types `edits` as a JSON array, but
/// some providers/models emit a stringified array (`"[{...}]"`). Decode one
/// layer; if that fails, run `repair_json` (raw newlines inside snippets) and
/// try again. A single object is wrapped as a one-element array. Dual types are
/// never advertised in the schema.
fn deserialize_edits<'de, D>(d: D) -> Result<Vec<EditHunk>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(d)?;
    match value {
        None | Some(serde_json::Value::Null) => Ok(Vec::new()),
        Some(v) => {
            crate::tools::repair::validate_complete_edits(&v).map_err(serde::de::Error::custom)?;
            parse_edits_value(v).map_err(serde::de::Error::custom)
        }
    }
}

fn parse_edits_value(value: serde_json::Value) -> Result<Vec<EditHunk>, String> {
    match value {
        serde_json::Value::Array(_) => {
            serde_json::from_value(value).map_err(|e| format!("edits array items: {e}"))
        }
        serde_json::Value::Object(map) => {
            if map.contains_key("old_string")
                || map.contains_key("new_string")
                || map.contains_key("old_str")
                || map.contains_key("search")
            {
                let hunk: EditHunk = serde_json::from_value(serde_json::Value::Object(map))
                    .map_err(|e| format!("edits object: {e}"))?;
                return Ok(vec![hunk]);
            }
            let mut keys: Vec<_> = map.keys().cloned().collect();
            keys.sort();
            let mut hunks = Vec::new();
            for k in keys {
                match parse_edits_value(map[&k].clone()) {
                    Ok(mut got) => hunks.append(&mut got),
                    Err(e) => return Err(e),
                }
            }
            if hunks.is_empty() {
                Err("edits object had no {old_string,new_string} hunks".into())
            } else {
                Ok(hunks)
            }
        }
        serde_json::Value::String(s) => parse_edits_string(&s),
        other => Err(format!(
            "edits must be a JSON array of {{old_string,new_string}} objects (got {other})"
        )),
    }
}

fn unwrap_stringified_json_layers(s: &str) -> String {
    let mut cur = s.trim().to_string();
    for _ in 0..3 {
        let t = cur.trim();
        if t.len() < 2 || !t.starts_with('"') {
            break;
        }
        let Ok(inner) = serde_json::from_str::<String>(t) else {
            break;
        };
        let inner_trim = inner.trim_start();
        if inner == cur
            || !(inner_trim.starts_with('[')
                || inner_trim.starts_with('{')
                || inner_trim.starts_with('"'))
        {
            break;
        }
        cur = inner;
    }
    cur
}

fn parse_edits_string(s: &str) -> Result<Vec<EditHunk>, String> {
    let t = unwrap_stringified_json_layers(s);
    let t = t.trim();
    if t.is_empty() {
        return Ok(Vec::new());
    }
    let parsed = crate::tools::repair::parse_complete_edits_string(t);
    match parsed {
        Ok(v) if v.is_array() || v.is_object() => {
            if let Some(inner) = v.get("edits") {
                return parse_edits_value(inner.clone());
            }
            parse_edits_value(v)
        }
        Ok(_) => Err("stringified edits decoded but was not a JSON array or object".into()),
        Err(e) => Err(format!(
            "edits was a string (expected a JSON array). Could not decode: {e}"
        )),
    }
}

struct HunkMatchOutput {
    updated: String,
    replacements: usize,
    kind: &'static str,
    actual_matched: Option<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    matched_spans: Vec<(usize, usize)>,
}

fn apply_hunk(
    path: Option<&std::path::Path>,
    content: &str,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
    occurrence: u32,
    workspace_root: &std::path::Path,
) -> Result<HunkMatchOutput, String> {
    // User-facing path: heal, then diagnose at most once on the current file.
    apply_hunk_with(
        path,
        content,
        old_string,
        new_string,
        replace_all,
        occurrence,
        true,
        workspace_root,
    )
}

fn apply_hunk_with(
    path: Option<&std::path::Path>,
    content: &str,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
    occurrence: u32,
    diagnose: bool,
    workspace_root: &std::path::Path,
) -> Result<HunkMatchOutput, String> {
    if !old_string.is_empty() {
        return apply_text_hunk(
            path,
            content,
            old_string,
            new_string,
            replace_all,
            occurrence,
            diagnose,
            workspace_root,
        );
    }
    Err("edit: provide a non-empty `old_string` in each edit hunk.".into())
}

/// 强化 3：在多 hunk 批量编辑中，当某 hunk 出现多个完全相同的匹配点且 caller 未指定 occurrence 时，
/// 结合前后其它已有明确锚定点的 hunk 所在行号区间，进行拓扑消歧。
fn disambiguate_hunks_topologically(
    content: &str,
    hunks: &mut [EditHunk],
    cancel: &tokio_util::sync::CancellationToken,
) {
    if hunks.len() <= 1 || cancel.is_cancelled() {
        return;
    }

    let content_lines: Vec<&str> = content.lines().collect();

    // 1. 查找每个 hunk 的所有精确匹配行号范围 (start_line, end_line)
    let mut match_spans: Vec<Vec<(usize, usize)>> = Vec::with_capacity(hunks.len());
    for h in hunks.iter() {
        if h.old_string.is_empty() {
            match_spans.push(Vec::new());
            continue;
        }
        let old_lines: Vec<&str> = h.old_string.lines().collect();
        let n = old_lines.len();
        if n > content_lines.len() {
            match_spans.push(Vec::new());
            continue;
        }
        let mut spans = Vec::new();
        for i in 0..=content_lines.len() - n {
            if content_lines[i..i + n] == old_lines[..] {
                spans.push((i, i + n));
            }
        }
        match_spans.push(spans);
    }

    let n = hunks.len();
    let mut anchor_starts: Vec<Option<usize>> = vec![None; n];
    for i in 0..n {
        if match_spans[i].len() == 1 {
            anchor_starts[i] = Some(match_spans[i][0].0);
        } else if hunks[i].occurrence >= 1 && (hunks[i].occurrence as usize) <= match_spans[i].len()
        {
            anchor_starts[i] = Some(match_spans[i][hunks[i].occurrence as usize - 1].0);
        }
    }

    // 2. 尝试为具有多处匹配且 occurrence == 0 的 hunk 做拓扑定界消歧
    for i in 0..n {
        if cancel.is_cancelled() {
            return;
        }
        if hunks[i].occurrence != 0 || match_spans[i].len() <= 1 {
            continue;
        }

        // 在 caller 原始顺序中，寻找前置最近锚定行，和后置最近锚定行
        let prev_anchor = (0..i).rev().find_map(|k| anchor_starts[k]);
        let next_anchor = ((i + 1)..n).find_map(|k| anchor_starts[k]);

        let candidates_in_window: Vec<usize> = match_spans[i]
            .iter()
            .enumerate()
            .filter(|(_, &(start, _))| {
                if let Some(prev) = prev_anchor {
                    if start < prev {
                        return false;
                    }
                }
                if let Some(next) = next_anchor {
                    if start > next {
                        return false;
                    }
                }
                true
            })
            .map(|(idx, _)| idx + 1)
            .collect();

        // 场景 A: 该拓扑行号区间内，恰好只有 1 个候选匹配项！
        if candidates_in_window.len() == 1 {
            let occ = candidates_in_window[0];
            hunks[i].occurrence = occ as u32;
            anchor_starts[i] = Some(match_spans[i][occ - 1].0);
            continue;
        }

        // 场景 B: 连续相同 old_string 的多 hunk 序列与区间内的多个候选点 1 对 1 单调对齐
        let mut group_indices = vec![i];
        let mut k = i + 1;
        while k < n && hunks[k].old_string == hunks[i].old_string && hunks[k].occurrence == 0 {
            group_indices.push(k);
            k += 1;
        }
        if group_indices.len() > 1 && group_indices.len() == candidates_in_window.len() {
            for (g_idx, &h_idx) in group_indices.iter().enumerate() {
                let occ = candidates_in_window[g_idx];
                hunks[h_idx].occurrence = occ as u32;
                anchor_starts[h_idx] = Some(match_spans[h_idx][occ - 1].0);
            }
        }
    }
}

/// Topologically sorts multiple edit hunks within a file:
/// 1. Finds the read span [read_start, read_end] and write span [write_start, write_end]
///    for each hunk in `content`.
/// 2. If Hunk A's read span overlaps Hunk B's write span (and A doesn't write those lines),
///    Hunk A must execute before Hunk B (WAR: Write-After-Read).
/// 3. For disjoint/independent hunks, orders bottom-up (higher line numbers first)
///    so modifications deeper in the file do not perturb line offsets for earlier hunks.
fn sort_hunks_topologically(
    content: &str,
    hunks: &[EditHunk],
    cancel: &tokio_util::sync::CancellationToken,
) -> Vec<EditHunk> {
    if hunks.len() <= 1 || cancel.is_cancelled() {
        return hunks.to_vec();
    }

    struct HunkSpan {
        read_start: usize,
        read_end: usize,
        write_start: usize,
        write_end: usize,
        located: bool,
    }

    let content_lines: Vec<&str> = content.lines().collect();

    let mut spans = Vec::with_capacity(hunks.len());
    for h in hunks {
        if h.old_string.is_empty() {
            spans.push(HunkSpan {
                read_start: 0,
                read_end: 0,
                write_start: 0,
                write_end: 0,
                located: false,
            });
            continue;
        }

        let loc = locate_hunk_lines(&content_lines, &h.old_string);
        let (read_start, read_end) = match loc {
            Some((s, e)) => (s, e),
            None => {
                spans.push(HunkSpan {
                    read_start: 0,
                    read_end: 0,
                    write_start: 0,
                    write_end: 0,
                    located: false,
                });
                continue;
            }
        };

        // Determine write span within [read_start, read_end]
        let old_lines: Vec<&str> = h.old_string.lines().collect();
        let new_lines: Vec<&str> = h.new_string.lines().collect();
        let mut prefix_len = 0;
        while prefix_len < old_lines.len()
            && prefix_len < new_lines.len()
            && old_lines[prefix_len] == new_lines[prefix_len]
        {
            prefix_len += 1;
        }

        let mut suffix_len = 0;
        while suffix_len < (old_lines.len() - prefix_len)
            && suffix_len < (new_lines.len() - prefix_len)
            && old_lines[old_lines.len() - 1 - suffix_len]
                == new_lines[new_lines.len() - 1 - suffix_len]
        {
            suffix_len += 1;
        }

        let write_start = read_start + prefix_len;
        let write_end = if read_end >= suffix_len {
            read_end - suffix_len
        } else {
            read_start
        };
        let write_end = write_end.max(write_start);

        spans.push(HunkSpan {
            read_start,
            read_end,
            write_start,
            write_end,
            located: true,
        });
    }

    let n = hunks.len();
    let mut adj = vec![Vec::new(); n];
    let mut in_degree = vec![0usize; n];

    for i in 0..n {
        for j in 0..n {
            if i == j {
                continue;
            }
            if !spans[i].located || !spans[j].located {
                continue;
            }

            // WAR condition: Hunk i reads lines that Hunk j writes.
            // If i reads what j writes (and i does not write those lines), i must precede j.
            let i_reads_what_j_writes = spans[i].read_start < spans[j].write_end
                && spans[j].write_start < spans[i].read_end;
            let write_overlap = spans[i].write_start < spans[j].write_end
                && spans[j].write_start < spans[i].write_end;

            if i_reads_what_j_writes && !write_overlap {
                adj[i].push(j);
                in_degree[j] += 1;
            }
        }
    }

    // Topological sort with tie-breaking:
    // When multiple hunks have in_degree == 0, pick the one with HIGHER read_start (bottom-up).
    let mut result_indices = Vec::with_capacity(n);
    let mut available: Vec<usize> = (0..n).filter(|&i| in_degree[i] == 0).collect();

    while !available.is_empty() {
        if cancel.is_cancelled() {
            return hunks.to_vec();
        }
        available.sort_by(|&a, &b| {
            spans[b]
                .read_start
                .cmp(&spans[a].read_start)
                .then_with(|| a.cmp(&b))
        });

        let u = available.remove(0);
        result_indices.push(u);

        for &v in &adj[u] {
            in_degree[v] = in_degree[v].saturating_sub(1);
            if in_degree[v] == 0 {
                available.push(v);
            }
        }
    }

    if result_indices.len() < n {
        for i in 0..n {
            if !result_indices.contains(&i) {
                result_indices.push(i);
            }
        }
    }

    result_indices
        .into_iter()
        .map(|idx| hunks[idx].clone())
        .collect()
}

fn locate_hunk_lines(content_lines: &[&str], old_string: &str) -> Option<(usize, usize)> {
    let old_lines: Vec<&str> = old_string.lines().collect();
    if old_lines.is_empty() {
        return None;
    }
    let n = old_lines.len();
    if n > content_lines.len() {
        return None;
    }

    // 1. Exact lines match (slice compare, no per-window allocation).
    let mut matches = Vec::new();
    for i in 0..=content_lines.len() - n {
        if content_lines[i..i + n] == old_lines[..] {
            matches.push((i, i + n));
            if matches.len() > 1 {
                break;
            }
        }
    }
    if matches.len() == 1 {
        return Some(matches[0]);
    }

    // 2. Line-trimmed match. Precompute once; compare slices.
    let old_trimmed: Vec<&str> = old_lines.iter().map(|l| l.trim()).collect();
    let content_trimmed: Vec<&str> = content_lines.iter().map(|l| l.trim()).collect();
    let mut trimmed_matches = Vec::new();
    for i in 0..=content_trimmed.len() - n {
        if content_trimmed[i..i + n] == old_trimmed[..] {
            trimmed_matches.push((i, i + n));
            if trimmed_matches.len() > 1 {
                return None;
            }
        }
    }
    if trimmed_matches.len() == 1 {
        Some(trimmed_matches[0])
    } else {
        None
    }
}

/// If a model accidentally copies lines from `read` with the `LINE_NUMBER→` prefix,
/// this helper strips that prefix so the target snippet can match cleanly.
fn strip_line_prefix_hints(text: &str) -> Option<String> {
    let mut stripped = String::with_capacity(text.len());
    let mut had_prefix = false;
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            stripped.push('\n');
        }
        let trimmed = line.trim_start();
        if let Some(pos) = trimmed.find('→') {
            let prefix = trimmed[..pos].trim_start();
            if !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit()) {
                stripped.push_str(&trimmed[pos + '→'.len_utf8()..]);
                had_prefix = true;
                continue;
            }
        }
        stripped.push_str(line);
    }
    if had_prefix {
        if text.ends_with('\n') {
            stripped.push('\n');
        }
        Some(stripped)
    } else {
        None
    }
}

fn apply_text_hunk(
    path: Option<&std::path::Path>,
    content: &str,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
    occurrence: u32,
    diagnose: bool,
    workspace_root: &std::path::Path,
) -> Result<HunkMatchOutput, String> {
    if old_string == new_string {
        return Err("old_string and new_string are identical — nothing to change.".into());
    }

    let literal = content.matches(old_string).count();
    let (old_match, new_match, count) = if literal > 0 {
        (old_string.to_string(), new_string.to_string(), literal)
    } else {
        let file_eol = if content.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let old_c = coerce_eol(old_string, file_eol);
        let c = content.matches(&old_c).count();
        (old_c, coerce_eol(new_string, file_eol), c)
    };

    if count == 0 {
        if let Some(clean_old) = strip_line_prefix_hints(old_string) {
            let clean_new =
                strip_line_prefix_hints(new_string).unwrap_or_else(|| new_string.to_string());
            // Nested heal only — never diagnose here. A prefix-stripped miss would
            // otherwise run the closest-match scan twice (inner + outer).
            if let Ok(res) = apply_text_hunk(
                path,
                content,
                &clean_old,
                &clean_new,
                replace_all,
                occurrence,
                false,
                workspace_root,
            ) {
                let actual = res.actual_matched.unwrap_or(clean_old);
                return Ok(HunkMatchOutput {
                    updated: res.updated,
                    replacements: res.replacements,
                    kind: "stripped-arrow prefix match",
                    actual_matched: Some(actual),
                    matched_spans: res.matched_spans,
                });
            }
        }
        // One normalized view shared by every healer. Building this per matcher
        // used to re-tokenize the whole file 5× on every miss (and × history depth
        // on rebase probing).
        let file = NormalizedFile::new(content);
        if let Some((fuzzy_result, fuzzy_count, actual, matched_spans)) =
            try_fuzzy_replace(&file, old_string, new_string, replace_all)
        {
            if fuzzy_result != content {
                return Ok(HunkMatchOutput {
                    updated: fuzzy_result,
                    replacements: fuzzy_count,
                    kind: "line-trimmed whitespace match",
                    actual_matched: Some(actual),
                    matched_spans,
                });
            }
        }
        if let Some((token_result, token_count, actual, matched_spans)) =
            try_token_normalized_replace(&file, old_string, new_string, replace_all)
        {
            if token_result != content {
                return Ok(HunkMatchOutput {
                    updated: token_result,
                    replacements: token_count,
                    kind: "token-normalized match",
                    actual_matched: Some(actual),
                    matched_spans,
                });
            }
        }
        if let Some((comment_result, comment_count, actual, matched_spans)) =
            try_comment_style_replace(&file, old_string, new_string, replace_all)
        {
            if comment_result != content {
                return Ok(HunkMatchOutput {
                    updated: comment_result,
                    replacements: comment_count,
                    kind: "comment-style match",
                    actual_matched: Some(actual),
                    matched_spans,
                });
            }
        }
        if let Some((anchor_result, _, actual, matched_spans)) =
            try_block_anchor_replace(&file, old_string, new_string)
        {
            if anchor_result != content {
                return Ok(HunkMatchOutput {
                    updated: anchor_result,
                    replacements: 1,
                    kind: "anchored block match",
                    actual_matched: Some(actual),
                    matched_spans,
                });
            }
        }
        if let Some((bound_result, _, actual, matched_spans)) =
            try_trimmed_boundary_replace(&file, old_string, new_string)
        {
            if bound_result != content {
                return Ok(HunkMatchOutput {
                    updated: bound_result,
                    replacements: 1,
                    kind: "trimmed boundary match",
                    actual_matched: Some(actual),
                    matched_spans,
                });
            }
        }
        if diagnose {
            let target_display = path
                .map(crate::pathnorm::to_display)
                .unwrap_or_else(|| "target file".to_string());
            let hint = find_closest_match_snippet_with_root(
                path,
                &file,
                content,
                old_string,
                new_string,
                workspace_root,
            );
            return Err(match hint {
                Some(h) if h.starts_with("Warning: old_string was NOT found in") => h,
                Some(h) => format!("Could not find old_string in {target_display}.\n\n{h}"),
                None => format!("Could not find old_string in {target_display}."),
            });
        }
        return Err("old_string not found in file.".into());
    }
    if count > 1 && !replace_all {
        if occurrence >= 1 {
            if occurrence as usize > count {
                return Err(format!(
                    "occurrence {occurrence} is out of range (must be between 1 and {count}).\n{}",
                    format_match_sites(content, &old_match)
                ));
            }
            let line_starts = compute_line_starts(content);
            let line_count = content.lines().count();
            let all_spans = find_literal_match_spans(content, &line_starts, line_count, &old_match);
            let matched_spans = all_spans
                .get(occurrence as usize - 1)
                .copied()
                .into_iter()
                .collect();
            let updated = replace_nth(content, &old_match, &new_match, occurrence as usize);
            return Ok(HunkMatchOutput {
                updated,
                replacements: 1,
                kind: "exact-occurrence",
                actual_matched: None,
                matched_spans,
            });
        }
        return Err(format_match_sites(content, &old_match));
    }
    if old_match == new_match {
        return Err(
            "old_string and new_string are identical after line-ending normalization.".into(),
        );
    }
    let line_starts = compute_line_starts(content);
    let line_count = content.lines().count();
    let all_spans = find_literal_match_spans(content, &line_starts, line_count, &old_match);
    let matched_spans = if replace_all {
        all_spans
    } else {
        all_spans.into_iter().take(1).collect()
    };
    let updated = if replace_all {
        content.replace(&old_match, &new_match)
    } else {
        content.replacen(&old_match, &new_match, 1)
    };
    let replaced = if replace_all { count } else { 1 };
    Ok(HunkMatchOutput {
        updated,
        replacements: replaced,
        kind: "exact",
        actual_matched: None,
        matched_spans,
    })
}

fn replace_nth(content: &str, old: &str, new: &str, n: usize) -> String {
    let mut from = 0usize;
    let mut seen = 0usize;
    while let Some(rel) = content[from..].find(old) {
        seen += 1;
        let at = from + rel;
        if seen == n {
            let mut out = String::with_capacity(content.len() - old.len() + new.len());
            out.push_str(&content[..at]);
            out.push_str(new);
            out.push_str(&content[at + old.len()..]);
            return out;
        }
        from = at + old.len().max(1);
    }
    content.to_string()
}

fn truncate_single_line(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn format_match_sites(content: &str, needle: &str) -> String {
    const MAX_SHOWN_MATCHES: usize = 5;
    const ANCHOR_MAX_CHARS: usize = 100;

    let mut match_lines = Vec::new();
    let mut from = 0usize;
    while let Some(rel) = content[from..].find(needle) {
        let at = from + rel;
        let line_no = content[..at].bytes().filter(|&b| b == b'\n').count() + 1;
        match_lines.push(line_no);
        from = at + needle.len().max(1);
    }
    let count = match_lines.len();
    let shown = &match_lines[..count.min(MAX_SHOWN_MATCHES)];
    let mut line_list = shown
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    if count > MAX_SHOWN_MATCHES {
        line_list.push_str(&format!(", ... and {} more", count - MAX_SHOWN_MATCHES));
    }

    let mut out = format!(
        "old_string appears {count} times at lines {line_list}.\n\
         Add surrounding context, set occurrence=1..{count}, or replace_all=true."
    );

    if shown.len() >= 2 {
        let lines: Vec<&str> = content.lines().collect();
        let needle_span = needle.lines().count().max(1);
        let candidate_offsets = [-1isize, -2, -3, needle_span as isize];
        let mut chosen_anchors: Option<Vec<Option<(usize, &str)>>> = None;

        for delta in candidate_offsets {
            let anchors: Vec<Option<(usize, &str)>> = shown
                .iter()
                .map(|&line_no| {
                    let target = line_no as isize - 1 + delta;
                    if target < 0 || target as usize >= lines.len() {
                        return None;
                    }
                    let u = target as usize;
                    let text = lines[u].trim();
                    (!text.is_empty()).then_some((u + 1, text))
                })
                .collect();
            let distinct: std::collections::HashSet<&str> =
                anchors.iter().filter_map(|a| a.map(|(_, t)| t)).collect();
            if distinct.len() >= 2 {
                chosen_anchors = Some(anchors);
                break;
            }
        }

        if let Some(anchors) = chosen_anchors {
            for (i, (&line_no, anchor)) in shown.iter().zip(anchors.iter()).enumerate() {
                if let Some((a_no, a_text)) = anchor {
                    out.push_str(&format!(
                        "\n- [{}] line {line_no} (near {a_no}: {})",
                        i + 1,
                        truncate_single_line(a_text, ANCHOR_MAX_CHARS)
                    ));
                } else {
                    out.push_str(&format!("\n- [{}] line {line_no}", i + 1));
                }
            }
        }
    }

    out
}

/// A compact GIT UNIFIED DIFF (`@@` hunks, 3 lines of context) between the OLD
/// and NEW whole-file contents, capped so a large edit can't flood the model
/// context / transcript. The TUI re-parses this into a line-numbered, color-
/// coded diff block; the model reads it as a normal unified diff.
pub(crate) fn build_compact_diff(
    old_file: &str,
    new_file: &str,
    path: Option<&std::path::Path>,
) -> String {
    const MAX_DIFF_LINES: usize = 60;
    let mut config = similar::TextDiff::configure();
    config.timeout(std::time::Duration::from_millis(200));
    let diff = config.diff_lines(old_file, new_file);
    let mut unified = diff.unified_diff();
    unified.context_radius(3);
    if let Some(p) = path {
        let display = crate::pathnorm::to_display(p);
        unified.header(&format!("a/{display}"), &format!("b/{display}"));
    }
    let full = unified.to_string();
    let full = full.trim_end();
    let lines: Vec<&str> = full.lines().collect();
    if lines.len() <= MAX_DIFF_LINES {
        return full.to_string();
    }
    let mut out = lines[..MAX_DIFF_LINES].join("\n");
    out.push_str(&format!(
        "\n… ({} more diff lines)",
        lines.len() - MAX_DIFF_LINES
    ));
    out
}

/// Number of leading whitespace **characters** in `s`. Counts Unicode
/// whitespace consistently with `chars().take(n)` — both operate on
/// characters, not bytes. This is the correct unit for indent arithmetic:
/// `" ".repeat(n)` and `chars().take(n)` both count characters.
fn leading_ws_chars(s: &str) -> usize {
    s.chars().take_while(|c| c.is_whitespace()).count()
}

/// Re-anchor `new_lines` to the file's REAL indentation at `original_line`: the first
/// non-empty new line is the anchor, and each line's SIGNED indent offset from it is
/// re-applied on top of the matched file line's actual leading whitespace (tabs
/// preserved, multi-byte whitespace counted by CHARACTER). Shared by both fuzzy tiers
/// ([`try_fuzzy_replace`] and [`try_block_anchor_replace`]).
fn reanchored_replacement(new_lines: &[&str], original_line: &str) -> Vec<String> {
    // Anchor indent = the first non-empty line of new_string. Using the first non-empty
    // line (NOT the min indent) avoids the indent-drift an outdented closing `}` causes.
    let new_base_indent = new_lines
        .iter()
        .find(|l| !l.trim().is_empty())
        .map(|l| leading_ws_chars(l))
        .unwrap_or(0);
    let file_indent = leading_ws_chars(original_line);
    let file_indent_str: String = original_line.chars().take(file_indent).collect();
    new_lines
        .iter()
        .map(|l| {
            if l.trim().is_empty() {
                String::new()
            } else {
                let line_indent = leading_ws_chars(l);
                let signed_relative = line_indent as isize - new_base_indent as isize;
                let total_indent = if signed_relative >= 0 {
                    // Same/deeper than anchor: keep the file's indent prefix (preserves the
                    // tab/space mix) and extend with plain spaces.
                    format!(
                        "{}{}",
                        file_indent_str,
                        " ".repeat(signed_relative as usize)
                    )
                } else {
                    // Outdented from anchor: drop chars from the tail of the file's indent.
                    let drop = (-signed_relative) as usize;
                    let keep = file_indent.saturating_sub(drop);
                    file_indent_str.chars().take(keep).collect()
                };
                format!("{}{}", total_indent, l.trim())
            }
        })
        .collect()
}

/// Precomputed line views shared by every healer and the (optional) diagnostic.
/// Tokenizing a 3k-line file once is cheap; doing it inside every sliding window is not.
struct NormalizedFile<'a> {
    lines: Vec<&'a str>,
    trimmed: Vec<&'a str>,
    tokens: Vec<String>,
    has_crlf: bool,
    trailing_newline: bool,
}

impl<'a> NormalizedFile<'a> {
    fn new(raw: &'a str) -> Self {
        let lines: Vec<&str> = raw.lines().collect();
        let trimmed: Vec<&str> = lines.iter().map(|l| l.trim()).collect();
        let tokens: Vec<String> = lines.iter().map(|l| clean_token_normalize(l)).collect();
        Self {
            has_crlf: raw.contains("\r\n"),
            trailing_newline: raw.ends_with('\n'),
            lines,
            trimmed,
            tokens,
        }
    }
}

fn join_normalized(file: &NormalizedFile<'_>, result_lines: Vec<String>) -> String {
    let mut result = result_lines.join("\n");
    if file.trailing_newline && !result.ends_with('\n') {
        result.push('\n');
    }
    if file.has_crlf {
        result = coerce_eol(&result, "\r\n");
    }
    result
}

fn splice_normalized_windows(
    file: &NormalizedFile<'_>,
    matches: &[(usize, usize)],
    replace_all: bool,
    new_string: &str,
) -> (String, usize, String, Vec<(usize, usize)>) {
    let to_replace = if replace_all { matches } else { &matches[..1] };
    let actual = file.lines[to_replace[0].0..to_replace[0].1].join("\n");
    let new_lines: Vec<&str> = new_string.lines().collect();
    let mut result_lines: Vec<String> = file.lines.iter().map(|l| (*l).to_string()).collect();
    for &(start, end) in to_replace.iter().rev() {
        let replacement = reanchored_replacement(&new_lines, file.lines[start]);
        result_lines.splice(start..end, replacement);
    }
    let count = if replace_all { matches.len() } else { 1 };
    (
        join_normalized(file, result_lines),
        count,
        actual,
        to_replace.to_vec(),
    )
}

fn find_exact_windows(hay: &[&str], needle: &[&str]) -> Vec<(usize, usize)> {
    if needle.is_empty() || needle.len() > hay.len() {
        return Vec::new();
    }
    let n = needle.len();
    let mut matches = Vec::new();
    let mut i = 0;
    while i + n <= hay.len() {
        if hay[i..i + n] == needle[..] {
            matches.push((i, i + n));
            i += n;
        } else {
            i += 1;
        }
    }
    matches
}

/// Whitespace-normalized fuzzy replace (faithful port of the v1 editor's
/// `try_fuzzy_replace`). Matches `old_string` against `content` line-by-line with each
/// line `.trim()`-ed, so a model that reproduced indentation with the wrong whitespace
/// (spaces vs the file's tabs, or a slightly-off indent) still matches. The replacement
/// is re-anchored to the file's REAL indentation: the first non-empty line of
/// `new_string` is the anchor, and each line's signed offset from it is re-applied on
/// top of the matched file line's actual leading whitespace (tabs preserved).
///
/// Returns `None` (caller falls back to the normal "not found" error) when: the old
/// string is empty, its trimmed content totals < 10 chars (too short to match safely),
/// no window matches, or `!replace_all` but more than one window matches (ambiguous).
fn find_fuzzy_spans(file: &NormalizedFile<'_>, old_string: &str) -> Vec<(usize, usize)> {
    let old_normalized: Vec<&str> = old_string.lines().map(|l| l.trim()).collect();
    let old_trimmed_core: Vec<&str> = {
        let start = old_normalized
            .iter()
            .position(|l| !l.is_empty())
            .unwrap_or(0);
        let end = old_normalized
            .iter()
            .rposition(|l| !l.is_empty())
            .map(|p| p + 1)
            .unwrap_or(0);
        if start < end {
            old_normalized[start..end].to_vec()
        } else {
            old_normalized.clone()
        }
    };
    if old_trimmed_core.is_empty() || old_trimmed_core.iter().all(|l| l.is_empty()) {
        return Vec::new();
    }

    let total_non_ws: usize = old_trimmed_core.iter().map(|l| l.len()).sum();
    if total_non_ws < 4 {
        return Vec::new();
    }

    let mut matches = find_exact_windows(&file.trimmed, &old_normalized);
    if matches.is_empty() && old_trimmed_core.len() != old_normalized.len() {
        matches = find_exact_windows(&file.trimmed, &old_trimmed_core);
    }
    matches
}

fn try_fuzzy_replace(
    file: &NormalizedFile<'_>,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
) -> Option<(String, usize, String, Vec<(usize, usize)>)> {
    let matches = find_fuzzy_spans(file, old_string);
    if matches.is_empty() {
        return None;
    }
    if !replace_all && matches.len() > 1 {
        return None;
    }
    Some(splice_normalized_windows(
        file,
        &matches,
        replace_all,
        new_string,
    ))
}

/// BLOCK-ANCHOR fuzzy replace — the tier below [`try_fuzzy_replace`]. When the model
/// reproduced a multi-line block but got an INTERIOR line slightly wrong (a typo, a
/// reordered token, a comment tweak), the whitespace-normalized tier — which requires
/// EVERY trimmed line to match — fails, and a weak model then resorts to a shell script.
/// This tier anchors on the FIRST and LAST trimmed lines and tolerates interior drift,
/// replacing the whole window (re-anchored to the file's real indent via
/// [`reanchored_replacement`]).
///
/// Conservative guards so it can't clobber the wrong block: needs ≥ 3 lines; both
/// anchors non-empty and ≥ 3 trimmed chars (so a bare `{`/`}` can't anchor); the window
/// length equals the old block's; ALL BUT AT MOST ONE line still matches trimmed (so a
/// window that merely shares its first/last line with an unrelated region is rejected —
/// a plain "≥ half" rule would degenerate to "anchors only" for n ≤ 4); and the anchored
/// window must be UNIQUE (no `replace_all` at this tier — guessing which of several to
/// rewrite is unsafe). Returns `None` on any miss so the caller falls back to not-found.
fn find_block_anchor_spans(file: &NormalizedFile<'_>, old_string: &str) -> Vec<(usize, usize)> {
    let raw_old_lines: Vec<&str> = old_string.lines().collect();
    let start_pos = raw_old_lines
        .iter()
        .position(|l| !l.trim().is_empty())
        .unwrap_or(0);
    let end_pos = raw_old_lines
        .iter()
        .rposition(|l| !l.trim().is_empty())
        .map(|p| p + 1)
        .unwrap_or(0);
    let old_lines: Vec<&str> = if start_pos < end_pos {
        raw_old_lines[start_pos..end_pos].to_vec()
    } else {
        raw_old_lines.clone()
    };

    let n = old_lines.len();
    if n < 3 {
        return Vec::new();
    }
    let old_tokens: Vec<String> = old_lines.iter().map(|l| clean_token_normalize(l)).collect();
    let first_norm = &old_tokens[0];
    let last_norm = &old_tokens[n - 1];
    if first_norm.chars().count() < 2 || last_norm.chars().count() < 2 {
        return Vec::new();
    }
    if n > file.tokens.len() {
        return Vec::new();
    }

    // First+last gates. A common pair (`</div>` … `}`) on a 3k-line React file
    // would otherwise score hundreds of 200-line windows with per-line Levenshtein.
    const MAX_ANCHOR_CANDIDATES: usize = 48;
    let mut candidates = Vec::new();
    let last = file.tokens.len() - n;
    for i in 0..=last {
        if file.tokens[i] == *first_norm && file.tokens[i + n - 1] == *last_norm {
            candidates.push(i);
            if candidates.len() > MAX_ANCHOR_CANDIDATES {
                return Vec::new();
            }
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }

    let threshold = if n <= 4 {
        n.saturating_sub(1)
    } else {
        (n as f32 * 0.65).ceil() as usize
    };
    let mut matches: Vec<(usize, usize)> = Vec::new();
    for i in candidates {
        let matched = (0..n)
            .filter(|&k| {
                let a = &file.tokens[i + k];
                let b = &old_tokens[k];
                if a == b {
                    return true;
                }
                // Bound DP: a minified / data-URL line must not run L² on 10k chars.
                if a.len() > 256 || b.len() > 256 {
                    return false;
                }
                strsim::normalized_levenshtein(a, b) >= 0.75
            })
            .count();
        if matched >= threshold {
            matches.push((i, i + n));
        }
    }
    matches
}

fn try_block_anchor_replace(
    file: &NormalizedFile<'_>,
    old_string: &str,
    new_string: &str,
) -> Option<(String, usize, String, Vec<(usize, usize)>)> {
    let matches = find_block_anchor_spans(file, old_string);
    if matches.len() != 1 {
        return None;
    }
    Some(splice_normalized_windows(file, &matches, false, new_string))
}

/// Filter invisible Unicode characters, normalize smart quotes/punctuation, and collapse whitespace.
fn clean_token_normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_was_ws = false;
    for c in s.chars() {
        if matches!(
            c,
            '\u{feff}' | '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{fe0f}'
        ) {
            continue;
        }
        let norm_char = match c {
            '\u{00a0}' | '\u{2002}' | '\u{2003}' | '\u{2009}' | '\t' => ' ',
            '“' | '”' | '″' => '"',
            '‘' | '’' | '′' => '\'',
            '（' => '(',
            '）' => ')',
            '【' => '[',
            '】' => ']',
            '：' => ':',
            '；' => ';',
            '，' => ',',
            other => other,
        };
        if norm_char.is_whitespace() {
            if !last_was_ws {
                out.push(' ');
                last_was_ws = true;
            }
        } else {
            out.push(norm_char);
            last_was_ws = false;
        }
    }
    out.trim().to_string()
}

fn find_token_normalized_spans(file: &NormalizedFile<'_>, old_string: &str) -> Vec<(usize, usize)> {
    let old_normalized: Vec<String> = old_string
        .lines()
        .map(clean_token_normalize)
        .filter(|l| !l.is_empty())
        .collect();
    if old_normalized.is_empty() {
        return Vec::new();
    }

    let total_chars: usize = old_normalized.iter().map(|l| l.len()).sum();
    if total_chars < 4 {
        return Vec::new();
    }

    let n = old_normalized.len();
    if n > file.tokens.len() {
        return Vec::new();
    }

    let mut matches: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i + n <= file.tokens.len() {
        if file.tokens[i..i + n] == old_normalized[..] {
            matches.push((i, i + n));
            i += n;
        } else {
            i += 1;
        }
    }
    matches
}

/// Token & inline-whitespace normalized fallback: matches line-by-line after collapsing internal spaces,
/// stripping zero-width characters, and normalizing unicode quotes/punctuation.
fn try_token_normalized_replace(
    file: &NormalizedFile<'_>,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
) -> Option<(String, usize, String, Vec<(usize, usize)>)> {
    let matches = find_token_normalized_spans(file, old_string);
    if matches.is_empty() {
        return None;
    }
    if !replace_all && matches.len() > 1 {
        return None;
    }
    Some(splice_normalized_windows(
        file,
        &matches,
        replace_all,
        new_string,
    ))
}

/// Only allow trimming boundary context lines that carry substantive tokens.
/// Structural delimiters (`],`, `}`, `},`, `);`, etc.) must never be dropped,
/// otherwise a missing closing bracket silently passes and corrupts syntax.
fn is_trimmable_boundary_line(line: &str) -> bool {
    let norm = clean_token_normalize(line);
    is_distinct_line(&norm)
}

fn find_trimmed_boundary_spans(
    file: &NormalizedFile<'_>,
    old_string: &str,
    new_string: &str,
) -> Vec<(usize, usize)> {
    let old_lines: Vec<&str> = old_string.lines().collect();
    let new_lines: Vec<&str> = new_string.lines().collect();
    if old_lines.len() < 3 || new_lines.len() < 3 {
        return Vec::new();
    }
    if is_trimmable_boundary_line(old_lines[0])
        && clean_token_normalize(old_lines[0]) == clean_token_normalize(new_lines[0])
    {
        let sub_old = old_lines[1..].join("\n");
        let spans = find_fuzzy_spans(file, &sub_old);
        if !spans.is_empty() {
            return spans;
        }
        let spans = find_token_normalized_spans(file, &sub_old);
        if !spans.is_empty() {
            return spans;
        }
    }
    if let (Some(last_o), Some(last_n)) = (old_lines.last(), new_lines.last()) {
        if is_trimmable_boundary_line(last_o)
            && clean_token_normalize(last_o) == clean_token_normalize(last_n)
        {
            let sub_old = old_lines[..old_lines.len() - 1].join("\n");
            let spans = find_fuzzy_spans(file, &sub_old);
            if !spans.is_empty() {
                return spans;
            }
            let spans = find_token_normalized_spans(file, &sub_old);
            if !spans.is_empty() {
                return spans;
            }
        }
    }
    Vec::new()
}

/// Boundary trimmed context match: when LLM emitted extra leading or trailing context lines.
fn try_trimmed_boundary_replace(
    file: &NormalizedFile<'_>,
    old_string: &str,
    new_string: &str,
) -> Option<(String, usize, String, Vec<(usize, usize)>)> {
    let old_lines: Vec<&str> = old_string.lines().collect();
    let new_lines: Vec<&str> = new_string.lines().collect();
    if old_lines.len() < 3 || new_lines.len() < 3 {
        return None;
    }
    // Case 1: Drop first line from old_string and new_string if they match
    if is_trimmable_boundary_line(old_lines[0])
        && clean_token_normalize(old_lines[0]) == clean_token_normalize(new_lines[0])
    {
        let sub_old = old_lines[1..].join("\n");
        let sub_new = new_lines[1..].join("\n");
        if let Some(res) = try_fuzzy_replace(file, &sub_old, &sub_new, false) {
            return Some(res);
        }
        if let Some(res) = try_token_normalized_replace(file, &sub_old, &sub_new, false) {
            return Some(res);
        }
    }
    // Case 2: Drop last line from old_string and new_string if they match
    if let (Some(last_o), Some(last_n)) = (old_lines.last(), new_lines.last()) {
        if is_trimmable_boundary_line(last_o)
            && clean_token_normalize(last_o) == clean_token_normalize(last_n)
        {
            let sub_old = old_lines[..old_lines.len() - 1].join("\n");
            let sub_new = new_lines[..new_lines.len() - 1].join("\n");
            if let Some(res) = try_fuzzy_replace(file, &sub_old, &sub_new, false) {
                return Some(res);
            }
            if let Some(res) = try_token_normalized_replace(file, &sub_old, &sub_new, false) {
                return Some(res);
            }
        }
    }
    None
}

/// Collapse `/** foo */` and `/**\n * foo\n */` (and `// foo`) into one comparable token
/// so a model that re-wrapped a javadoc still matches the on-disk form.
fn collapse_comment_style_lines(lines: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut javadoc: Vec<String> = Vec::new();
    let mut in_javadoc = false;
    for raw in lines {
        let t = raw.trim();
        if t.starts_with("/**") && t.ends_with("*/") {
            let inner = t.trim_start_matches("/**").trim_end_matches("*/").trim();
            out.push(clean_token_normalize(&format!("/** {inner} */")));
            continue;
        }
        if t.starts_with("/**") {
            in_javadoc = true;
            javadoc.clear();
            let inner = t.trim_start_matches("/**").trim();
            if !inner.is_empty() {
                javadoc.push(inner.to_string());
            }
            continue;
        }
        if in_javadoc {
            if t.ends_with("*/") {
                let inner = t
                    .trim_end_matches("*/")
                    .trim()
                    .trim_start_matches('*')
                    .trim();
                if !inner.is_empty() {
                    javadoc.push(inner.to_string());
                }
                in_javadoc = false;
                out.push(clean_token_normalize(&format!(
                    "/** {} */",
                    javadoc.join(" ")
                )));
            } else {
                let inner = t.trim_start_matches('*').trim();
                if !inner.is_empty() {
                    javadoc.push(inner.to_string());
                }
            }
            continue;
        }
        if t.starts_with("//") {
            out.push(clean_token_normalize(&format!(
                "/** {} */",
                t.trim_start_matches('/').trim()
            )));
            continue;
        }
        let n = clean_token_normalize(raw);
        if !n.is_empty() {
            out.push(n);
        }
    }
    out
}

/// Map each collapsed token back to a half-open line range in `lines`.
fn collapse_comment_style_spans(lines: &[&str]) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    let mut javadoc: Vec<String> = Vec::new();
    let mut in_javadoc = false;
    let mut javadoc_start = 0usize;
    for (i, raw) in lines.iter().enumerate() {
        let t = raw.trim();
        if t.starts_with("/**") && t.ends_with("*/") {
            let inner = t.trim_start_matches("/**").trim_end_matches("*/").trim();
            out.push((clean_token_normalize(&format!("/** {inner} */")), i, i + 1));
            continue;
        }
        if t.starts_with("/**") {
            in_javadoc = true;
            javadoc.clear();
            javadoc_start = i;
            let inner = t.trim_start_matches("/**").trim();
            if !inner.is_empty() {
                javadoc.push(inner.to_string());
            }
            continue;
        }
        if in_javadoc {
            if t.ends_with("*/") {
                let inner = t
                    .trim_end_matches("*/")
                    .trim()
                    .trim_start_matches('*')
                    .trim();
                if !inner.is_empty() {
                    javadoc.push(inner.to_string());
                }
                in_javadoc = false;
                out.push((
                    clean_token_normalize(&format!("/** {} */", javadoc.join(" "))),
                    javadoc_start,
                    i + 1,
                ));
            } else {
                let inner = t.trim_start_matches('*').trim();
                if !inner.is_empty() {
                    javadoc.push(inner.to_string());
                }
            }
            continue;
        }
        if t.starts_with("//") {
            out.push((
                clean_token_normalize(&format!("/** {} */", t.trim_start_matches('/').trim())),
                i,
                i + 1,
            ));
            continue;
        }
        let n = clean_token_normalize(raw);
        if !n.is_empty() {
            out.push((n, i, i + 1));
        }
    }
    out
}

fn find_comment_style_spans(file: &NormalizedFile<'_>, old_string: &str) -> Vec<(usize, usize)> {
    let old_lines: Vec<&str> = old_string.lines().collect();
    let old_collapsed = collapse_comment_style_lines(&old_lines);
    if old_collapsed.len() < 2 {
        return Vec::new();
    }
    let total: usize = old_collapsed.iter().map(|s| s.len()).sum();
    if total < 8 {
        return Vec::new();
    }

    let content_spans = collapse_comment_style_spans(&file.lines);
    if content_spans.len() < old_collapsed.len() {
        return Vec::new();
    }

    let n = old_collapsed.len();
    let mut matches: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i + n <= content_spans.len() {
        let same = content_spans[i..i + n]
            .iter()
            .map(|(s, _, _)| s.as_str())
            .eq(old_collapsed.iter().map(|s| s.as_str()));
        if same {
            let start_line = content_spans[i].1;
            let end_line = content_spans[i + n - 1].2;
            matches.push((start_line, end_line));
            i += n;
        } else {
            i += 1;
        }
    }
    matches
}

/// Match `old_string` after collapsing javadoc wrapping. Does **not** drop
/// annotations or unrelated identifiers — a model that tried to replace
/// `createTime` with a different field must still fail.
fn try_comment_style_replace(
    file: &NormalizedFile<'_>,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
) -> Option<(String, usize, String, Vec<(usize, usize)>)> {
    let matches = find_comment_style_spans(file, old_string);
    if matches.is_empty() || (!replace_all && matches.len() > 1) {
        return None;
    }
    Some(splice_normalized_windows(
        file,
        &matches,
        replace_all,
        new_string,
    ))
}

const HINT_MAX_LINES: usize = 5;
const HINT_LINE_LEN: usize = 200;

struct MismatchDiagnostic {
    center_line: usize,
    caret: Option<(usize, usize)>,
    line_span: (usize, usize),
}

fn normalize_for_match(value: &str) -> String {
    value
        .chars()
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => '\'',
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => '"',
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
            | '\u{2212}' => '-',
            '\u{00A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => ' ',
            other => other,
        })
        .collect()
}

fn has_unicode_confusable(value: &str) -> bool {
    value.chars().any(|c| {
        matches!(
            c,
            '\u{2018}'
                | '\u{2019}'
                | '\u{201A}'
                | '\u{201B}'
                | '\u{201C}'
                | '\u{201D}'
                | '\u{201E}'
                | '\u{201F}'
                | '\u{2010}'
                | '\u{2011}'
                | '\u{2012}'
                | '\u{2013}'
                | '\u{2014}'
                | '\u{2015}'
                | '\u{2212}'
                | '\u{00A0}'
                | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
        )
    })
}

fn miss_line_key(line: &str) -> String {
    normalize_for_match(line)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_distinct_line(line: &str) -> bool {
    line.chars().any(|c| c.is_alphanumeric())
}

fn truncate_hint_line(line: &str) -> String {
    truncate_single_line(line, HINT_LINE_LEN)
}

/// Compute a `(start_char_col, caret_len)` span inside `file_line` highlighting
/// where `file_line` diverges from `old_line`. Returns `None` when lines are
/// unrelated or the differing span spans nearly the entire line.
fn compute_line_diff_caret(file_line: &str, old_line: &str) -> Option<(usize, usize)> {
    let f = file_line.strip_suffix('\r').unwrap_or(file_line);
    let o = old_line.strip_suffix('\r').unwrap_or(old_line);
    let f_lead = f.chars().take_while(|c| c.is_whitespace()).count();
    let o_lead = o.chars().take_while(|c| c.is_whitespace()).count();
    let f_body: Vec<char> = f.trim().chars().collect();
    let o_body: Vec<char> = o.trim().chars().collect();

    if f_body == o_body {
        if f_lead != o_lead {
            return Some((0, f_lead.clamp(1, 24)));
        }
        return None;
    }

    let mut prefix = 0usize;
    while prefix < f_body.len() && prefix < o_body.len() && f_body[prefix] == o_body[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < f_body.len().saturating_sub(prefix)
        && suffix < o_body.len().saturating_sub(prefix)
        && f_body[f_body.len() - 1 - suffix] == o_body[o_body.len() - 1 - suffix]
    {
        suffix += 1;
    }
    if prefix == 0 && suffix == 0 {
        return None;
    }

    let diff_start = prefix;
    let mut diff_end = f_body.len().saturating_sub(suffix);
    while diff_end > diff_start && f_body[diff_end - 1].is_whitespace() {
        diff_end -= 1;
    }
    let diff_len = diff_end.saturating_sub(diff_start);
    if diff_len > 0 && f_body.len() > 6 && diff_len * 5 > f_body.len() * 4 {
        return None;
    }

    let start_col = f_lead + diff_start;
    if start_col >= HINT_LINE_LEN {
        return None;
    }
    Some((start_col, diff_len.clamp(1, 24)))
}

fn format_mismatch_window(lines: &[&str], diag: &MismatchDiagnostic) -> (String, usize, usize) {
    if lines.is_empty() {
        return (String::new(), 0, 0);
    }
    let half = HINT_MAX_LINES / 2;
    let mut from = diag.center_line.saturating_sub(half);
    let to = (from + HINT_MAX_LINES).min(lines.len());
    from = to.saturating_sub(HINT_MAX_LINES);

    let mut out = Vec::with_capacity((to - from) + 1);
    for (idx, line) in lines.iter().enumerate().take(to).skip(from) {
        let prefix = format!("{}: ", idx + 1);
        let display = truncate_hint_line(line);
        out.push(format!("{prefix}{display}"));
        if idx == diag.center_line {
            if let Some((start_col, caret_len)) = diag.caret {
                let mut marker = " ".repeat(prefix.len());
                for ch in display.chars().take(start_col) {
                    marker.push(if ch == '\t' { '\t' } else { ' ' });
                }
                marker.push_str(&"^".repeat(caret_len));
                out.push(marker);
            }
        }
    }
    (out.join("\n"), from, to)
}

/// 当精确偏移投票未过半（例如相邻行顺序写反）时，寻找覆盖至少一半（且不少于 2 条）
/// 搜索行的唯一最紧凑局部区间；若存在多个并列最优窗口则返回 `None`，绝不猜测。
fn find_tight_reordered_span(
    positions: &HashMap<String, Vec<usize>>,
    distinct_search_keys: &[&str],
    search_len: usize,
    file_len: usize,
) -> Option<(usize, usize)> {
    let wanted = distinct_search_keys.len();
    if wanted < 2 || file_len == 0 {
        return None;
    }
    let max_span = search_len.saturating_add(2).max(4);
    let mut hits: Vec<(usize, usize)> = Vec::new();
    for (k_idx, key) in distinct_search_keys.iter().enumerate() {
        if let Some(list) = positions.get(*key) {
            if list.len() > 64 {
                continue;
            }
            for &pos in list {
                hits.push((pos, k_idx));
            }
        }
    }
    if hits.is_empty() {
        return None;
    }
    hits.sort_unstable_by_key(|&(pos, _)| pos);

    let mut counts = vec![0usize; wanted];
    let mut covered = 0usize;
    let mut left = 0usize;
    let mut best: Option<(usize, usize, usize)> = None; // (covered, span, start)
    let mut tied = false;
    for right in 0..hits.len() {
        let (r_pos, r_key) = hits[right];
        if counts[r_key] == 0 {
            covered += 1;
        }
        counts[r_key] += 1;
        while left <= right && r_pos.saturating_sub(hits[left].0) + 1 > max_span {
            let (_, l_key) = hits[left];
            counts[l_key] -= 1;
            if counts[l_key] == 0 {
                covered -= 1;
            }
            left += 1;
        }
        // Trim redundant earlier duplicates so later repeated blocks achieve
        // their true minimal span and properly tie with earlier blocks.
        while left < right && counts[hits[left].1] > 1 {
            counts[hits[left].1] -= 1;
            left += 1;
        }
        if covered >= 2 && covered * 2 >= wanted {
            let start = hits[left].0;
            let end = r_pos + 1;
            let span = end - start;
            match best {
                None => {
                    best = Some((covered, span, start));
                    tied = false;
                }
                Some((b_cov, b_span, b_start)) => {
                    if covered > b_cov || (covered == b_cov && span < b_span) {
                        best = Some((covered, span, start));
                        tied = false;
                    } else if covered == b_cov && span == b_span && start != b_start {
                        tied = true;
                    }
                }
            }
        }
    }
    if tied {
        return None;
    }
    best.map(|(_, span, start)| (start, (start + span).min(file_len)))
}

fn line_length_ratio_ok(a: usize, b: usize) -> bool {
    let min_l = a.min(b);
    let max_l = a.max(b);
    max_l > 0 && min_l * 2 >= max_l
}

fn first_mismatch_in_aligned(
    file_lines: &[&str],
    search: &[&str],
    search_keys: &[String],
    start: isize,
) -> Option<MismatchDiagnostic> {
    if file_lines.is_empty() || search.is_empty() {
        return None;
    }
    let mut first_key_diff: Option<(usize, usize)> = None;
    let mut first_raw_diff: Option<(usize, usize)> = None;
    for offset in 0..search.len() {
        let fi = start + offset as isize;
        if fi < 0 || fi as usize >= file_lines.len() {
            continue;
        }
        let u = fi as usize;
        let file_key = miss_line_key(file_lines[u]);
        if file_key != search_keys[offset] {
            first_key_diff = Some((u, offset));
            break;
        }
        if first_raw_diff.is_none() && file_lines[u] != search[offset] {
            first_raw_diff = Some((u, offset));
        }
    }
    if let Some((u, offset)) = first_key_diff.or(first_raw_diff) {
        let f_key = miss_line_key(file_lines[u]);
        let s_key = &search_keys[offset];
        let next_aligned = offset + 1 < search_keys.len()
            && u + 1 < file_lines.len()
            && is_distinct_line(&search_keys[offset + 1])
            && miss_line_key(file_lines[u + 1]) == search_keys[offset + 1];
        let similar_enough = f_key.len() <= 256
            && s_key.len() <= 256
            && (f_key == *s_key || strsim::normalized_levenshtein(&f_key, s_key) >= 0.45);
        let caret = if next_aligned || similar_enough {
            compute_line_diff_caret(file_lines[u], search[offset])
        } else {
            None
        };
        let span_start = start.max(0).min((file_lines.len() - 1) as isize) as usize;
        let span_end = (start + search.len() as isize)
            .max(span_start as isize + 1)
            .min(file_lines.len() as isize) as usize;
        return Some(MismatchDiagnostic {
            center_line: u,
            caret,
            line_span: (span_start, span_end),
        });
    }
    let clamped = start.clamp(0, (file_lines.len() - 1) as isize) as usize;
    let span_start = start.max(0).min((file_lines.len() - 1) as isize) as usize;
    let span_end = (start + search.len() as isize)
        .max(span_start as isize + 1)
        .min(file_lines.len() as isize) as usize;
    Some(MismatchDiagnostic {
        center_line: clamped,
        caret: None,
        line_span: (span_start, span_end),
    })
}

/// Read-only diagnostic locator for `old_string` misses. Never feeds matching
/// or file writes; returns `None` whenever the best candidate is ambiguous or
/// low-confidence.
fn locate_mismatch_diagnostic(
    file: &NormalizedFile<'_>,
    old_string: &str,
) -> Option<MismatchDiagnostic> {
    let search: Vec<&str> = old_string.lines().collect();
    if search.is_empty() || file.lines.is_empty() {
        return None;
    }
    let search_keys: Vec<String> = search.iter().map(|l| miss_line_key(l)).collect();
    let mut positions: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, line) in file.lines.iter().enumerate() {
        let key = miss_line_key(line);
        if is_distinct_line(&key) {
            positions.entry(key).or_default().push(idx);
        }
    }

    let mut votes: HashMap<isize, usize> = HashMap::new();
    let mut wanted = 0usize;
    let mut distinct_search_keys: Vec<&str> = Vec::new();
    for (offset, key) in search_keys.iter().enumerate() {
        if !is_distinct_line(key) {
            continue;
        }
        wanted += 1;
        distinct_search_keys.push(key.as_str());
        if let Some(found) = positions.get(key) {
            for &idx in found {
                let start = idx as isize - offset as isize;
                *votes.entry(start).or_insert(0) += 1;
            }
        }
    }
    if wanted == 0 {
        return None;
    }

    // Tier A: multi-line offset voting with a strictly unique winner.
    let mut ranked: Vec<(isize, usize)> = votes.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if let Some(&(best_start, best_count)) = ranked.first() {
        let second_count = ranked.get(1).map(|&(_, c)| c).unwrap_or(0);
        if best_count * 2 >= wanted && best_count > second_count {
            return first_mismatch_in_aligned(&file.lines, &search, &search_keys, best_start);
        }
    }

    // Tier A fallback: unique tight reordered span (e.g., swapped adjacent lines).
    if wanted >= 2 {
        if let Some((span_start, span_end)) = find_tight_reordered_span(
            &positions,
            &distinct_search_keys,
            search.len(),
            file.lines.len(),
        ) {
            let center = (span_start..span_end)
                .find(|&idx| {
                    let off = idx - span_start;
                    search
                        .get(off)
                        .is_none_or(|s| miss_line_key(file.lines[idx]) != miss_line_key(s))
                })
                .unwrap_or(span_start);
            return Some(MismatchDiagnostic {
                center_line: center,
                caret: None,
                line_span: (span_start, span_end.max(span_start + 1)),
            });
        }
    }

    // Tier B: bounded single-line / tiny-hunk fuzzy locator (1..=4 lines).
    if search.len() > 4 {
        return None;
    }

    if wanted == 1 {
        let (offset, target_key) = search_keys
            .iter()
            .enumerate()
            .find(|(_, k)| is_distinct_line(k))?;
        let target_raw = search[offset];
        let qualifies = target_key.len() >= 12
            || (target_key.len() >= 8 && target_key.split_whitespace().count() >= 2);
        if !qualifies || target_key.len() > 256 {
            return None;
        }
        let mut best: Option<(usize, f64)> = None;
        let mut second_best = 0.0f64;
        for (idx, line) in file.lines.iter().enumerate() {
            let file_key = miss_line_key(line);
            if !is_distinct_line(&file_key)
                || file_key.len() > 256
                || !line_length_ratio_ok(target_key.len(), file_key.len())
            {
                continue;
            }
            let score = strsim::normalized_levenshtein(target_key, &file_key);
            match best {
                None => best = Some((idx, score)),
                Some((_, b_score)) if score > b_score => {
                    second_best = b_score;
                    best = Some((idx, score));
                }
                Some(_) if score > second_best => second_best = score,
                _ => {}
            }
        }
        let (best_idx, best_score) = best?;
        let margin_ok = best_score - second_best >= 0.12
            || (second_best < 0.72 && best_score - second_best >= 0.08);
        if best_score >= 0.72 && margin_ok {
            return Some(MismatchDiagnostic {
                center_line: best_idx,
                caret: compute_line_diff_caret(file.lines[best_idx], target_raw),
                line_span: (best_idx, best_idx + 1),
            });
        }
        return None;
    }

    // Subcase B2: 2..=4 lines — first try unique high-distinctiveness exact anchors.
    let unique_anchors: Vec<(usize, usize)> = search_keys
        .iter()
        .enumerate()
        .filter_map(|(offset, key)| {
            if key.len() < 12 || key.split_whitespace().count() < 2 {
                return None;
            }
            let list = positions.get(key)?;
            (list.len() == 1).then_some((offset, list[0]))
        })
        .collect();
    if !unique_anchors.is_empty() {
        let implied_starts: Vec<isize> = unique_anchors
            .iter()
            .map(|&(off, idx)| idx as isize - off as isize)
            .collect();
        let min_s = *implied_starts.iter().min().unwrap();
        let max_s = *implied_starts.iter().max().unwrap();
        if (max_s - min_s) <= (search.len() + 2) as isize {
            return first_mismatch_in_aligned(
                &file.lines,
                &search,
                &search_keys,
                implied_starts[0],
            );
        }
    }

    // Bounded sliding window similarity for 2..=4 line hunks.
    let w = search.len();
    if file.lines.len() > 20_000 || w > file.lines.len() {
        return None;
    }
    let file_keys: Vec<String> = file.lines.iter().map(|l| miss_line_key(l)).collect();
    let mut windows: Vec<(usize, f64)> = Vec::new();
    for i in 0..=(file.lines.len() - w) {
        let any_ratio_ok = (0..w).any(|k| {
            let fk = &file_keys[i + k];
            let sk = &search_keys[k];
            fk.len() <= 256 && sk.len() <= 256 && line_length_ratio_ok(fk.len(), sk.len())
        });
        if !any_ratio_ok {
            continue;
        }
        let mut sum = 0.0f64;
        for k in 0..w {
            let fk = &file_keys[i + k];
            let sk = &search_keys[k];
            if fk == sk {
                sum += 1.0;
            } else if fk.len() <= 256 && sk.len() <= 256 && line_length_ratio_ok(fk.len(), sk.len())
            {
                sum += strsim::normalized_levenshtein(fk, sk);
            }
        }
        let mean = sum / w as f64;
        if mean >= 0.55 {
            windows.push((i, mean));
        }
    }
    windows.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let (best_start, best_mean) = windows.first().copied()?;
    let second_best = windows
        .iter()
        .skip(1)
        .find(|&&(s, _)| s.abs_diff(best_start) >= w)
        .map(|&(_, sc)| sc)
        .unwrap_or(0.0);
    if best_mean >= 0.72 && best_mean - second_best >= 0.10 {
        return first_mismatch_in_aligned(&file.lines, &search, &search_keys, best_start as isize);
    }
    None
}

fn format_cascade_conflict_diagnostic(
    cause_orig_idx: usize,
    victim_orig_idx: usize,
    cause_span: (usize, usize),
    victim_span: (usize, usize),
    inter_span: (usize, usize),
    cause_new_string: &str,
    victim_old_string: &str,
    test_buf: &str,
    path: Option<&std::path::Path>,
    workspace_root: &std::path::Path,
) -> String {
    let cause_json = cause_orig_idx.saturating_sub(1);
    let victim_json = victim_orig_idx.saturating_sub(1);

    let test_buf_norm = NormalizedFile::new(test_buf);
    let hint_block = find_closest_match_snippet_with_root(
        path,
        &test_buf_norm,
        test_buf,
        victim_old_string,
        "",
        workspace_root,
    )
    .unwrap_or_else(|| cause_new_string.trim().to_string());

    format!(
        "Overlap conflict: edits[{victim_json}] (hunk {victim_orig_idx}, lines {}-{}) overlaps edits[{cause_json}] (hunk {cause_orig_idx}, lines {}-{}, intersection {}-{}).\n{hint_block}",
        victim_span.0,
        victim_span.1,
        cause_span.0,
        cause_span.1,
        inter_span.0,
        inter_span.1,
    )
}

/// 1. `new_string` 已存在 → 直接提醒可能已应用；
/// 2. 跨文件嗅探：近期其他修改文件精确命中 → 提示是否写错路径；
/// 3. 只读定位（Tier A 唯一偏移投票 / 紧凑乱序窗口，Tier B 短块相似度 / 唯一锚点）：
///    以第一处失配行为中心展示最多 5 行真实原文，能可靠对齐列时附 `^^^`；
/// 4. 若命中区含弯引号/破折号/特殊空白等易混淆字符，附 1 行提示。
fn find_closest_match_snippet_with_root(
    path: Option<&std::path::Path>,
    file: &NormalizedFile<'_>,
    source: &str,
    old_string: &str,
    new_string: &str,
    workspace_root: &std::path::Path,
) -> Option<String> {
    let replacement = new_string.replace("\r\n", "\n");
    if replacement.trim().len() >= 20 {
        let view = source.replace("\r\n", "\n");
        if normalize_for_match(&view).contains(&normalize_for_match(&replacement)) {
            return Some(
                "new_string is already in the file, so this edit may already be applied."
                    .to_string(),
            );
        }
    }

    if let Some(target_path) = path {
        if let Some(recent_file) = crate::tools::edit_history::find_exact_match_in_recent_files(
            target_path,
            old_string,
            workspace_root,
        ) {
            let current_display = crate::pathnorm::to_display(target_path);
            let recent_display = crate::pathnorm::to_display(&recent_file);
            return Some(format!(
                "Warning: old_string was NOT found in {current_display}, but an EXACT match was found in {recent_display}!\nDid you specify the wrong file path?"
            ));
        }
    }

    let diag = locate_mismatch_diagnostic(file, old_string)?;
    let (shown, from, to) = format_mismatch_window(&file.lines, &diag);
    if shown.is_empty() {
        return None;
    }
    let confusable = file.lines[from..to]
        .iter()
        .any(|l| has_unicode_confusable(l))
        || has_unicode_confusable(old_string);
    let note = if confusable {
        "\n\nNote: this region contains Unicode typography/whitespace characters (smart quotes, dashes, or special spaces)."
    } else {
        ""
    };
    Some(format!(
        "Current file content near old_string:\n{shown}{note}"
    ))
}

/// Metadata captured with a snapshot: preserves mode and refuses hard-linked /
/// non-regular targets before any write.
#[derive(Debug, Clone)]
struct EditFileStat {
    permissions: std::fs::Permissions,
    is_file: bool,
    nlink: u64,
    /// Unix owner. Atomic replace creates a temp owned by this process; if the
    /// target is owned by someone else we refuse rather than silently chown it.
    #[cfg_attr(not(unix), allow(dead_code))]
    owner: Option<u32>,
}

#[derive(Debug, Clone)]
struct EditSnapshot {
    canonical: PathBuf,
    bytes: Vec<u8>,
    text: String,
    encoding: crate::tools::encoding::FileEncoding,
    stat: EditFileStat,
}

fn file_nlink(meta: &std::fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.nlink()
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        1
    }
}

fn file_owner(meta: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(meta.uid())
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

/// Reject a path that resolved through a symlink/junction to an out-of-workspace
/// or sensitive target. `canonical == lexical` (the normal no-symlink case) is
/// always allowed: the approval gate classified that same explicit path.
fn validate_resolved_target(resolved: &Path, canonical: &Path, cwd: &Path) -> Result<(), String> {
    let lexical = crate::pathnorm::lexical_normalize(resolved);
    if crate::pathnorm::path_case_key(&lexical) == crate::pathnorm::path_case_key(canonical) {
        return Ok(());
    }
    let inside = crate::tools::write_approval::path_in_workspace(&canonical.to_string_lossy(), cwd);
    let sensitive = crate::tools::path_is_sensitive(canonical);
    // Platform aliases make an explicit in-workspace path differ from its
    // canonical form even when no user-created link exists: macOS resolves
    // `/var/...` to `/private/var/...`, and Windows may expand an 8.3 short
    // name (`RUNNER~1`) to the long user name. If the exact path the approval
    // gate classified was already sensitive and the final component is a real
    // file (not a symlink), allow it; only a final-component link is a
    // redirect. A parent junction still has to resolve inside the workspace.
    let lexical_sensitive = crate::tools::path_is_sensitive(&lexical);
    let final_is_symlink = std::fs::symlink_metadata(resolved)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false);
    if inside && lexical_sensitive && !final_is_symlink {
        return Ok(());
    }
    if inside && !sensitive {
        return Ok(());
    }
    Err(format!(
        "edit: {} resolves through a symlink/junction to {} ({}). \
         Use the explicit target path so approval can classify it. \
         The file was NOT modified.",
        crate::pathnorm::to_display(resolved),
        crate::pathnorm::to_display(canonical),
        if sensitive {
            "sensitive target"
        } else {
            "outside the workspace"
        }
    ))
}

/// Read + decode one stable snapshot. If the file changes between `stat` and
/// `read` (same-length in-place rewrite is not detectable here, but the content
/// comparison before write is), retry once and then fail closed.
async fn read_edit_snapshot(
    path: &Path,
    raw_path: &str,
    cwd: &Path,
) -> Result<EditSnapshot, String> {
    for attempt in 0..2 {
        let meta = match tokio::fs::metadata(path).await {
            Ok(meta) => meta,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::NotFound {
                    return Err(format_path_not_found("edit", raw_path, path, cwd));
                }
                return Err(format!(
                    "edit: cannot read {}: {e}",
                    crate::pathnorm::to_display(path)
                ));
            }
        };
        if !meta.is_file() {
            return Err(format!(
                "edit: {} is not a regular file; refusing to edit it.",
                crate::pathnorm::to_display(path)
            ));
        }
        let nlink = file_nlink(&meta);
        if nlink > 1 {
            return Err(format!(
                "edit: {} has {nlink} hard links; refusing to edit it in place. \
                 Copy it to a standalone file first (the file was NOT modified).",
                crate::pathnorm::to_display(path)
            ));
        }
        // Validate the FINAL target BEFORE reading its bytes. This is the
        // approval → snapshot TOCTOU guard: a benign in-workspace name swapped
        // to a symlink/junction must not silently read/write an outside or
        // sensitive file that the gate never classified.
        let canonical_before =
            crate::pathnorm::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        validate_resolved_target(path, &canonical_before, cwd)?;
        let bytes = match tokio::fs::read(path).await {
            Ok(bytes) => bytes,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::NotFound {
                    return Err(format_path_not_found("edit", raw_path, path, cwd));
                }
                return Err(format!(
                    "edit: cannot read {}: {e}",
                    crate::pathnorm::to_display(path)
                ));
            }
        };
        let after = match tokio::fs::metadata(path).await {
            Ok(meta) => meta,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::NotFound {
                    return Err(format_path_not_found("edit", raw_path, path, cwd));
                }
                return Err(format!(
                    "edit: cannot re-read metadata for {}: {e}",
                    crate::pathnorm::to_display(path)
                ));
            }
        };
        if after.len() != bytes.len() as u64 {
            if attempt == 0 {
                continue;
            }
            return Err(format!(
                "edit: {} changed while being read; retry the edit.",
                crate::pathnorm::to_display(path)
            ));
        }
        let canonical = crate::pathnorm::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if crate::pathnorm::path_case_key(&canonical)
            != crate::pathnorm::path_case_key(&canonical_before)
        {
            if attempt == 0 {
                continue;
            }
            return Err(format!(
                "edit: {} changed identity while being read; retry the edit.",
                crate::pathnorm::to_display(path)
            ));
        }
        validate_resolved_target(path, &canonical, cwd)?;
        let decoded = match crate::tools::encoding::decode_for_edit(path, &bytes) {
            Some(decoded) => decoded,
            None => {
                return Err(format!(
                    "edit: cannot read {} as UTF-8 or a supported legacy text encoding \
                     (GBK/GB18030). Convert it to UTF-8 first. The file was NOT modified.",
                    crate::pathnorm::to_display(path)
                ))
            }
        };
        let stat = EditFileStat {
            permissions: after.permissions(),
            is_file: after.is_file(),
            nlink: file_nlink(&after),
            owner: file_owner(&after),
        };
        return Ok(EditSnapshot {
            canonical,
            bytes,
            text: decoded.text,
            encoding: decoded.encoding,
            stat,
        });
    }
    Err("edit: file changed while being read; retry the edit.".to_string())
}

/// Write to a same-directory temp file, fsync, preserve mode, then atomically
/// replace the target. Readers see either the old or the new file, never a
/// half-written one. Windows sharing violations are retried (25..400 ms).
fn atomic_replace(path: &Path, bytes: &[u8], stat: &EditFileStat) -> Result<(), String> {
    if !stat.is_file {
        return Err(format!(
            "edit: {} is not a regular file; refusing to edit it.",
            crate::pathnorm::to_display(path)
        ));
    }
    if stat.nlink > 1 {
        return Err(format!(
            "edit: {} has {} hard links; refusing to replace it atomically.",
            crate::pathnorm::to_display(path),
            stat.nlink
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if stat.permissions.mode() & 0o222 == 0 {
            return Err(format!(
                "edit: {} is read-only; the file was NOT modified.",
                crate::pathnorm::to_display(path)
            ));
        }
    }
    #[cfg(windows)]
    if stat.permissions.readonly() {
        return Err(format!(
            "edit: {} is read-only; the file was NOT modified.",
            crate::pathnorm::to_display(path)
        ));
    }
    let parent = path.parent().ok_or_else(|| {
        format!(
            "edit: {} has no parent directory; the file was NOT modified.",
            crate::pathnorm::to_display(path)
        )
    })?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|e| {
        format!(
            "edit: cannot create a temporary file next to {}: {e}. The file was NOT modified.",
            crate::pathnorm::to_display(path)
        )
    })?;
    #[cfg(unix)]
    if let Some(owner) = stat.owner {
        use std::os::unix::fs::MetadataExt;
        if let Ok(temp_meta) = tmp.as_file().metadata() {
            if temp_meta.uid() != owner {
                return Err(format!(
                    "edit: {} is owned by uid {owner}, but this process runs as uid {}; \
                     refusing to change ownership. The file was NOT modified.",
                    crate::pathnorm::to_display(path),
                    temp_meta.uid()
                ));
            }
        }
    }
    tmp.write_all(bytes).map_err(|e| {
        format!(
            "edit: cannot write the temporary file for {}: {e}. The file was NOT modified.",
            crate::pathnorm::to_display(path)
        )
    })?;
    tmp.as_file_mut().sync_all().map_err(|e| {
        format!(
            "edit: cannot fsync the temporary file for {}: {e}. The file was NOT modified.",
            crate::pathnorm::to_display(path)
        )
    })?;
    tmp.as_file()
        .set_permissions(stat.permissions.clone())
        .map_err(|e| {
            format!(
                "edit: cannot preserve permissions for {}: {e}. The file was NOT modified.",
                crate::pathnorm::to_display(path)
            )
        })?;
    persist_with_retries(tmp, path)?;
    fsync_parent(parent)?;
    Ok(())
}

fn persist_with_retries(mut tmp: tempfile::NamedTempFile, path: &Path) -> Result<(), String> {
    const RETRY_DELAYS_MS: [u64; 5] = [25, 50, 100, 200, 400];
    let mut last = String::new();
    for (attempt, delay) in RETRY_DELAYS_MS.iter().enumerate() {
        match tmp.persist(path) {
            Ok(_) => return Ok(()),
            Err(error) => {
                last = error.error.to_string();
                tmp = error.file;
                if attempt + 1 < RETRY_DELAYS_MS.len() {
                    std::thread::sleep(Duration::from_millis(*delay));
                }
            }
        }
    }
    Err(format!(
        "edit: failed to replace {} atomically: {last}. The file was NOT modified.",
        crate::pathnorm::to_display(path)
    ))
}

#[cfg(unix)]
fn fsync_parent(parent: &Path) -> Result<(), String> {
    use std::fs::File;
    File::open(parent)
        .and_then(|file| file.sync_all())
        .map_err(|e| format!("edit: failed to fsync {}: {e}", parent.display()))
}

#[cfg(not(unix))]
fn fsync_parent(_parent: &Path) -> Result<(), String> {
    Ok(())
}

const EDIT_LOCK_TIMEOUT: Duration = Duration::from_secs(10);
const EDIT_LOCK_RETRY: Duration = Duration::from_millis(25);

static EDIT_LOCKS: LazyLock<StdMutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(|| StdMutex::new(HashMap::new()));

/// Holds BOTH the in-process per-path mutex and the cross-process sidecar lock.
/// Dropping it releases the OS lock first, then the in-process guard.
pub struct EditLockGuard {
    _os: EditOsLock,
    _in_process: OwnedMutexGuard<()>,
}

struct EditOsLock {
    file: std::fs::File,
}

impl Drop for EditOsLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.file);
    }
}

/// Canonicalize a target write path (even before the file exists, via its deepest
/// existing ancestor) off the async worker and return its shared lock key.
pub(crate) async fn lock_key_for_write_path(path: PathBuf) -> String {
    tokio::task::spawn_blocking(move || {
        let normalized = crate::pathnorm::lexical_normalize(&path);
        if let Ok(canonical) = std::fs::canonicalize(&normalized) {
            return crate::pathnorm::path_case_key(&canonical);
        }
        let mut cursor = normalized.as_path();
        let mut suffix_parts = Vec::new();
        while !cursor.exists() {
            let Some(name) = cursor.file_name() else {
                break;
            };
            suffix_parts.push(name.to_os_string());
            let Some(parent) = cursor.parent() else {
                break;
            };
            cursor = parent;
        }
        let mut resolved = std::fs::canonicalize(cursor).unwrap_or_else(|_| cursor.to_path_buf());
        for part in suffix_parts.into_iter().rev() {
            resolved.push(part);
        }
        crate::pathnorm::path_case_key(&resolved)
    })
    .await
    .unwrap_or_default()
}

/// Public same-path async write lock shared by `edit`, `write`, and any future file-mutating tool or task.
pub async fn acquire_path_write_lock(
    path: PathBuf,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<EditLockGuard, String> {
    let key = lock_key_for_write_path(path).await;
    acquire_edit_lock(&key, cancel).await
}

pub(crate) async fn acquire_edit_lock(
    key: &str,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<EditLockGuard, String> {
    let mutex = {
        let mut map = EDIT_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 1024 {
            map.retain(|_, weak| weak.strong_count() > 0);
        }
        match map.get(key).and_then(Weak::upgrade) {
            Some(mutex) => mutex,
            None => {
                let mutex = Arc::new(tokio::sync::Mutex::new(()));
                map.insert(key.to_string(), Arc::downgrade(&mutex));
                mutex
            }
        }
    };
    let in_process = tokio::select! {
        guard = mutex.lock_owned() => guard,
        _ = cancel.cancelled() => {
            return Err(
                "edit: cancelled while waiting for the file lock. The file was NOT modified."
                    .to_string(),
            )
        }
        _ = tokio::time::sleep(EDIT_LOCK_TIMEOUT) => {
            return Err(
                "edit: timed out waiting for the file lock. The file was NOT modified."
                    .to_string(),
            )
        }
    };
    let os = acquire_os_lock(key, cancel).await?;
    Ok(EditLockGuard {
        _os: os,
        _in_process: in_process,
    })
}

async fn acquire_os_lock(
    key: &str,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<EditOsLock, String> {
    let key_owned = key.to_string();
    let (path, file) = tokio::task::spawn_blocking(move || {
        let path = edit_lock_path(&key_owned)?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|e| {
                format!(
                    "edit: cannot open the file lock {}: {e}. The file was NOT modified.",
                    path.display()
                )
            })?;
        Ok::<_, String>((path, file))
    })
    .await
    .map_err(|e| format!("edit: lock init task failed: {e}"))??;
    let file = Arc::new(file);
    let deadline = std::time::Instant::now() + EDIT_LOCK_TIMEOUT;
    loop {
        let try_file = Arc::clone(&file);
        let try_res =
            tokio::task::spawn_blocking(move || fs2::FileExt::try_lock_exclusive(&*try_file))
                .await
                .map_err(|e| format!("edit: lock task failed: {e}"))?;
        match try_res {
            Ok(()) => {
                let raw_file = Arc::try_unwrap(file)
                    .or_else(|shared| shared.try_clone())
                    .map_err(|e| format!("edit: lock handle duplicate failed: {e}"))?;
                return Ok(EditOsLock { file: raw_file });
            }
            Err(e) if is_lock_contended(&e) => {
                if std::time::Instant::now() >= deadline {
                    return Err(
                        "edit: timed out waiting for the cross-process file lock. The file was NOT modified."
                            .to_string(),
                    );
                }
                tokio::select! {
                    _ = tokio::time::sleep(EDIT_LOCK_RETRY) => {}
                    _ = cancel.cancelled() => {
                        return Err(
                            "edit: cancelled while waiting for the cross-process file lock. The file was NOT modified."
                                .to_string(),
                        )
                    }
                }
            }
            Err(e) => {
                return Err(format!(
                    "edit: cannot lock {}: {e}. The file was NOT modified.",
                    path.display()
                ))
            }
        }
    }
}

fn is_lock_contended(error: &std::io::Error) -> bool {
    if error.kind() == std::io::ErrorKind::WouldBlock {
        return true;
    }
    #[cfg(windows)]
    {
        // LockFileEx reports contention as ERROR_LOCK_VIOLATION (33), which the
        // std error kind does not map to WouldBlock.
        error.raw_os_error() == Some(33)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn edit_lock_path(key: &str) -> Result<PathBuf, String> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    let dir = std::env::temp_dir().join("jeikcode-edit-locks");
    std::fs::create_dir_all(&dir).map_err(|e| {
        format!(
            "edit: cannot create the file lock directory {}: {e}. The file was NOT modified.",
            dir.display()
        )
    })?;
    Ok(dir.join(format!("{:016x}.lock", hasher.finish())))
}

#[cfg(test)]
fn find_closest_match_snippet(
    path: Option<&Path>,
    file: &NormalizedFile<'_>,
    old_string: &str,
) -> Option<String> {
    let source = file.lines.join("\n");
    find_closest_match_snippet_with_root(path, file, &source, old_string, "", Path::new(""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn raw_edit_adapter_rejects_truncated_envelopes_without_writing() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "a\nb\n").unwrap();
        for raw in [
            r#"{"path":"a.rs","edits":[{"old_string":"a","new_string":"changed"},{"old_string":"b","new_string":"cut"#,
            r#"{"path":"a.rs","edits":[{"old_string":"a","new_string":"changed"},{"old_string":"b","new_string":"cut"}"#,
            r#"{"path":"a.rs","edits":[{"old_string":"a","new_string":"changed"}]"#,
            r#"{"path":"a.rs","edits":"[{\"old_string\":\"a\",\"new_string\":\"changed\"}]","hunk":{"old_string":"b","new_string":"cut"#,
            r#"[{"old_string":"a","new_string":"changed"},{"old_string":"b","new_string":"cut"#,
            r#"{'path':'a.rs','edits':[{'old_string':'a','new_string':'changed'},{'old_string':'b','new_string':'cut"#,
        ] {
            for name in ["edit", "edit_file"] {
                let repaired = crate::tools::repair::repair_tool_args(name, raw);
                assert_eq!(repaired, raw, "{name}: {raw}");
                assert!(serde_json::from_str::<Args>(&repaired).is_err());
                let result = EditFileTool.execute(&repaired, &ctx(d.path())).await;
                assert!(result.is_error, "{}", result.content);
                assert_eq!(
                    std::fs::read_to_string(d.path().join("a.rs")).unwrap(),
                    "a\nb\n"
                );
            }
        }
    }

    #[test]
    fn raw_edit_adapter_preserves_complete_malformed_hunks() {
        let raw =
            r#"{'path':'a.rs','edits':[{'old_string':'a','new_string':'can\'t // literal',},],}"#;
        let repaired = crate::tools::repair::repair_tool_args("edit", raw);
        let args: Args = serde_json::from_str(&repaired).unwrap();
        assert_eq!(args.edits.len(), 1);
        assert_eq!(args.edits[0].new_string, "can't // literal");
    }
    use jeikcode_kernel::tool::ToolContext;
    use tokio_util::sync::CancellationToken;

    fn ctx(dir: &std::path::Path) -> ToolContext {
        ToolContext {
            working_dir: dir.to_path_buf(),
            cancel: CancellationToken::new(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            requester: None,
        }
    }

    #[tokio::test]
    async fn accepts_legacy_file_path_alias() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("alias.txt"), "alpha\n").unwrap();
        let r = EditFileTool
            .execute(
                r#"{"file_path":"alias.txt","old_string":"alpha","new_string":"beta"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("alias.txt")).unwrap(),
            "beta\n"
        );
    }

    #[tokio::test]
    async fn gbk_file_edits_in_place_and_stays_gbk() {
        // A GBK/GB18030-encoded file (common on Chinese Windows) must be editable
        // directly — matched in UTF-8 space, then written back in its ORIGINAL encoding,
        // never silently converted to UTF-8.
        let d = tempfile::tempdir().unwrap();
        let (gbk, _, had_err) = encoding_rs::GB18030.encode("第一行\n第二行\n第三行\n");
        assert!(!had_err);
        std::fs::write(d.path().join("notes.txt"), &gbk[..]).unwrap();

        let r = EditFileTool
            .execute(
                r#"{"path":"notes.txt","old_string":"第二行","new_string":"改过的第二行"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);

        let on_disk = std::fs::read(d.path().join("notes.txt")).unwrap();
        // Still GBK: the Chinese bytes are not valid UTF-8, and decode as GB18030.
        assert!(
            std::str::from_utf8(&on_disk).is_err(),
            "file must stay GBK, not be converted to UTF-8"
        );
        let (decoded, _, had_err) = encoding_rs::GB18030.decode(&on_disk);
        assert!(!had_err);
        assert_eq!(decoded, "第一行\n改过的第二行\n第三行\n");
    }

    #[tokio::test]
    async fn ambiguous_non_utf8_file_is_refused_and_left_untouched() {
        // A non-UTF-8 file that does not losslessly round-trip as GB18030 (here a stray
        // 0x80 byte) must be refused rather than corrupted — the file stays byte-identical.
        let d = tempfile::tempdir().unwrap();
        let mut bytes = b"plain text\n".to_vec();
        bytes.push(0x80);
        bytes.extend_from_slice(b"\n");
        std::fs::write(d.path().join("weird.txt"), &bytes).unwrap();

        let r = EditFileTool
            .execute(
                r#"{"path":"weird.txt","old_string":"plain","new_string":"changed"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r.is_error, "{}", r.content);
        assert!(r.content.contains("UTF-8"), "{}", r.content);
        assert_eq!(
            std::fs::read(d.path().join("weird.txt")).unwrap(),
            bytes,
            "refused edit must leave the file byte-identical"
        );
    }

    #[tokio::test]
    async fn unique_replace_succeeds() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "fn main() {\n    let x = 1;\n}\n").unwrap();
        let r = EditFileTool
            .execute(
                r#"{"path":"a.rs","old_string":"let x = 1;","new_string":"let x = 2;"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("-    let x = 1;"), "{}", r.content);
        assert!(r.content.contains("+    let x = 2;"), "{}", r.content);
        let on_disk = std::fs::read_to_string(d.path().join("a.rs")).unwrap();
        assert!(on_disk.contains("let x = 2;"), "{on_disk}");
    }

    #[tokio::test]
    async fn edits_array_applies_two_hunks_transactionally() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("a.rs"),
            "fn a() { 1 }\nfn b() { 2 }\nfn c() { 3 }\n",
        )
        .unwrap();
        let ok = EditFileTool
            .execute(
                r#"{"path":"a.rs","edits":[{"old_string":"fn a() { 1 }","new_string":"fn a() { 10 }"},{"old_string":"fn c() { 3 }","new_string":"fn c() { 30 }"}]}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!ok.is_error, "{}", ok.content);
        let on_disk = std::fs::read_to_string(d.path().join("a.rs")).unwrap();
        assert_eq!(on_disk, "fn a() { 10 }\nfn b() { 2 }\nfn c() { 30 }\n");

        let fail = EditFileTool
            .execute(
                r#"{"path":"a.rs","edits":[{"old_string":"fn a() { 10 }","new_string":"fn a() { 11 }"},{"old_string":"missing","new_string":"x"}]}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(fail.is_error, "{}", fail.content);
        assert!(
            fail.content
                .contains("Partially applied: 1/2 hunks succeeded. The file WAS modified."),
            "{}",
            fail.content
        );
        assert!(
            fail.content.contains("Applied: edits[0]"),
            "{}",
            fail.content
        );
        assert!(
            fail.content.contains("Failed: edits[1]"),
            "{}",
            fail.content
        );
        let still = std::fs::read_to_string(d.path().join("a.rs")).unwrap();
        assert_eq!(still, "fn a() { 11 }\nfn b() { 2 }\nfn c() { 30 }\n");
    }

    #[tokio::test]
    async fn javadoc_wrapping_matches_single_line_comment() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("Coupon.java"),
            "public class Coupon {\n    /** 创建时间 */\n    private LocalDateTime createTime;\n}\n",
        )
        .unwrap();
        let args = serde_json::json!({
            "path": "Coupon.java",
            "old_string": "    /**\n     * 创建时间\n     */\n    private LocalDateTime createTime;",
            "new_string": "    /**\n     * 创建时间\n     */\n    private LocalDateTime createTime;\n\n    /** 过期提前预警天数 */\n    private Integer expireWarningDays;"
        });
        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(!r.is_error, "javadoc wrap must match: {}", r.content);
        let on_disk = std::fs::read_to_string(d.path().join("Coupon.java")).unwrap();
        assert!(on_disk.contains("expireWarningDays"), "{on_disk}");
        assert!(
            on_disk.contains("createTime"),
            "must keep existing field: {on_disk}"
        );
    }

    #[tokio::test]
    async fn hallucinated_annotation_does_not_clobber_other_field() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("Coupon.java"),
            "public class Coupon {\n    /** 创建时间 */\n    private LocalDateTime createTime;\n\n    /** 过期提前预警天数 (默认3天) */\n    private Integer expireWarningDays;\n}\n",
        )
        .unwrap();
        let args = serde_json::json!({
            "path": "Coupon.java",
            "old_string": "    /**\n     * 创建时间\n     */\n    @TableField(\"create_time\")\n    private LocalDateTime createTime;\n}",
            "new_string": "    /**\n     * 过期提前预警天数 (默认为3天)\n     */\n    @TableField(\"expire_warning_days\")\n    private Integer expireWarningDays;\n}"
        });
        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(
            r.is_error,
            "must refuse a structurally different old_string: {}",
            r.content
        );
        assert!(
            r.content.contains("Could not find old_string"),
            "{}",
            r.content
        );
        let on_disk = std::fs::read_to_string(d.path().join("Coupon.java")).unwrap();
        assert!(
            on_disk.contains("createTime"),
            "createTime must survive: {on_disk}"
        );
        assert!(
            on_disk.matches("expireWarningDays").count() == 1,
            "must not duplicate expireWarningDays: {on_disk}"
        );
    }

    #[test]
    fn compact_diff_is_unified_with_line_numbers() {
        // Whole-file old vs new; a real diff must produce a `@@` hunk header whose
        // new-side start reflects the changed line's position in the file.
        let old = "fn main() {\n    let x = 1;\n}\n";
        let new = "fn main() {\n    let x = 2;\n}\n";
        let diff = build_compact_diff(old, new, None);
        assert!(
            diff.contains("@@"),
            "must be a unified diff with a hunk header: {diff}"
        );
        assert!(
            diff.contains("-    let x = 1;"),
            "removed line present: {diff}"
        );
        assert!(
            diff.contains("+    let x = 2;"),
            "added line present: {diff}"
        );
        // The change is on file line 2, which falls within lines 1-3 shown in the hunk header.
        assert!(
            diff.contains("@@ -1,3 +1,3 @@"),
            "hunk header shows lines 1-3: {diff}"
        );
    }

    #[test]
    fn compact_diff_caps_huge_diffs() {
        let old = String::new();
        let new: String = (0..200).map(|i| format!("line {i}\n")).collect();
        let diff = build_compact_diff(&old, &new, None);
        assert!(
            diff.lines().count() <= 61,
            "capped: {} lines",
            diff.lines().count()
        );
        assert!(
            diff.contains("more diff lines"),
            "shows a truncation note: {diff}"
        );
    }

    #[tokio::test]
    async fn ambiguous_match_refuses() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "dup\ndup\n").unwrap();
        let r = EditFileTool
            .execute(
                r#"{"path":"a.txt","old_string":"dup","new_string":"x"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r.is_error, "{}", r.content);
        assert!(
            r.content.contains("appears 2 times at lines 1, 2."),
            "{}",
            r.content
        );
        assert!(!r.content.contains("Matches:"), "{}", r.content);
        assert!(!r.content.contains("```````"), "{}", r.content);
        assert!(r.content.contains("occurrence=1..2"), "{}", r.content);
        assert!(r.content.contains("replace_all=true"), "{}", r.content);
        // file unchanged
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.txt")).unwrap(),
            "dup\ndup\n"
        );
    }

    #[tokio::test]
    async fn identical_hunk_is_skipped_without_failing_the_batch() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "fn a() { 1 }\nfn b() { 2 }\n").unwrap();
        let args = serde_json::json!({
            "path": "a.rs",
            "edits": [
                {"old_string": "fn a() { 1 }", "new_string": "fn a() { 1 }"},
                {"old_string": "fn b() { 2 }", "new_string": "fn b() { 20 }"}
            ]
        });
        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(
            !r.is_error,
            "identical hunk must skip, not fail: {}",
            r.content
        );
        assert!(
            r.content
                .contains("skipped hunks: edits[0] (identical old/new)"),
            "{}",
            r.content
        );
        assert!(!r.content.contains("skipped hunks: 1"), "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.rs")).unwrap(),
            "fn a() { 1 }\nfn b() { 20 }\n"
        );
    }

    #[tokio::test]
    async fn partial_apply_skipped_hunk_uses_zero_based_edits_index() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("a.rs");
        std::fs::write(
            &path,
            "fn a() { 1 }\nfn b() { 2 }\nfn c() { 3 }\nfn d() { 4 }\n",
        )
        .unwrap();
        let args = serde_json::json!({
            "path": "a.rs",
            "edits": [
                {"old_string": "fn a() { 1 }", "new_string": "fn a() { 10 }"},
                {"old_string": "fn missing() { 99 }", "new_string": "fn missing() { 100 }"},
                {"old_string": "fn c() { 3 }", "new_string": "fn c() { 3 }"},
                {"old_string": "fn d() { 4 }", "new_string": "fn d() { 40 }"}
            ]
        });
        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(r.is_error, "{}", r.content);
        assert!(r.content.contains("Applied: edits[0, 3]"), "{}", r.content);
        assert!(r.content.contains("Failed: edits[1]"), "{}", r.content);
        assert!(
            r.content
                .contains("skipped hunks: edits[2] (identical old/new)"),
            "{}",
            r.content
        );
        assert!(!r.content.contains("skipped hunks: 3"), "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "fn a() { 10 }\nfn b() { 2 }\nfn c() { 3 }\nfn d() { 40 }\n"
        );
    }

    #[tokio::test]
    async fn all_identical_hunks_leave_file_untouched() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "fn a() { 1 }\n").unwrap();
        let args = serde_json::json!({
            "path": "a.rs",
            "edits": [
                {"old_string": "fn a() { 1 }", "new_string": "fn a() { 1 }"}
            ]
        });
        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(
            !r.is_error,
            "noop batch should not be an error: {}",
            r.content
        );
        assert!(r.content.contains("not modified"), "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.rs")).unwrap(),
            "fn a() { 1 }\n"
        );
    }

    #[tokio::test]
    async fn occurrence_selects_the_nth_match() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "dup\nkeep\ndup\n").unwrap();
        let args = serde_json::json!({
            "path": "a.rs",
            "edits": [
                {"old_string": "dup", "new_string": "second", "occurrence": 2}
            ]
        });
        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.rs")).unwrap(),
            "dup\nkeep\nsecond\n"
        );
    }

    #[tokio::test]
    async fn replace_all_handles_duplicates() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "dup\ndup\ndup\n").unwrap();
        let r = EditFileTool
            .execute(
                r#"{"path":"a.txt","old_string":"dup","new_string":"x","replace_all":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("3 replacements"), "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.txt")).unwrap(),
            "x\nx\nx\n"
        );
    }

    /// 顶层 `replace_all` 只能用于便捷形；与 `edits[]` 混用必须响亮报错，
    /// 而不是静默按 hunk 级 false 处理（那会把“全替换”变成只替换第一处）。
    #[tokio::test]
    async fn top_level_replace_all_with_edits_array_is_rejected() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "dup\ndup\n").unwrap();
        let args = serde_json::json!({
            "path": "a.txt",
            "replace_all": true,
            "edits": [{"old_string": "dup", "new_string": "x"}]
        });
        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(r.is_error, "{}", r.content);
        assert!(r.content.contains("per-hunk"), "{}", r.content);
        // 拒绝必须发生在写盘之前。
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.txt")).unwrap(),
            "dup\ndup\n"
        );
    }

    /// 支持的写法：`replace_all` 放进 hunk。
    #[tokio::test]
    async fn hunk_level_replace_all_still_works() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "dup\ndup\n").unwrap();
        let args = serde_json::json!({
            "path": "a.txt",
            "edits": [{"old_string": "dup", "new_string": "x", "replace_all": true}]
        });
        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.txt")).unwrap(),
            "x\nx\n"
        );
    }

    /// 便捷形（无 edits[]）的顶层 `replace_all` 照旧生效：零行为回归。
    #[tokio::test]
    async fn convenience_form_keeps_top_level_replace_all() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "dup\ndup\n").unwrap();
        let args = serde_json::json!({
            "path": "a.txt",
            "old_string": "dup",
            "new_string": "x",
            "replace_all": true
        });
        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.txt")).unwrap(),
            "x\nx\n"
        );
    }

    /// `replace_all` 优先于 `occurrence`（已文档化在 schema 描述里）：同时给出时忽略定位。
    #[tokio::test]
    async fn replace_all_takes_precedence_over_occurrence() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "dup\ndup\ndup\n").unwrap();
        let args = serde_json::json!({
            "path": "a.txt",
            "edits": [{"old_string": "dup", "new_string": "x", "replace_all": true, "occurrence": 2}]
        });
        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.txt")).unwrap(),
            "x\nx\nx\n"
        );
    }

    /// 缺字段时报错必须点名 `edits[N]`（模型一次重试命中）；
    /// 且校验必须发生在写盘之前（不能写一半）。
    #[tokio::test]
    async fn missing_old_string_names_the_hunk_index() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "hello\n").unwrap();
        let args = serde_json::json!({
            "path": "a.txt",
            "edits": [
                {"old_string": "hello", "new_string": "world"},
                {"new_string": "新增"}
            ]
        });
        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(r.is_error, "{}", r.content);
        assert!(r.content.contains("edits[1]"), "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.txt")).unwrap(),
            "hello\n"
        );
    }

    #[tokio::test]
    async fn missing_string_errors_and_keeps_file() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "hello\n").unwrap();
        let r = EditFileTool
            .execute(
                r#"{"path":"a.txt","old_string":"absent","new_string":"x"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r.is_error, "{}", r.content);
        assert!(
            r.content.contains("Could not find old_string"),
            "{}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.txt")).unwrap(),
            "hello\n"
        );
    }

    #[tokio::test]
    async fn edit_is_risky() {
        assert_eq!(EditFileTool.risk("{}"), RiskLevel::Risky);
    }

    // A CRLF (Windows) file edited with a multi-line `old_string` whose line break is
    // `\n` — which is exactly what read shows the model, because read does
    // `text.lines()` and strips the `\r`. The edit must still succeed, and the file must
    // stay CRLF (no mixed line endings introduced).
    #[tokio::test]
    async fn crlf_file_matches_lf_oldstring_and_preserves_crlf() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("router.js"),
            "  path: '/help',\r\n  next: 1,\r\n",
        )
        .unwrap();
        let r = EditFileTool
            .execute(
                r#"{"path":"router.js","old_string":"  path: '/help',\n  next: 1,","new_string":"  path: '/proxyCase',\n  next: 1,"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            !r.is_error,
            "CRLF file must match an LF old_string: {}",
            r.content
        );
        let on_disk = std::fs::read_to_string(d.path().join("router.js")).unwrap();
        assert_eq!(
            on_disk, "  path: '/proxyCase',\r\n  next: 1,\r\n",
            "must stay CRLF: {on_disk:?}"
        );
    }

    // A literal match must write new_string VERBATIM — never coerce its line endings.
    // Here a mostly-LF file has one stray CRLF line; editing an LF region must NOT force
    // the replacement to CRLF (that would inject mixed endings, the opposite of intent).
    #[tokio::test]
    async fn literal_match_writes_new_verbatim_no_crlf_injection() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("m.txt"), "head\r\nalpha\nbeta\n").unwrap();
        let r = EditFileTool
            .execute(
                r#"{"path":"m.txt","old_string":"alpha\nbeta","new_string":"alpha\nBETA"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        // The edited LF region stays LF; the unrelated CRLF line is untouched.
        assert_eq!(
            std::fs::read_to_string(d.path().join("m.txt")).unwrap(),
            "head\r\nalpha\nBETA\n"
        );
    }

    // old_string and new_string that differ ONLY by line-ending form collapse to the
    // same bytes after normalization → a no-op; it must be refused, not reported as a
    // successful edit.
    #[tokio::test]
    async fn eol_only_difference_is_rejected_as_noop() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("c.txt"), "a\r\nb\r\n").unwrap();
        let r = EditFileTool
            .execute(
                r#"{"path":"c.txt","old_string":"a\nb","new_string":"a\r\nb"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r.is_error, "a no-op edit must be refused: {}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("c.txt")).unwrap(),
            "a\r\nb\r\n",
            "unchanged"
        );
    }

    #[tokio::test]
    async fn empty_old_string_is_rejected() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "abc").unwrap();
        let r = EditFileTool
            .execute(
                r#"{"path":"a.txt","old_string":"","new_string":"X","replace_all":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r.is_error,
            "empty old_string must be refused (would insert everywhere): {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.txt")).unwrap(),
            "abc",
            "unchanged"
        );
    }

    #[tokio::test]
    async fn lf_file_is_unaffected_by_eol_tolerance() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "let x = 1;\nlet y = 2;\n").unwrap();
        let r = EditFileTool
            .execute(
                r#"{"path":"a.rs","old_string":"let x = 1;\nlet y = 2;","new_string":"let x = 9;\nlet y = 2;"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.rs")).unwrap(),
            "let x = 9;\nlet y = 2;\n"
        );
    }

    // The reported "改不动只能写脚本" case: the file is TAB-indented but the model
    // reproduced the body with SPACE indentation (read faithfully passes the tabs;
    // the model dropped them). Exact + EOL match both fail. The whitespace-normalized
    // fuzzy fallback must match line-by-line ignoring leading whitespace, and write back
    // using the file's REAL indentation (tabs preserved).
    #[tokio::test]
    async fn fuzzy_matches_tab_vs_space_indentation_and_preserves_tabs() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("f.rs"),
            "fn f() {\n\tlet x = 1;\n\tlet y = 2;\n}\n",
        )
        .unwrap();
        let r = EditFileTool
            .execute(
                r#"{"path":"f.rs","old_string":"    let x = 1;\n    let y = 2;","new_string":"    let x = 9;\n    let y = 2;"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            !r.is_error,
            "fuzzy whitespace match must succeed: {}",
            r.content
        );
        assert!(
            r.content.contains("line-trimmed") || r.content.contains("whitespace"),
            "should report a whitespace match: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("f.rs")).unwrap(),
            "fn f() {\n\tlet x = 9;\n\tlet y = 2;\n}\n",
            "the file's tab indentation must be preserved"
        );
    }

    // A fuzzy edit on a CRLF file must NOT rewrite the whole file to LF: `lines()`
    // strips every `\r`, so without restoring the file's EOL the entire file (incl.
    // untouched lines) would be silently downgraded to LF — a whole-file corruption.
    #[tokio::test]
    async fn fuzzy_match_preserves_crlf_line_endings() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("f.rs"),
            "fn f() {\r\n\tlet x = 1;\r\n\tlet y = 2;\r\n}\r\n",
        )
        .unwrap();
        // Model copied LF text (read strips \r) with SPACE indentation.
        let r = EditFileTool
            .execute(
                r#"{"path":"f.rs","old_string":"    let x = 1;\n    let y = 2;","new_string":"    let x = 9;\n    let y = 2;"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("f.rs")).unwrap(),
            "fn f() {\r\n\tlet x = 9;\r\n\tlet y = 2;\r\n}\r\n",
            "CRLF must be preserved across the WHOLE file, not just the edited region"
        );
    }

    // Safety guard: a tiny fragment must NOT fuzzy-match (too ambiguous to be safe).
    #[tokio::test]
    async fn fuzzy_does_not_fire_for_short_fragments() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "\tx\n").unwrap();
        let r = EditFileTool
            .execute(
                r#"{"path":"a.txt","old_string":"  x","new_string":"  y"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r.is_error,
            "a short fragment must not fuzzy-match: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.txt")).unwrap(),
            "\tx\n",
            "unchanged"
        );
    }

    // Regression: indent arithmetic must count *characters*, not bytes. When the file
    // is indented with a multi-byte whitespace char (here U+3000 IDEOGRAPHIC SPACE,
    // 3 bytes / 1 char), the old byte-based `file_indent` fed into `chars().take(n)`
    // grabbed content chars into the indent prefix, producing corruption like
    // "\u{3000}x x = 99". The fix (leading_ws_chars) keeps exactly the whitespace.
    // BLOCK-ANCHOR tier: the model reproduced a multi-line block but got ONE interior
    // line slightly wrong (`let b = 20;` vs the file's `let b = 2;`) AND used spaces where
    // the file uses tabs. Exact + whitespace-normalized fuzzy both fail (fuzzy needs EVERY
    // trimmed line to match). Block-anchor matches on the first/last trimmed lines, replaces
    // the real window, and re-anchors to the file's tabs — so the model doesn't reach for sed.
    #[tokio::test]
    async fn block_anchor_matches_interior_drift_and_preserves_tabs() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("f.rs"),
            "fn f() {\n\tlet a = 1;\n\tlet b = 2;\n\tlet c = 3;\n}\n",
        )
        .unwrap();
        let r = EditFileTool
            .execute(
                r#"{"path":"f.rs","old_string":"    let a = 1;\n    let b = 20;\n    let c = 3;","new_string":"    let a = 1;\n    let b = 99;\n    let c = 3;"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "block-anchor must succeed: {}", r.content);
        assert!(
            r.content.contains("anchored block"),
            "should report an anchored match: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("f.rs")).unwrap(),
            "fn f() {\n\tlet a = 1;\n\tlet b = 99;\n\tlet c = 3;\n}\n",
            "the intended edit applies with the file's tab indentation preserved"
        );
    }

    // Guard: a block that merely SHARES its first/last line with an unrelated region (all
    // interior lines differ) must be REJECTED (< half match), not clobbered.
    #[tokio::test]
    async fn block_anchor_rejects_low_similarity_block() {
        let d = tempfile::tempdir().unwrap();
        let original = "start marker\nreal one\nreal two\nreal three\nend marker\n";
        std::fs::write(d.path().join("a.txt"), original).unwrap();
        let r = EditFileTool
            .execute(
                // first/last match, but all 3 interior lines are wrong → 2/5 < half → reject.
                r#"{"path":"a.txt","old_string":"start marker\nWRONG a\nWRONG b\nWRONG c\nend marker","new_string":"start marker\nX\nend marker"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r.is_error,
            "a low-similarity block must be refused: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.txt")).unwrap(),
            original,
            "file must be unchanged"
        );
    }

    // Guard: at-most-ONE drifted line. A 4-line block whose BOTH interior lines differ
    // (only the anchors match) must be REJECTED — a plain "≥ half" rule would have passed
    // this (2/4), clobbering an unrelated region that happens to share first/last lines.
    #[tokio::test]
    async fn block_anchor_rejects_two_drifted_interior_lines() {
        let d = tempfile::tempdir().unwrap();
        let original = "region top\n\treal one\n\treal two\nregion bottom\n";
        std::fs::write(d.path().join("a.txt"), original).unwrap();
        let r = EditFileTool
            .execute(
                // first/last match; BOTH interior lines wrong → matched 2/4 → reject.
                r#"{"path":"a.txt","old_string":"region top\nWRONG one\nWRONG two\nregion bottom","new_string":"region top\nX\nregion bottom"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r.is_error,
            "two drifted interior lines must be refused: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.txt")).unwrap(),
            original
        );
    }

    // Coverage: the OUTDENTED-line re-anchor path (`signed_relative < 0`) — a new line less
    // indented than the block's anchor (e.g. a top-level call after an indented statement).
    // The file uses tabs; the fuzzy tier matches and re-anchors, dropping indent for the
    // outdented line.
    #[tokio::test]
    async fn reanchor_handles_outdented_new_line() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("f.rs"),
            "fn f() {\n\tlet a = 1;\n\tlet b = 2;\n}\n",
        )
        .unwrap();
        let r = EditFileTool
            .execute(
                // Model copied with spaces; new_string's 2nd line is OUTDENTED to column 0.
                r#"{"path":"f.rs","old_string":"    let a = 1;\n    let b = 2;","new_string":"    let a = 1;\ndone();"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            !r.is_error,
            "outdented re-anchor must succeed: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("f.rs")).unwrap(),
            "fn f() {\n\tlet a = 1;\ndone();\n}\n",
            "the kept line stays tab-indented; the outdented line drops to column 0"
        );
    }

    // Guard: two windows share the same first/last anchors → ambiguous → refuse.
    #[tokio::test]
    async fn block_anchor_rejects_ambiguous_windows() {
        let d = tempfile::tempdir().unwrap();
        let original =
            "open block\n  middle here\nclose block\n\nopen block\n  other mid\nclose block\n";
        std::fs::write(d.path().join("a.txt"), original).unwrap();
        let r = EditFileTool
            .execute(
                r#"{"path":"a.txt","old_string":"open block\n  drifted\nclose block","new_string":"open block\n  changed\nclose block"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r.is_error,
            "ambiguous anchored windows must be refused: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.txt")).unwrap(),
            original
        );
    }

    // Guard: bare-brace anchors (`{` / `}`, < 3 trimmed chars) can't anchor a block.
    #[tokio::test]
    async fn block_anchor_ignores_short_anchors() {
        let d = tempfile::tempdir().unwrap();
        let original = "if x {\n\tfoo();\n}\n";
        std::fs::write(d.path().join("a.rs"), original).unwrap();
        let r = EditFileTool
            .execute(
                r#"{"path":"a.rs","old_string":"{\n    bar();\n}","new_string":"{\n    baz();\n}"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r.is_error,
            "short brace anchors must not fire: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.rs")).unwrap(),
            original
        );
    }

    #[tokio::test]
    async fn fuzzy_preserves_multibyte_whitespace_indentation() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("f.py"),
            "def f():\n\u{3000}x = 1\n\u{3000}y = 2\n",
        )
        .unwrap();
        // Model reproduced the body with plain-space indentation → exact match fails,
        // fuzzy path fires.
        let r = EditFileTool
            .execute(
                r#"{"path":"f.py","old_string":"    x = 1\n    y = 2","new_string":"    x = 99\n    y = 2"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "fuzzy match must succeed: {}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("f.py")).unwrap(),
            "def f():\n\u{3000}x = 99\n\u{3000}y = 2\n",
            "the file's multi-byte whitespace indent must be preserved with no content leaking into it"
        );
    }

    #[tokio::test]
    async fn token_normalized_matches_invisible_unicode_and_inline_whitespace() {
        let d = tempfile::tempdir().unwrap();
        let content = "fn calculate_total(price: f64, tax_rate: f64) -> f64 {\n    let subtotal = price * (1.0 + tax_rate);\n    subtotal.round()\n}\n";
        std::fs::write(d.path().join("calc.rs"), content).unwrap();

        // Model emits with double spaces, NBSP, zero-width space, and smart quotes
        let old_str = "let  subtotal\u{200b} =\u{00a0}price * (1.0 + tax_rate);";
        let new_str = "let subtotal = price * (1.0 + tax_rate) + 5.0;";

        let r = EditFileTool
            .execute(
                &format!(
                    r#"{{"path":"calc.rs","old_string":{},"new_string":{}}}"#,
                    serde_json::to_string(old_str).unwrap(),
                    serde_json::to_string(new_str).unwrap()
                ),
                &ctx(d.path()),
            )
            .await;
        assert!(
            !r.is_error,
            "token normalized match must succeed: {}",
            r.content
        );
        assert!(r.content.contains("token-normalized match"));
        let updated = std::fs::read_to_string(d.path().join("calc.rs")).unwrap();
        assert!(updated.contains("let subtotal = price * (1.0 + tax_rate) + 5.0;"));
    }

    #[tokio::test]
    async fn boundary_trimmed_matches_when_llm_emits_extra_context_line() {
        let d = tempfile::tempdir().unwrap();
        let content = "fn main() {\n    let a = 10;\n    let b = 20;\n    let sum = a + b;\n    println!(\"{}\", sum);\n}\n";
        std::fs::write(d.path().join("main.rs"), content).unwrap();

        // Model copied leading context line "fn main() {" and modified sum line
        let old_str = "fn main() {\n    let a = 10;\n    let b = 20;\n    let sum = a + b;";
        let new_str = "fn main() {\n    let a = 10;\n    let b = 20;\n    let sum = a * b;";

        let r = EditFileTool
            .execute(
                &format!(
                    r#"{{"path":"main.rs","old_string":{},"new_string":{}}}"#,
                    serde_json::to_string(old_str).unwrap(),
                    serde_json::to_string(new_str).unwrap()
                ),
                &ctx(d.path()),
            )
            .await;
        assert!(
            !r.is_error,
            "boundary trimmed match must succeed: {}",
            r.content
        );
        let updated = std::fs::read_to_string(d.path().join("main.rs")).unwrap();
        assert!(updated.contains("let sum = a * b;"));
    }

    #[tokio::test]
    async fn not_found_returns_closest_match_snippet() {
        let d = tempfile::tempdir().unwrap();
        let content = "pub fn perform_action() {\n    let mut state = get_state();\n    state.validate_and_commit();\n}\n";
        std::fs::write(d.path().join("act.rs"), content).unwrap();

        let r = EditFileTool
            .execute(
                r#"{"path":"act.rs","old_string":"let state = get_state();\nstate.validate_and_rollback();","new_string":"let state = get_state();"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r.is_error);
        assert!(
            r.content.contains("Could not find old_string in"),
            "{}",
            r.content
        );
        assert!(!r.content.contains("similarity"), "{}", r.content);
        assert!(!r.content.contains("Conflict found"), "{}", r.content);
    }

    #[tokio::test]
    async fn test_stripped_arrow_prefix_succeeds() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("code.rs"), "fn foo() {\n    bar();\n}\n").unwrap();
        // Model accidentally copied read output prefix "1→" and "2→"
        let args = serde_json::json!({
            "path": "code.rs",
            "edits": [
                {
                    "old_string": "1→fn foo() {\n2→    bar();",
                    "new_string": "fn foo() {\n    baz();"
                }
            ]
        });
        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("code.rs")).unwrap(),
            "fn foo() {\n    baz();\n}\n"
        );
    }

    #[test]
    fn schema_advertises_path_only() {
        let schema = EditFileTool.parameters_schema();
        assert!(schema["properties"].get("path").is_some());
        assert!(
            schema["properties"].get("file_path").is_none(),
            "legacy file_path must stay internal-only"
        );
        assert_eq!(schema["required"], serde_json::json!(["path", "edits"]));
    }

    #[test]
    fn schema_advertises_edits_as_array_only() {
        let schema = EditFileTool.parameters_schema();
        let edits = &schema["properties"]["edits"];
        assert_eq!(
            edits["type"], "array",
            "schema must not advertise string|array: {edits}"
        );
        assert!(edits.get("oneOf").is_none());
        assert!(edits.get("anyOf").is_none());
    }

    #[tokio::test]
    async fn stringified_edits_array_is_accepted() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "fn a() { 1 }\nfn b() { 2 }\n").unwrap();
        let inner = r#"[{"old_string":"fn a() { 1 }","new_string":"fn a() { 10 }"}]"#;
        let args = serde_json::json!({
            "path": "a.rs",
            "edits": inner
        })
        .to_string();
        let r = EditFileTool.execute(&args, &ctx(d.path())).await;
        assert!(
            !r.is_error,
            "stringified edits must be accepted internally: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.rs")).unwrap(),
            "fn a() { 10 }\nfn b() { 2 }\n"
        );
    }

    #[tokio::test]
    async fn stringified_edits_with_raw_newlines_is_repaired() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "let x = 1;\nlet y = 2;\n").unwrap();
        // Outer JSON is valid; the edits *string* contains a real newline inside the
        // inner JSON snippet — the common provider/model double-encoding miss.
        let inner = "[{ \"old_string\": \"let x = 1;\nlet y = 2;\", \"new_string\": \"let x = 9;\nlet y = 2;\" }]";
        let args = serde_json::json!({
            "path": "a.rs",
            "edits": inner
        })
        .to_string();
        let r = EditFileTool.execute(&args, &ctx(d.path())).await;
        assert!(
            !r.is_error,
            "repair_json must salvage inner newlines: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.rs")).unwrap(),
            "let x = 9;\nlet y = 2;\n"
        );
    }

    #[tokio::test]
    async fn stringified_edits_missing_closers_is_rejected() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "fn a() { 1 }\n").unwrap();
        let inner = r#"[{"old_string":"fn a() { 1 }","new_string":"fn a() { 10 }""#;
        let args = serde_json::json!({
            "path": "a.rs",
            "edits": inner
        })
        .to_string();
        let r = EditFileTool.execute(&args, &ctx(d.path())).await;
        assert!(
            r.is_error,
            "truncated containers must not apply: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.rs")).unwrap(),
            "fn a() { 1 }\n"
        );
    }

    #[tokio::test]
    async fn stringified_edits_truncated_new_string_is_rejected() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "fn a() { 1 }\n").unwrap();
        let inner = r#"[{"old_string":"fn a() { 1 }","new_string":"fn a() { 10"#;
        let args = serde_json::json!({
            "path": "a.rs",
            "edits": inner
        })
        .to_string();
        let r = EditFileTool.execute(&args, &ctx(d.path())).await;
        assert!(
            r.is_error,
            "truncated new_string must not write: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.rs")).unwrap(),
            "fn a() { 1 }\n",
            "file must stay untouched"
        );
    }

    #[test]
    fn deserialize_edits_rejects_incomplete_lists_and_nested_siblings() {
        for edits in [
            serde_json::json!(
                r#"[{"old_string":"a","new_string":"b"},{"old_string":"c","new_string":"cut"#
            ),
            serde_json::json!(r#"[{"old_string":"a","new_string":"b"}"#),
            serde_json::json!({
                "a": {"old_string":"a", "new_string":"b"},
                "b": r#"[{"old_string":"c","new_string":"cut"#
            }),
            serde_json::json!([
                {"old_string":"a", "new_string":"b"},
                {"old_string":"c"}
            ]),
        ] {
            let args = serde_json::json!({"path":"a.rs", "edits":edits});
            assert!(serde_json::from_value::<Args>(args).is_err());
        }
    }

    #[tokio::test]
    async fn stringified_edits_complete_prefix_plus_cut_hunk_rejects_entire_request() {
        let d = tempfile::tempdir().unwrap();
        let original = "fn a() { 1 }
fn b() { 2 }
";
        std::fs::write(d.path().join("a.rs"), original).unwrap();
        for tail in [
            r#"{"old_string":"fn b() { 2 }","new_string":"fn b() { 20"#,
            r#"{"old_string":"fn b() { 2 }""#,
        ] {
            let inner = format!(
                r#"[{{"old_string":"fn a() {{ 1 }}","new_string":"fn a() {{ 10 }}"}},{}"#,
                tail
            );
            let args = serde_json::json!({"path":"a.rs", "edits":inner}).to_string();
            let r = EditFileTool.execute(&args, &ctx(d.path())).await;
            assert!(r.is_error, "partial request must fail: {}", r.content);
            assert_eq!(
                std::fs::read_to_string(d.path().join("a.rs")).unwrap(),
                original
            );
        }
    }

    #[tokio::test]
    async fn repaired_original_cut_edits_and_depth_budget_leave_file_unchanged() {
        let d = tempfile::tempdir().unwrap();
        let original = "a\nb\n";
        std::fs::write(d.path().join("a.rs"), original).unwrap();
        let cut_a = r#"[{"old_string":"a","new_string":"changed"}"#;
        let cut_b =
            r#"[{"old_string":"a","new_string":"changed"},{"old_string":"b","new_string":"cut"#;
        let mut nested = serde_json::json!({"old_string":"a", "new_string":"changed"});
        for _ in 0..40 {
            nested = serde_json::json!({"edits":nested});
        }
        for edits in [
            serde_json::json!(cut_a),
            serde_json::json!(cut_b),
            nested,
            serde_json::json!([{"old_string":"a", "new_string":"changed"}, {"old_string":"b"}]),
        ] {
            for sibling in [false, true] {
                let mut value = serde_json::json!({"path":"a.rs", "edits":edits});
                if sibling {
                    value["hunk"] = serde_json::json!({"old_string":"a", "new_string":"changed"});
                }
                let args = value.to_string();
                let repaired = crate::tools::repair::repair_tool_args("edit", &args);
                assert_eq!(
                    repaired, args,
                    "original incomplete edits must not be repaired"
                );
                let r = EditFileTool.execute(&repaired, &ctx(d.path())).await;
                assert!(r.is_error, "{}", r.content);
                assert_eq!(
                    std::fs::read_to_string(d.path().join("a.rs")).unwrap(),
                    original
                );
            }
        }
    }

    #[tokio::test]
    async fn stringified_edits_wrapped_as_full_args_object_is_unwrapped() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "fn a() { 1 }\n").unwrap();
        let inner = serde_json::json!({
            "path": "ignored.rs",
            "edits": [{"old_string":"fn a() { 1 }","new_string":"fn a() { 10 }"}]
        })
        .to_string();
        let args = serde_json::json!({
            "path": "a.rs",
            "edits": inner
        })
        .to_string();
        let r = EditFileTool.execute(&args, &ctx(d.path())).await;
        assert!(
            !r.is_error,
            "nested args object must unwrap edits: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.rs")).unwrap(),
            "fn a() { 10 }\n"
        );
    }

    #[tokio::test]
    async fn hybrid_truncated_edits_string_plus_sibling_hunk_object_is_rejected() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("mod.rs"),
            "            \"todowrite\",\n            \"read\",\n",
        )
        .unwrap();
        let args = serde_json::json!({
            "path": "mod.rs",
            "edits": r#"[{"old_string":"            \"todowrite\","#,
            "new_string": {
                "old_string": "            \"todowrite\",",
                "new_string": "            \"todo_write\",",
                "replace_all": true
            }
        })
        .to_string();
        let r = EditFileTool.execute(&args, &ctx(d.path())).await;
        assert!(
            r.is_error,
            "cut edits must reject sibling recovery: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("mod.rs")).unwrap(),
            "            \"todowrite\",\n            \"read\",\n"
        );
    }

    #[tokio::test]
    async fn multi_hunk_sequential_edits_succeed() {
        let d = tempfile::tempdir().unwrap();
        let original = [
            "# header",
            "keep",
            "# block-a",
            "a1",
            "a2",
            "# block-b",
            "  jeikcode:",
            "    protocol: openai_chat",
            "# footer",
            "",
        ]
        .join("\n");
        std::fs::write(d.path().join("config.yaml"), original).unwrap();

        let hunk1_new = "# block-a\na1\na2\na3\na4\na5\n";
        let args = serde_json::json!({
            "path": "config.yaml",
            "edits": [
                {
                    "old_string": "# block-a\na1\na2",
                    "new_string": hunk1_new.trim_end()
                },
                {
                    "old_string": "  jeikcode:\n    protocol: openai_chat",
                    "new_string": "  jeikcode:\n    protocol: openai_chat\n    # extra"
                }
            ]
        });
        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        let on_disk = std::fs::read_to_string(d.path().join("config.yaml")).unwrap();
        assert!(
            on_disk.contains("a5\n# block-b\n  jeikcode:"),
            "second hunk must apply cleanly:\n{on_disk}"
        );
        assert!(on_disk.contains("    # extra"), "{on_disk}");
        assert!(on_disk.contains("# footer"), "{on_disk}");
    }

    #[tokio::test]
    async fn auto_healed_edit_emits_directive_notice_and_succeeds() {
        let d = tempfile::tempdir().unwrap();
        let content = "fn example() {\n\tlet value = 123;\n\tlet next = value + 1;\n}\n";
        std::fs::write(d.path().join("example.rs"), content).unwrap();

        // Model provided space indentation instead of tab -> triggers fuzzy line-trimmed match
        let old_str = "    let value = 123;\n    let next = value + 1;";
        let new_str = "    let value = 456;\n    let next = value + 1;";

        let args = serde_json::json!({
            "path": "example.rs",
            "old_string": old_str,
            "new_string": new_str
        });

        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(!r.is_error, "auto-heal must succeed: {}", r.content);
        assert!(
            r.content.contains("⚠️ **[Auto-heal Note]**:"),
            "should contain the warning header: {}",
            r.content
        );
        assert!(
            r.content
                .contains("A conflict in old_string was safely resolved and applied."),
            "should contain exact notice: {}",
            r.content
        );
        assert!(
            r.content.contains("use the latest content below:"),
            "should contain latest actual old_string section: {}",
            r.content
        );
        assert!(
            r.content.contains("Edit applied successfully!"),
            "should contain success summary: {}",
            r.content
        );
        assert!(
            r.content.contains("let value = 123;"),
            "should display actual old_string in snippet: {}",
            r.content
        );

        let on_disk = std::fs::read_to_string(d.path().join("example.rs")).unwrap();
        assert_eq!(
            on_disk,
            "fn example() {\n\tlet value = 456;\n\tlet next = value + 1;\n}\n"
        );
    }

    #[tokio::test]
    async fn exact_match_does_not_emit_directive_notice() {
        let d = tempfile::tempdir().unwrap();
        let content = "fn hello() {\n    println!(\"world\");\n}\n";
        std::fs::write(d.path().join("hello.rs"), content).unwrap();

        let args = serde_json::json!({
            "path": "hello.rs",
            "old_string": "    println!(\"world\");",
            "new_string": "    println!(\"jeikcode\");"
        });

        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(!r.is_error, "exact match must succeed: {}", r.content);
        assert!(
            !r.content.contains("Auto-heal Note"),
            "exact match should NOT emit auto-heal notice: {}",
            r.content
        );
        assert!(r.content.contains("Edited"));
        let on_disk = std::fs::read_to_string(d.path().join("hello.rs")).unwrap();
        assert_eq!(on_disk, "fn hello() {\n    println!(\"jeikcode\");\n}\n");
    }

    #[tokio::test]
    async fn test_topological_reordering_resolves_war_dependency() {
        let d = tempfile::tempdir().unwrap();
        let initial = [
            "fn process() {",
            "    let step1 = 10;",
            "    let step2 = 20;",
            "    let step3 = 30;",
            "    println!(\"{}\", step1 + step2 + step3);",
            "}",
            "",
        ]
        .join("\n");
        std::fs::write(d.path().join("proc.rs"), &initial).unwrap();

        // Hunk A modifies step3 (reads step2 as context)
        let hunk_a = serde_json::json!({
            "old_string": "    let step2 = 20;\n    let step3 = 30;",
            "new_string": "    let step2 = 20;\n    let step3 = 999;"
        });
        // Hunk B modifies step2
        let hunk_b = serde_json::json!({
            "old_string": "    let step1 = 10;\n    let step2 = 20;",
            "new_string": "    let step1 = 10;\n    let step2 = 222;"
        });

        // Pass in the order [Hunk B, Hunk A] which would fail without topological sorting
        // because B modifies step2, breaking A's read context.
        let args = serde_json::json!({
            "path": "proc.rs",
            "edits": [hunk_b, hunk_a]
        });

        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(
            !r.is_error,
            "topological reordering must order WAR dependencies correctly: {}",
            r.content
        );

        let on_disk = std::fs::read_to_string(d.path().join("proc.rs")).unwrap();
        assert!(on_disk.contains("let step2 = 222;"), "{}", on_disk);
        assert!(on_disk.contains("let step3 = 999;"), "{}", on_disk);
    }

    #[tokio::test]
    async fn test_version_ring_cross_turn_3way_rebase() {
        let d = tempfile::tempdir().unwrap();
        let file_path = d.path().join("calc.rs");
        let initial = [
            "fn alpha() { 1 }",
            "fn beta() { 2 }",
            "fn gamma() { 3 }",
            "",
        ]
        .join("\n");
        std::fs::write(&file_path, &initial).unwrap();

        // Turn 1: Modify alpha
        let args1 = serde_json::json!({
            "path": "calc.rs",
            "old_string": "fn alpha() { 1 }",
            "new_string": "fn alpha() { 100 }"
        });
        let r1 = EditFileTool
            .execute(&args1.to_string(), &ctx(d.path()))
            .await;
        assert!(!r1.is_error, "{}", r1.content);

        // Turn 2: Modify beta
        let args2 = serde_json::json!({
            "path": "calc.rs",
            "old_string": "fn beta() { 2 }",
            "new_string": "fn beta() { 200 }"
        });
        let r2 = EditFileTool
            .execute(&args2.to_string(), &ctx(d.path()))
            .await;
        assert!(!r2.is_error, "{}", r2.content);

        // Turn 3: Stale context from Turn 0 must fail safely instead of silently
        // rebasing onto historical snapshots (which can merge into the wrong site).
        let args3 = serde_json::json!({
            "path": "calc.rs",
            "old_string": "fn beta() { 2 }\nfn gamma() { 3 }",
            "new_string": "fn beta() { 2 }\nfn gamma() { 999 }"
        });
        let r3 = EditFileTool
            .execute(&args3.to_string(), &ctx(d.path()))
            .await;
        assert!(
            r3.is_error,
            "stale context must fail safely without historical rebase: {}",
            r3.content
        );
        assert!(
            r3.content.contains("Current file content near old_string:"),
            "should guide model with current file content: {}",
            r3.content
        );

        let final_disk = std::fs::read_to_string(&file_path).unwrap();
        assert!(final_disk.contains("fn alpha() { 100 }"), "{}", final_disk);
        assert!(final_disk.contains("fn beta() { 200 }"), "{}", final_disk);
        assert!(final_disk.contains("fn gamma() { 3 }"), "{}", final_disk);
    }

    // =========================================================================
    // Comprehensive Agent Scenario Suite (AAA / BBB / CCC / DDD)
    // =========================================================================

    #[tokio::test]
    async fn test_scenario_1_independent_hunks_bottom_up() {
        // Scenario 1: Single turn with multiple edits. Top edit inserts multiple lines,
        // while bottom edit modifies a later line. Topological sorting applies the bottom
        // hunk first, ensuring that expanding lines in the top hunk does NOT alter the line
        // offsets or match positions of the bottom hunk.
        let d = tempfile::tempdir().unwrap();
        let initial = ["AAA_top = 1", "AAA_middle = 2", "AAA_bottom = 3", ""].join("\n");
        std::fs::write(d.path().join("scenario1.txt"), &initial).unwrap();

        let top_expansion = [
            "AAA_top = 1",
            "BBB_top_extra_1 = 11",
            "BBB_top_extra_2 = 12",
            "BBB_top_extra_3 = 13",
        ]
        .join("\n");

        let args = serde_json::json!({
            "path": "scenario1.txt",
            "edits": [
                {
                    "old_string": "AAA_top = 1",
                    "new_string": top_expansion
                },
                {
                    "old_string": "AAA_bottom = 3",
                    "new_string": "BBB_bottom = 300"
                }
            ]
        });

        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(!r.is_error, "independent hunks must succeed: {}", r.content);

        let on_disk = std::fs::read_to_string(d.path().join("scenario1.txt")).unwrap();
        assert!(on_disk.contains("BBB_top_extra_3 = 13"), "{}", on_disk);
        assert!(on_disk.contains("AAA_middle = 2"), "{}", on_disk);
        assert!(on_disk.contains("BBB_bottom = 300"), "{}", on_disk);
    }

    #[tokio::test]
    async fn test_scenario_2_war_dependency_topological_sort() {
        // Scenario 2: Single turn where Hunk B writes line 1, and Hunk A reads line 1 as context
        // to uniquely modify line 2. Regardless of input array order, Hunk A must run before Hunk B.
        let d = tempfile::tempdir().unwrap();
        let initial = ["AAA_line1 = \"first\";", "AAA_line2 = \"second\";", ""].join("\n");
        std::fs::write(d.path().join("scenario2.txt"), &initial).unwrap();

        let hunk_write_line1 = serde_json::json!({
            "old_string": "AAA_line1 = \"first\";",
            "new_string": "BBB_line1 = \"first_modified\";"
        });

        let hunk_read1_write2 = serde_json::json!({
            "old_string": "AAA_line1 = \"first\";\nAAA_line2 = \"second\";",
            "new_string": "AAA_line1 = \"first\";\nBBB_line2 = \"second_modified\";"
        });

        // Pass [hunk_write_line1, hunk_read1_write2]: naive execution would overwrite line 1 first,
        // causing hunk_read1_write2 to fail matching.
        let args = serde_json::json!({
            "path": "scenario2.txt",
            "edits": [hunk_write_line1, hunk_read1_write2]
        });

        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(
            !r.is_error,
            "WAR dependency must be correctly reordered: {}",
            r.content
        );

        let on_disk = std::fs::read_to_string(d.path().join("scenario2.txt")).unwrap();
        assert!(
            on_disk.contains("BBB_line1 = \"first_modified\";"),
            "{}",
            on_disk
        );
        assert!(
            on_disk.contains("BBB_line2 = \"second_modified\";"),
            "{}",
            on_disk
        );
    }

    #[tokio::test]
    async fn test_topological_sort_failure_reports_original_input_hunk_index() {
        // Disjoint edits on lines 1, 2, 3 would be topologically executed bottom-up (3, then 2, then 1).
        // If the first edit in the input array (line 1) fails, the error must report hunk 1/3, NOT hunk 3/3.
        let d = tempfile::tempdir().unwrap();
        let initial = ["AAA_1 = 1", "AAA_2 = 2", "AAA_3 = 3", ""].join("\n");
        std::fs::write(d.path().join("hunk_index.txt"), &initial).unwrap();

        let args = serde_json::json!({
            "path": "hunk_index.txt",
            "edits": [
                {
                    "old_string": "AAA_TYPO = 1",
                    "new_string": "BBB_1 = 10"
                },
                {
                    "old_string": "AAA_2 = 2",
                    "new_string": "BBB_2 = 20"
                },
                {
                    "old_string": "AAA_3 = 3",
                    "new_string": "BBB_3 = 30"
                }
            ]
        });

        let r = EditFileTool
            .execute(&args.to_string(), &ctx(d.path()))
            .await;
        assert!(r.is_error, "edit must fail when old_string is missing");
        assert!(
            r.content
                .contains("Partially applied: 2/3 hunks succeeded."),
            "expected partial success report, got:\n{}",
            r.content
        );
        assert!(
            r.content.contains("Applied: edits[1, 2]"),
            "expected 0-based applied indices, got:\n{}",
            r.content
        );
        assert!(
            r.content.contains("Failed: edits[0]"),
            "failure must report original 0-based index edits[0], got:\n{}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("hunk_index.txt")).unwrap(),
            "AAA_1 = 1\nBBB_2 = 20\nBBB_3 = 30\n"
        );
    }

    #[tokio::test]
    async fn test_scenario_3_multiturn_context_time_travel_clean_rebase() {
        // Scenario 3: Turn 1 modifies AAA_port -> BBB_port.
        // In Turn 2, the model (with stale attention/context) sends an edit based on Turn 0 (AAA_port),
        // but its edit targets AAA_timeout -> CCC_timeout.
        // 3-Way Auto-Rebase detects non-overlapping changes, cleanly merges, and emits warning with latest old_str.
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("scenario3.txt");
        let v0 = [
            "AAA_port = 8080",
            "AAA_host = \"127.0.0.1\"",
            "AAA_timeout = 30",
            "",
        ]
        .join("\n");
        std::fs::write(&path, &v0).unwrap();

        // Turn 1
        let args1 = serde_json::json!({
            "path": "scenario3.txt",
            "old_string": "AAA_port = 8080",
            "new_string": "BBB_port = 9000"
        });
        let r1 = EditFileTool
            .execute(&args1.to_string(), &ctx(d.path()))
            .await;
        assert!(!r1.is_error, "{}", r1.content);

        // Turn 2 (Stale context from V0): historical 3-way rebase is retired,
        // while trimming the unchanged substantive leading line `AAA_port = 8080`
        // safely matches the unchanged `AAA_host` + `AAA_timeout` lines without
        // overwriting Turn 1's `BBB_port = 9000`.
        let args2 = serde_json::json!({
            "path": "scenario3.txt",
            "old_string": "AAA_port = 8080\nAAA_host = \"127.0.0.1\"\nAAA_timeout = 30",
            "new_string": "AAA_port = 8080\nAAA_host = \"127.0.0.1\"\nCCC_timeout = 60"
        });
        let r2 = EditFileTool
            .execute(&args2.to_string(), &ctx(d.path()))
            .await;
        assert!(!r2.is_error, "{}", r2.content);
        assert!(
            r2.content.contains("trimmed boundary match"),
            "should resolve via trimmed boundary match, not 3-way rebase: {}",
            r2.content
        );
        assert!(
            !r2.content.contains("historical 3-way rebase"),
            "{}",
            r2.content
        );

        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(
            on_disk.contains("BBB_port = 9000"),
            "disk must retain Turn 1 edit: {}",
            on_disk
        );
        assert!(
            on_disk.contains("CCC_timeout = 60"),
            "disk must apply Turn 2 edit: {}",
            on_disk
        );
    }

    #[tokio::test]
    async fn test_scenario_4_edit_previously_modified_site_deletion_and_addition() {
        // Scenario 4: Editing at previously modified locations.
        // Turn 1: AAA_item -> BBB_item
        // Turn 2: Append CCC_addition right after BBB_item
        // Turn 3: Delete BBB_item entirely (new_string: "")
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("scenario4.txt");
        let v0 = "AAA_item = \"original\";\n";
        std::fs::write(&path, v0).unwrap();

        // Turn 1: Replace AAA with BBB
        let args1 = serde_json::json!({
            "path": "scenario4.txt",
            "old_string": "AAA_item = \"original\";",
            "new_string": "BBB_item = \"modified\";"
        });
        let r1 = EditFileTool
            .execute(&args1.to_string(), &ctx(d.path()))
            .await;
        assert!(!r1.is_error, "{}", r1.content);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "BBB_item = \"modified\";\n"
        );

        // Turn 2: Addition at previous site (append CCC)
        let args2 = serde_json::json!({
            "path": "scenario4.txt",
            "old_string": "BBB_item = \"modified\";",
            "new_string": "BBB_item = \"modified\";\nCCC_addition = \"appended\";"
        });
        let r2 = EditFileTool
            .execute(&args2.to_string(), &ctx(d.path()))
            .await;
        assert!(!r2.is_error, "{}", r2.content);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "BBB_item = \"modified\";\nCCC_addition = \"appended\";\n"
        );

        // Turn 3: Deletion at previous site (delete BBB, leaving CCC)
        let args3 = serde_json::json!({
            "path": "scenario4.txt",
            "old_string": "BBB_item = \"modified\";\n",
            "new_string": ""
        });
        let r3 = EditFileTool
            .execute(&args3.to_string(), &ctx(d.path()))
            .await;
        assert!(!r3.is_error, "{}", r3.content);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "CCC_addition = \"appended\";\n"
        );
    }

    #[tokio::test]
    async fn test_scenario_5_continuous_revision_chain() {
        // Scenario 5: Multi-turn sequential revision chain:
        // V0 (AAA) -> V1 (BBB) -> V2 (CCC) -> V3 (DDD) -> V4 (EEE)
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("scenario5.txt");
        std::fs::write(&path, "AAA_step = 0;\n").unwrap();

        let steps = [
            ("AAA_step = 0;", "BBB_step = 1;"),
            ("BBB_step = 1;", "CCC_step = 2;"),
            ("CCC_step = 2;", "DDD_step = 3;"),
            ("DDD_step = 3;", "EEE_step = 4;"),
        ];

        for (old_s, new_s) in steps {
            let args = serde_json::json!({
                "path": "scenario5.txt",
                "old_string": old_s,
                "new_string": new_s
            });
            let r = EditFileTool
                .execute(&args.to_string(), &ctx(d.path()))
                .await;
            assert!(
                !r.is_error,
                "step {} -> {} failed: {}",
                old_s, new_s, r.content
            );
        }

        let final_content = std::fs::read_to_string(&path).unwrap();
        assert_eq!(final_content, "EEE_step = 4;\n");
    }

    #[tokio::test]
    async fn test_scenario_6_multiturn_true_write_conflict_rejected() {
        // Scenario 6: True write-write semantic conflict across turns.
        // Turn 1: AAA_val = 10 -> BBB_val = 20
        // Turn 2: Agent tries to apply AAA_val = 10 -> CCC_val = 30 from stale V0 view.
        // Both modified the EXACT same line. 3-way rebase detects overlapping edit and MUST reject,
        // not silently overwrite Turn 1's work.
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("scenario6.txt");
        std::fs::write(&path, "AAA_val = 10;\n").unwrap();

        // Turn 1
        let args1 = serde_json::json!({
            "path": "scenario6.txt",
            "old_string": "AAA_val = 10;",
            "new_string": "BBB_val = 20;"
        });
        let r1 = EditFileTool
            .execute(&args1.to_string(), &ctx(d.path()))
            .await;
        assert!(!r1.is_error, "{}", r1.content);

        // Turn 2: Conflicting modification on same line
        let args2 = serde_json::json!({
            "path": "scenario6.txt",
            "old_string": "AAA_val = 10;",
            "new_string": "CCC_val = 30;"
        });
        let r2 = EditFileTool
            .execute(&args2.to_string(), &ctx(d.path()))
            .await;
        assert!(
            r2.is_error,
            "conflicting edit on same line must be rejected"
        );
        assert!(
            r2.content.contains("Could not find old_string"),
            "should report failure clearly: {}",
            r2.content
        );

        // Disk must preserve Turn 1's value intact!
        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            on_disk, "BBB_val = 20;\n",
            "Turn 1 content must not be overwritten or corrupted"
        );
    }

    #[tokio::test]
    async fn large_drifted_hunk_diagnoses_in_bounded_time() {
        // Regression for the O(file_lines × |old| × |window|) Levenshtein diagnostic.
        // A ~220-line drifted hunk against a ~3.2k-line file must fail fast AND still
        // point at the planted region.
        let d = tempfile::tempdir().unwrap();
        let mut lines: Vec<String> = (0..3200)
            .map(|i| format!("    const filler_{i} = {i};"))
            .collect();
        let plant_at = 1800usize;
        let mut planted = vec!["    function RouterPanel() {".to_string()];
        for i in 0..218 {
            planted.push(format!("        <div className=\"row-{i}\">item-{i}</div>"));
        }
        planted.push("    }".to_string());
        for (k, line) in planted.iter().enumerate() {
            lines[plant_at + k] = line.clone();
        }
        let content = lines.join("\n") + "\n";
        std::fs::write(d.path().join("ApiProxy.tsx"), &content).unwrap();

        let mut old_lines = vec!["    function GhostPanel() {".to_string()];
        for i in 0..218 {
            if i == 49 {
                old_lines.push(format!(
                    "        <div className=\"row-{i}\">item-{i}-WRONG</div>"
                ));
            } else {
                old_lines.push(format!("        <div className=\"row-{i}\">item-{i}</div>"));
            }
        }
        old_lines.push("    } // end GhostPanel".to_string());
        let old_str = old_lines.join("\n");
        let new_str = "    function GhostPanel() {\n        return null;\n    }";

        let t0 = std::time::Instant::now();
        let r = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "ApiProxy.tsx",
                    "old_string": old_str,
                    "new_string": new_str
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;
        let elapsed = t0.elapsed();
        assert!(r.is_error, "expected a miss, got success: {}", r.content);
        assert!(
            elapsed < std::time::Duration::from_millis(1500),
            "closest-match diagnostic hung: {elapsed:?}"
        );
        assert!(
            r.content.contains("Current file content near old_string:"),
            "should still localize the planted region: {}",
            r.content
        );
        assert!(
            r.content.contains("1801:"),
            "diagnostic should center on the first mismatch line: {}",
            r.content
        );
        let code_lines = r
            .content
            .lines()
            .filter(|l| {
                l.split_once(": ").is_some_and(|(num, _)| {
                    !num.is_empty() && num.chars().all(|c| c.is_ascii_digit())
                })
            })
            .count();
        assert!(
            code_lines <= 5,
            "diagnostic must cap displayed code lines at 5, got {code_lines}:\n{}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("ApiProxy.tsx")).unwrap(),
            content,
            "miss must not mutate the file"
        );
    }

    #[tokio::test]
    async fn pre_cancelled_token_aborts_without_writing() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "fn a() { 1 }\n").unwrap();
        let ctx = ctx(d.path());
        ctx.cancel.cancel();
        let r = EditFileTool
            .execute(
                r#"{"path":"a.rs","old_string":"fn a() { 1 }","new_string":"fn a() { 2 }"}"#,
                &ctx,
            )
            .await;
        assert!(r.is_error, "cancelled edit must error: {}", r.content);
        assert!(
            r.content.contains("cancel"),
            "should mention cancellation: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("a.rs")).unwrap(),
            "fn a() { 1 }\n",
            "cancelled edit must not write"
        );
    }

    #[test]
    fn format_match_sites_is_compact_and_caps_at_five() {
        let mut lines = Vec::new();
        for i in 1..=80 {
            if i % 10 == 5 {
                lines.push("    let item = duplicate();".to_string());
            } else if i % 10 == 4 {
                lines.push(format!("    // site_{i}"));
            } else {
                lines.push(format!("    line_{i}();"));
            }
        }
        let content = lines.join("\n");
        let result = format_match_sites(&content, "    let item = duplicate();");
        assert!(
            result
                .contains("old_string appears 8 times at lines 5, 15, 25, 35, 45, ... and 3 more."),
            "unexpected header: {result}"
        );
        assert!(
            result.contains("Add surrounding context, set occurrence=1..8, or replace_all=true."),
            "missing guidance: {result}"
        );
        assert!(
            result.contains("- [1] line 5 (near 4: // site_4)"),
            "{result}"
        );
        assert!(
            result.contains("- [5] line 45 (near 44: // site_44)"),
            "{result}"
        );
        assert!(
            !result.contains("line_1();"),
            "must not expand 6-line windows: {result}"
        );
        assert!(
            !result.contains("line_11();"),
            "must not expand 6-line windows: {result}"
        );
        assert!(
            !result.contains("```````"),
            "must not emit diff fence: {result}"
        );
    }

    #[tokio::test]
    async fn multi_hunk_failure_applies_independent_hunk_and_reports_partial() {
        let d = tempfile::tempdir().unwrap();
        let file_path = d.path().join("code.rs");
        std::fs::write(&file_path, "fn first() { 1 }\nfn second() { 2 }\n").unwrap();

        let r = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "code.rs",
                    "edits": [
                        { "old_string": "fn first() { 1 }", "new_string": "fn first() { 10 }" },
                        { "old_string": "fn non_existent()", "new_string": "fn replaced()" }
                    ]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;

        assert!(r.is_error);
        assert!(
            r.content
                .contains("Partially applied: 1/2 hunks succeeded. The file WAS modified."),
            "content: {}",
            r.content
        );
        assert!(
            r.content.contains("Applied: edits[0]"),
            "content: {}",
            r.content
        );
        assert!(
            r.content.contains("Failed: edits[1]"),
            "content: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(&file_path).unwrap(),
            "fn first() { 10 }\nfn second() { 2 }\n"
        );
    }

    #[test]
    fn low_similarity_candidate_hint_surfaces_clean_message_without_misleading_diff() {
        let content = (1..=20)
            .map(|i| format!("fn function_{i}() {{ println!(\"step {i}\"); }}"))
            .collect::<Vec<_>>()
            .join("\n");
        let file = NormalizedFile::new(&content);
        let old_str = "fn unmapped_helper() { println!(\"totally_different\"); extra_call(); }";
        let hint = find_closest_match_snippet(None, &file, old_str);
        assert!(hint.is_none(), "expected no misleading hint, got: {hint:?}");
    }

    #[test]
    fn test_scenario_1_cross_file_wrong_path_warning() {
        let temp = tempfile::tempdir().unwrap();
        let file_a = temp.path().join("GitPanel.tsx");
        let file_b = temp.path().join("Chat.tsx");

        let git_panel_code = "export function GitPanel() {\n  // 彻底移除盲目轮询，仅在窗口切回时刷新\n  useEffect(() => {\n    gitStore.scheduleRefresh();\n  }, []);\n  return <div>Git</div>;\n}\n";
        let chat_code = "export function Chat() {\n  const [state, setState] = useState(null);\n  return <div>Chat</div>;\n}\n";

        std::fs::write(&file_a, git_panel_code).unwrap();
        std::fs::write(&file_b, chat_code).unwrap();

        // 记录 GitPanel.tsx 为最近成功修改过的文件
        crate::tools::edit_history::record_version(
            &file_a,
            git_panel_code,
            crate::tools::edit_history::HistoryPlan::Full,
        );

        let file_b_norm = NormalizedFile::new(chat_code);
        let old_str_from_a = "  // 彻底移除盲目轮询，仅在窗口切回时刷新\n  useEffect(() => {\n    gitStore.scheduleRefresh();\n  }, []);";

        // 在 Chat.tsx 中寻找 GitPanel.tsx 的专属代码块
        let hint = find_closest_match_snippet(Some(&file_b), &file_b_norm, old_str_from_a).unwrap();

        assert!(
            hint.contains("Warning: old_string was NOT found in")
                && hint.contains("but an EXACT match was found in")
                && hint.contains("Did you specify the wrong file path?"),
            "Expected cross-file wrong path warning, got: {hint}"
        );
    }

    #[test]
    fn test_opencode_miss_hint_shows_numbered_lines_without_legend() {
        let content = "function demo() {\n  const a = 1;\n  const b = 2;\n  const c = 3;\n  const d = 4;\n  return a + b + c + d;\n}\n";
        let file_norm = NormalizedFile::new(content);
        let old_str_typo =
            "function demo() {\n  const a = 1;\n  const wrongB = 20;\n  const c = 3;\n  const d = 4;\n  return a + b + c + d;\n}";
        let hint = find_closest_match_snippet(None, &file_norm, old_str_typo).unwrap();

        assert!(
            hint.contains("Current file content near old_string:"),
            "{hint}"
        );
        assert!(hint.contains("3:   const b = 2;"), "{hint}");
        assert!(hint.contains("4:   const c = 3;"), "{hint}");
        assert!(hint.contains("^^^"), "{hint}");
        assert!(!hint.contains("similarity"), "{hint}");
        assert!(!hint.contains("```diff"), "{hint}");
        assert!(!hint.contains("Conflict found"), "{hint}");
    }

    #[test]
    fn test_closest_match_centers_five_lines_around_mismatch() {
        let lines: Vec<String> = (1..=20).map(|n| format!("const line_{n} = {n};")).collect();
        let content = lines.join("\n") + "\n";
        let file_norm = NormalizedFile::new(&content);
        let old = "const line_10 = 10;\nconst line_11 = WRONG;\nconst line_12 = 12;";
        let hint = find_closest_match_snippet(None, &file_norm, old).unwrap();

        assert!(
            hint.contains("Current file content near old_string:"),
            "{hint}"
        );
        assert!(hint.contains("9: const line_9 = 9;"), "{hint}");
        assert!(hint.contains("10: const line_10 = 10;"), "{hint}");
        assert!(hint.contains("11: const line_11 = 11;"), "{hint}");
        assert!(hint.contains("12: const line_12 = 12;"), "{hint}");
        assert!(hint.contains("13: const line_13 = 13;"), "{hint}");
        assert!(hint.contains("^^"), "{hint}");
        assert!(!hint.contains("8: const line_8 = 8;"), "{hint}");
        assert!(!hint.contains("14: const line_14 = 14;"), "{hint}");
    }

    #[test]
    fn test_swapped_lines_hint_shows_actual_file_order() {
        let content = "FormField::ApiKey => form.api_key.push_str(clean),\nFormField::BaseUrl => form.base_url.push_str(clean),\nFormField::Name => form.name.push_str(clean),\nFormField::Preset => {}\n";
        let file_norm = NormalizedFile::new(content);
        let swapped = "FormField::Name => form.name.push_str(clean),\nFormField::BaseUrl => form.base_url.push_str(clean),\nFormField::Preset => {}";
        let hint = find_closest_match_snippet(None, &file_norm, swapped).unwrap();

        assert!(
            hint.contains("Current file content near old_string:"),
            "{hint}"
        );
        assert!(
            hint.contains("2: FormField::BaseUrl => form.base_url.push_str(clean),"),
            "{hint}"
        );
        assert!(
            hint.contains("3: FormField::Name => form.name.push_str(clean),"),
            "{hint}"
        );
        assert!(hint.contains("4: FormField::Preset => {}"), "{hint}");
        assert!(!hint.contains("100%"), "{hint}");
    }

    #[test]
    fn test_new_string_already_in_file_hint() {
        let content = "export function greet() {\n  return \"hello already applied world\";\n}\n";
        let file_norm = NormalizedFile::new(content);
        let hint = find_closest_match_snippet_with_root(
            None,
            &file_norm,
            content,
            "return \"missing old text\";",
            "  return \"hello already applied world\";",
            Path::new(""),
        )
        .unwrap();
        assert_eq!(
            hint,
            "new_string is already in the file, so this edit may already be applied."
        );
    }

    #[test]
    fn test_confusable_unicode_hint_is_one_line() {
        let content =
            "line 1\nconst title = \u{201C}Hello\u{201D};\nconst ok = true;\nconst done = true;\n";
        let file_norm = NormalizedFile::new(content);
        let old = "const title = \"Wrong\";\nconst ok = true;\nconst done = true;";
        let hint = find_closest_match_snippet(None, &file_norm, old).unwrap();
        assert!(hint.contains("3: const ok = true;"), "{hint}");
        let old2 = "const title = \u{201C}Wrong\u{201D};\nconst ok = true;\nconst done = true;";
        let hint2 = find_closest_match_snippet(None, &file_norm, old2).unwrap();
        assert!(
            hint2.contains("Unicode typography/whitespace characters"),
            "{hint2}"
        );
    }

    #[test]
    fn test_edit_disables_cross_call_coalescing() {
        let tool = EditFileTool;
        let a = r#"{"path":"a.rs","edits":[{"old_string":"a","new_string":"A"}]}"#;
        let b = r#"{"path":"a.rs","edits":[{"old_string":"b","new_string":"B"}]}"#;
        assert!(tool.coalesce_group_key(a).is_none());
        assert!(tool.merge_coalesced_args(&[a, b]).is_none());
    }

    #[test]
    fn test_scenario_3_low_similarity_clean_refusal() {
        let content = "function demo() {\n  const a = 1;\n  return a;\n}\n";
        let file_norm = NormalizedFile::new(content);

        let totally_unrelated =
            "struct SpaceRocketTrajectory {\n  velocity: f64,\n  orbit: f64,\n}";
        let hint = find_closest_match_snippet(None, &file_norm, totally_unrelated);
        assert!(hint.is_none(), "Expected no misleading hint, got: {hint:?}");
    }

    #[tokio::test]
    async fn test_multi_hunk_aggregated_error_reporting() {
        let d = tempfile::tempdir().unwrap();
        let file_path = d.path().join("code.rs");
        std::fs::write(&file_path, "fn a() { 1 }\nfn b() { 2 }\nfn c() { 3 }\n").unwrap();

        let r = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "code.rs",
                    "edits": [
                        { "old_string": "fn missing_1()", "new_string": "fn rep1()" },
                        { "old_string": "fn b() { 2 }", "new_string": "fn b() { 20 }" },
                        { "old_string": "fn missing_2()", "new_string": "fn rep2()" }
                    ]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;

        assert!(r.is_error);
        assert!(
            r.content
                .contains("Partially applied: 1/3 hunks succeeded. The file WAS modified."),
            "content: {}",
            r.content
        );
        assert!(
            r.content.contains("Applied: edits[1]"),
            "content: {}",
            r.content
        );
        assert!(
            r.content.contains("Failed: edits[0, 2]"),
            "content: {}",
            r.content
        );
        assert!(
            r.content.contains("[Failure 1] edits[0]:"),
            "content: {}",
            r.content
        );
        assert!(
            r.content.contains("[Failure 2] edits[2]:"),
            "content: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(&file_path).unwrap(),
            "fn a() { 1 }\nfn b() { 20 }\nfn c() { 3 }\n"
        );
    }

    #[tokio::test]
    async fn test_single_failed_hunk_uses_true_applied_count_not_sorted_index() {
        let d = tempfile::tempdir().unwrap();
        let file_path = d.path().join("order.rs");
        std::fs::write(
            &file_path,
            "fn line_one() { 1 }\nfn line_two() { 2 }\nfn line_three() { 3 }\n",
        )
        .unwrap();

        let r = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "order.rs",
                    "edits": [
                        { "old_string": "fn line_one() { 1 }", "new_string": "fn line_one() { 10 }" },
                        { "old_string": "fn missing_early()", "new_string": "fn x()" },
                        { "old_string": "fn line_three() { 3 }", "new_string": "fn line_three() { 30 }" }
                    ]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;

        assert!(r.is_error);
        assert!(
            r.content
                .contains("Partially applied: 2/3 hunks succeeded. The file WAS modified."),
            "content: {}",
            r.content
        );
        assert!(
            r.content.contains("Applied: edits[0, 2]"),
            "content: {}",
            r.content
        );
        assert!(
            r.content.contains("Failed: edits[1]"),
            "content: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(&file_path).unwrap(),
            "fn line_one() { 10 }\nfn line_two() { 2 }\nfn line_three() { 30 }\n"
        );
        assert!(!r.content.contains("previous "), "content: {}", r.content);
    }

    #[tokio::test]
    async fn test_topological_disambiguation_resolves_duplicate_hunks() {
        let d = tempfile::tempdir().unwrap();
        let file_path = d.path().join("code.rs");
        std::fs::write(
            &file_path,
            "fn head() { 0 }\nmatch output { Ok(()) => () }\nmatch output { Ok(()) => () }\nfn tail() { 9 }\n",
        )
        .unwrap();

        let r = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "code.rs",
                    "edits": [
                        { "old_string": "fn head() { 0 }", "new_string": "fn head() { 100 }" },
                        { "old_string": "match output { Ok(()) => () }", "new_string": "match output { Ok(()) => 1 }" },
                        { "old_string": "match output { Ok(()) => () }", "new_string": "match output { Ok(()) => 2 }" },
                        { "old_string": "fn tail() { 9 }", "new_string": "fn tail() { 900 }" }
                    ]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;

        assert!(!r.is_error, "disambiguation should succeed: {}", r.content);
        let updated = std::fs::read_to_string(&file_path).unwrap();
        assert!(updated.contains("fn head() { 100 }"));
        assert!(updated.contains("match output { Ok(()) => 1 }"));
        assert!(updated.contains("match output { Ok(()) => 2 }"));
        assert!(updated.contains("fn tail() { 900 }"));
    }

    #[tokio::test]
    async fn test_cascading_overlap_conflict_diagnostics() {
        let d = tempfile::tempdir().unwrap();
        let file_path = d.path().join("code.rs");
        let initial = [
            "fn run() {",
            "    init_stage();",
            "    process_data();",
            "    cleanup();",
            "}",
            "",
        ]
        .join("\n");
        std::fs::write(&file_path, &initial).unwrap();

        // Both Hunk 1 and Hunk 2 write to line 3 (process_data)
        // Hunk 1 writes handle_alpha()
        // Hunk 2 writes handle_beta()
        // This is a TRUE write-write conflict that cannot be resolved by reordering
        let r = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "code.rs",
                    "edits": [
                        {
                            "old_string": "    init_stage();\n    process_data();",
                            "new_string": "    init_stage();\n    handle_alpha();"
                        },
                        {
                            "old_string": "    process_data();\n    cleanup();",
                            "new_string": "    handle_beta();\n    cleanup();"
                        }
                    ]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;

        assert!(
            r.is_error,
            "cascading overlap must be rejected: {}",
            r.content
        );
        assert!(
            r.content.contains(
                "Overlap conflict: edits[0] (hunk 1, lines 2-3) overlaps edits[1] (hunk 2, lines 3-4, intersection 3-3)."
            ),
            "got: {}",
            r.content
        );

        // File must stay 100% untouched on disk
        let on_disk = std::fs::read_to_string(&file_path).unwrap();
        assert_eq!(on_disk, initial);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn hard_linked_file_is_refused_without_writing() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("linked.rs");
        let sibling = d.path().join("sibling.rs");
        std::fs::write(&target, "fn main() {}\n").unwrap();
        std::fs::hard_link(&target, &sibling).unwrap();

        let r = EditFileTool
            .execute(
                r#"{"path":"linked.rs","edits":[{"old_string":"main","new_string":"run"}]}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r.is_error, "hard links must be refused: {}", r.content);
        assert!(r.content.contains("hard links"), "{}", r.content);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "fn main() {}\n");
        assert_eq!(std::fs::read_to_string(&sibling).unwrap(), "fn main() {}\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn atomic_replace_preserves_unix_mode() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("script.sh");
        std::fs::write(&target, "#!/bin/sh\necho old\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();

        let r = EditFileTool
            .execute(
                r#"{"path":"script.sh","edits":[{"old_string":"echo old","new_string":"echo new"}]}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o755,
            "atomic replace must preserve the executable bit"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn read_only_file_is_refused_without_writing() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("readonly.rs");
        std::fs::write(&target, "const A: u8 = 1;\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o444)).unwrap();

        let r = EditFileTool
            .execute(
                r#"{"path":"readonly.rs","edits":[{"old_string":"1","new_string":"2"}]}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r.is_error, "read-only files must be refused: {}", r.content);
        assert!(r.content.contains("read-only"), "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "const A: u8 = 1;\n"
        );
    }

    #[tokio::test]
    async fn edit_lock_serializes_same_key_and_releases_on_drop() {
        let key = format!(
            "edit-lock-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let cancel = tokio_util::sync::CancellationToken::new();
        let first = acquire_edit_lock(&key, &cancel).await.expect("first lock");

        let blocked = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            acquire_edit_lock(&key, &cancel),
        )
        .await;
        assert!(blocked.is_err(), "same-key acquisition must wait");

        drop(first);
        let second = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            acquire_edit_lock(&key, &cancel),
        )
        .await
        .expect("same-key lock should be released")
        .expect("second lock");
        drop(second);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlink_to_outside_workspace_is_refused_before_write() {
        let ws = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let real = outside.path().join("secret.rs");
        std::fs::write(&real, "const SECRET: &str = \"old\";\n").unwrap();
        let link = ws.path().join("notes.rs");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let r = EditFileTool
            .execute(
                r#"{"path":"notes.rs","edits":[{"old_string":"old","new_string":"new"}]}"#,
                &ctx(ws.path()),
            )
            .await;
        assert!(r.is_error, "symlink escape must be refused: {}", r.content);
        assert!(
            r.content.contains("resolves through a symlink"),
            "{}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(&real).unwrap(),
            "const SECRET: &str = \"old\";\n"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlink_to_sensitive_in_workspace_file_is_refused() {
        let ws = tempfile::tempdir().unwrap();
        let secret = ws.path().join(".env");
        std::fs::write(&secret, "SECRET=old\n").unwrap();
        let link = ws.path().join("notes.txt");
        std::os::unix::fs::symlink(&secret, &link).unwrap();

        let r = EditFileTool
            .execute(
                r#"{"path":"notes.txt","edits":[{"old_string":"old","new_string":"new"}]}"#,
                &ctx(ws.path()),
            )
            .await;
        assert!(
            r.is_error,
            "sensitive symlink target must be refused: {}",
            r.content
        );
        assert!(r.content.contains("sensitive target"), "{}", r.content);
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "SECRET=old\n");
    }

    #[tokio::test]
    async fn explicit_sensitive_path_is_not_blocked_by_symlink_guard() {
        let ws = tempfile::tempdir().unwrap();
        let env = ws.path().join(".env");
        std::fs::write(&env, "SECRET=old\n").unwrap();

        let r = EditFileTool
            .execute(
                r#"{"path":".env","edits":[{"old_string":"old","new_string":"new"}]}"#,
                &ctx(ws.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(std::fs::read_to_string(&env).unwrap(), "SECRET=new\n");
    }

    #[test]
    fn final_target_outside_workspace_is_rejected() {
        let ws = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let resolved = ws.path().join("a.rs");
        let canonical = outside.path().join("b.rs");
        let err = validate_resolved_target(&resolved, &canonical, ws.path()).unwrap_err();
        assert!(err.contains("outside the workspace"), "{err}");
    }

    #[test]
    fn final_target_sensitive_is_rejected() {
        let ws = tempfile::tempdir().unwrap();
        let resolved = ws.path().join("notes.txt");
        let canonical = ws.path().join(".env");
        let err = validate_resolved_target(&resolved, &canonical, ws.path()).unwrap_err();
        assert!(err.contains("sensitive target"), "{err}");
    }

    #[test]
    fn final_target_inside_workspace_is_allowed() {
        let ws = tempfile::tempdir().unwrap();
        let resolved = ws.path().join("link.rs");
        let canonical = ws.path().join("target.rs");
        validate_resolved_target(&resolved, &canonical, ws.path())
            .expect("benign in-workspace target");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn benign_workspace_symlink_is_allowed_and_preserved() {
        let ws = tempfile::tempdir().unwrap();
        let target = ws.path().join("target.rs");
        std::fs::write(&target, "const A: u8 = 1;\n").unwrap();
        let link = ws.path().join("link.rs");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let r = EditFileTool
            .execute(
                r#"{"path":"link.rs","edits":[{"old_string":"1","new_string":"2"}]}"#,
                &ctx(ws.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "const A: u8 = 2;\n"
        );
        let meta = std::fs::symlink_metadata(&link).unwrap();
        assert!(
            meta.file_type().is_symlink(),
            "the workspace symlink must be preserved"
        );
    }

    #[tokio::test]
    async fn edit_schema_and_execute_accept_priority_and_require_prior_success() {
        let schema = EditFileTool.parameters_schema();
        let props = &schema["properties"];
        assert_eq!(props["priority"]["type"], "integer");
        assert_eq!(props["require_prior_success"]["type"], "boolean");

        let ws = tempfile::tempdir().unwrap();
        let target = ws.path().join("a.txt");
        std::fs::write(&target, "hello\n").unwrap();

        let args = serde_json::json!({
            "path": "a.txt",
            "edits": [{"old_string": "hello", "new_string": "world"}],
            "priority": -3,
            "require_prior_success": true
        })
        .to_string();
        // 负数优先级夹紧为 0，支持 priority 的工具始终为非负值。
        assert_eq!(EditFileTool.execution_priority(&args), 0);
        assert!(EditFileTool.require_prior_success(&args));

        let r = EditFileTool.execute(&args, &ctx(ws.path())).await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "world\n");
    }

    #[test]
    fn description_keeps_positive_guidance_only() {
        let desc = EditFileTool.description();
        assert!(desc.contains("Modify file content via exact string replacement."));
        assert!(desc.contains("Copy old_string directly from the latest read output."));
        assert!(desc.contains("Keep each snippet short and unique."));
        assert!(desc.contains("Merge nearby changes into one hunk."));
    }

    #[tokio::test]
    async fn miss_single_line_missing_let_shows_centered_five_lines_and_caret() {
        let d = tempfile::tempdir().unwrap();
        let mut lines: Vec<String> = (1..=740)
            .map(|n| format!("            let filler_{n} = {n};"))
            .collect();
        lines[732] = "            let status_overrides = registry.status_overrides.clone();".into();
        lines[733] =
            "            let global_pool_servers = registry.global_pool_servers.clone();".into();
        lines[734] =
            "            let server_instructions = registry.server_instructions.clone();".into();
        lines[735] =
            "            let server_descriptions = registry.server_descriptions.clone();".into();
        lines[736] = "            let initial_ready = registry.initial_ready.clone();".into();
        let content = lines.join("\n") + "\n";
        let path = d.path().join("registry.rs");
        std::fs::write(&path, &content).unwrap();

        let r = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "registry.rs",
                    "edits": [{
                        "old_string": "            server_instructions = registry.server_instructions.clone();",
                        "new_string": "            server_instructions = next.clone();"
                    }]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;

        assert!(r.is_error, "diagnostic must never write: {}", r.content);
        assert!(
            r.content.contains("Current file content near old_string:"),
            "{}",
            r.content
        );
        for expected in 733..=737 {
            assert!(
                r.content.contains(&format!("{expected}: ")),
                "missing line {expected}:\n{}",
                r.content
            );
        }
        assert!(!r.content.contains("732: "), "{}", r.content);
        assert!(!r.content.contains("738: "), "{}", r.content);

        let result_lines: Vec<&str> = r.content.lines().collect();
        let pos_735 = result_lines
            .iter()
            .position(|l| l.starts_with("735: "))
            .expect("line 735 present");
        let caret_line = result_lines[pos_735 + 1];
        let let_col = result_lines[pos_735].find("let ").expect("let column");
        assert_eq!(
            caret_line,
            format!("{}^^^", " ".repeat(let_col)),
            "caret must align directly under `let`:\n{}",
            r.content
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
    }

    #[tokio::test]
    async fn miss_long_hunk_tail_mismatch_centers_on_mismatch_line() {
        let d = tempfile::tempdir().unwrap();
        let lines: Vec<String> = (1..=30)
            .map(|n| format!("    let item_{n} = {n};"))
            .collect();
        let content = lines.join("\n") + "\n";
        std::fs::write(d.path().join("long.rs"), &content).unwrap();

        let mut old_lines = lines[0..22].to_vec();
        old_lines[17] = "    let item_18 = WRONG_VALUE;".into();
        // Also alter the closing anchor line so block-anchor auto-heal rejects
        // the hunk while line 18 remains the first mismatch line.
        old_lines[21] = "    let item_22 = DIFFERENT_END;".into();
        let r = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "long.rs",
                    "edits": [{
                        "old_string": old_lines.join("\n"),
                        "new_string": "    let replaced = true;"
                    }]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;

        assert!(r.is_error);
        assert!(
            r.content.contains("Current file content near old_string:"),
            "{}",
            r.content
        );
        for expected in 16..=20 {
            assert!(
                r.content.contains(&format!("{expected}: ")),
                "missing line {expected}:\n{}",
                r.content
            );
        }
        assert!(
            !r.content.contains("1:     let item_1"),
            "must not truncate from top:\n{}",
            r.content
        );
        assert!(r.content.contains("^"), "{}", r.content);
    }

    #[test]
    fn miss_ambiguous_or_low_confidence_candidate_does_not_guess() {
        let dup_content = [
            "fn alpha() {",
            "    let server_instructions = registry.server_instructions.clone();",
            "}",
            "fn beta() {",
            "    let server_instructions = registry.server_instructions.clone();",
            "}",
        ]
        .join("\n");
        let dup_norm = NormalizedFile::new(&dup_content);
        assert!(
            find_closest_match_snippet(
                None,
                &dup_norm,
                "    server_instructions = registry.server_instructions.clone();"
            )
            .is_none(),
            "ambiguous duplicate single-line candidates must not guess"
        );

        let multi_dup = [
            "fn a() {",
            "    step_one();",
            "    step_two();",
            "}",
            "fn b() {",
            "    step_one();",
            "    step_two();",
            "}",
        ]
        .join("\n");
        let multi_norm = NormalizedFile::new(&multi_dup);
        assert!(
            find_closest_match_snippet(
                None,
                &multi_norm,
                "    step_one();\n    step_two();\n    step_three();"
            )
            .is_none(),
            "tied multi-line vote regions must not guess"
        );

        assert!(
            find_closest_match_snippet(None, &dup_norm, "totally unrelated snippet here").is_none()
        );
    }

    #[tokio::test]
    async fn duplicate_identical_hunks_pass_through_and_disambiguate() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("dup.rs");
        let initial = [
            "fn one() {",
            "    disabled: false,",
            "    config: Stdio,",
            "}",
            "fn two() {",
            "    disabled: false,",
            "    config: Stdio,",
            "}",
            "fn three() {",
            "    disabled: false,",
            "    config: Stdio,",
            "}",
            "",
        ]
        .join("\n");
        std::fs::write(&path, &initial).unwrap();

        let args = serde_json::json!({
            "path": "dup.rs",
            "edits": [
                { "old_string": "    disabled: false,\n    config: Stdio,", "new_string": "    disabled: false,\n    description: String::new(),\n    config: Stdio," },
                { "old_string": "    disabled: false,\n    config: Stdio,", "new_string": "    disabled: false,\n    description: String::new(),\n    config: Stdio," },
                { "old_string": "    disabled: false,\n    config: Stdio,", "new_string": "    disabled: false,\n    description: String::new(),\n    config: Stdio," }
            ]
        })
        .to_string();
        let normalized = crate::argument_repair::normalize_edit_file_args(&args);
        assert_eq!(normalized, args, "duplicate hunks must not be stripped");

        let r = EditFileTool.execute(&normalized, &ctx(d.path())).await;
        assert!(!r.is_error, "expected disambiguated success: {}", r.content);
        let updated = std::fs::read_to_string(&path).unwrap();
        assert_eq!(updated.matches("description: String::new(),").count(), 3);
    }

    #[tokio::test]
    async fn partial_success_nine_of_ten_hunks_persist_and_sync_state() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("ten.rs");
        let initial = (0..10)
            .map(|i| {
                if i == 3 {
                    "    let val_3 = original_3();".to_string()
                } else {
                    format!("    let val_{i} = old_{i}();")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        std::fs::write(&path, &initial).unwrap();
        crate::tools::write_state::record_read(&path);

        let edits: Vec<_> = (0..10)
            .map(|i| {
                if i == 3 {
                    serde_json::json!({
                        "old_string": "    val_3 = original_3();",
                        "new_string": "    val_3 = new_3();"
                    })
                } else {
                    serde_json::json!({
                        "old_string": format!("    let val_{i} = old_{i}();"),
                        "new_string": format!("    let val_{i} = new_{i}();")
                    })
                }
            })
            .collect();

        let r = EditFileTool
            .execute(
                &serde_json::json!({ "path": "ten.rs", "edits": edits }).to_string(),
                &ctx(d.path()),
            )
            .await;

        assert!(r.is_error, "partial success must keep is_error=true");
        assert!(
            r.content
                .contains("Partially applied: 9/10 hunks succeeded. The file WAS modified."),
            "{}",
            r.content
        );
        assert!(
            r.content
                .contains("Applied: edits[0, 1, 2, 4, 5, 6, 7, 8, 9]"),
            "{}",
            r.content
        );
        assert!(r.content.contains("Failed: edits[3]"), "{}", r.content);
        assert!(r.content.contains("[Failure 1] edits[3]:"), "{}", r.content);
        assert!(r.content.contains("^^^"), "{}", r.content);

        let updated = std::fs::read_to_string(&path).unwrap();
        for i in 0..10 {
            if i == 3 {
                assert!(updated.contains("let val_3 = original_3();"));
            } else {
                assert!(updated.contains(&format!("let val_{i} = new_{i}();")));
            }
        }
        // Downstream state must reflect the partial write (history + write_state).
        let sibling = d.path().join("other.rs");
        let found = crate::tools::edit_history::find_exact_match_in_recent_files(
            &sibling,
            "let val_0 = new_0();",
            d.path(),
        );
        assert_eq!(
            found.as_deref(),
            Some(crate::pathnorm::canonicalize(&path).unwrap().as_path()),
            "edit_history must record the committed partial content"
        );
        assert_eq!(
            crate::tools::write_state::check_write_permitted(&path),
            crate::tools::write_state::WritePermission::RefusedUnread,
            "write_state::record_edit must run after partial success so stale full writes stay guarded"
        );
    }

    #[tokio::test]
    async fn partial_success_excludes_overlapping_and_dependent_hunks() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("deps.rs");
        let initial = [
            "fn alpha() { keep_a(); }",
            "fn overlap() {",
            "    stage_one();",
            "    stage_two();",
            "}",
            "fn other_site() { marker(); }",
            "fn shared() { target_tok(); }",
            "fn fail_site() { target_tok(); }",
            "fn independent() { old_ok(); }",
            "",
        ]
        .join("\n");
        std::fs::write(&path, &initial).unwrap();

        let r = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "deps.rs",
                    "edits": [
                        // edits[0]: fails on stage_two (overlap with edits[1])
                        { "old_string": "    stage_one();\n    stage_two_typo();", "new_string": "    bad();" },
                        // edits[1]: overlaps edits[0] and produces mid_stage()
                        { "old_string": "    stage_two();", "new_string": "    mid_stage();" },
                        // edits[2]: depends on edits[1]'s output (mid_stage)
                        { "old_string": "    mid_stage();", "new_string": "    final_stage();" },
                        // edits[3]: fails directly on fail_site
                        { "old_string": "fn fail_site() { target_tok_bad(); }", "new_string": "fn fail_site() { fixed(); }" },
                        // edits[4]: replace_all hits both shared and fail_site (overlaps edits[3])
                        { "old_string": "target_tok()", "new_string": "replaced_tok()", "replace_all": true },
                        // edits[5]: completely independent
                        { "old_string": "fn independent() { old_ok(); }", "new_string": "fn independent() { new_ok(); }" }
                    ]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;

        assert!(r.is_error);
        assert!(
            r.content
                .contains("Partially applied: 1/6 hunks succeeded. The file WAS modified."),
            "{}",
            r.content
        );
        assert!(r.content.contains("Applied: edits[5]"), "{}", r.content);
        assert!(r.content.contains("Failed: edits[0, 3]"), "{}", r.content);
        assert!(
            r.content
                .contains("Excluded (overlaps/depends on failed): edits[1, 2, 4]"),
            "{}",
            r.content
        );

        let updated = std::fs::read_to_string(&path).unwrap();
        assert!(
            updated.contains("    stage_two();"),
            "overlapping hunk must not commit"
        );
        assert!(
            !updated.contains("mid_stage"),
            "dependent hunk must not commit"
        );
        assert!(
            !updated.contains("final_stage"),
            "dependent hunk must not commit"
        );
        assert!(
            !updated.contains("replaced_tok"),
            "overlapping replace_all must not commit"
        );
        assert!(
            updated.contains("fn independent() { new_ok(); }"),
            "independent hunk must commit"
        );
    }

    #[tokio::test]
    async fn all_hunks_failed_leaves_file_bytes_unchanged() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("all_fail.rs");
        let raw = b"fn a() { 1 }\r\nfn b() { 2 }\r\n";
        std::fs::write(&path, raw).unwrap();

        let r = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "all_fail.rs",
                    "edits": [
                        { "old_string": "fn missing_1()", "new_string": "x" },
                        { "old_string": "fn missing_2()", "new_string": "y" }
                    ]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;

        assert!(r.is_error);
        assert!(
            r.content
                .starts_with("All hunks failed. The file was NOT modified."),
            "{}",
            r.content
        );
        assert_eq!(std::fs::read(&path).unwrap(), raw);
    }

    #[tokio::test]
    async fn concurrent_retry_partial_success_is_accurate() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("race.rs");
        std::fs::write(&path, "fn a() { 1 }\nfn b() { 2 }\nfn c() { 3 }\n").unwrap();

        let canonical = crate::pathnorm::canonicalize(&path).unwrap();
        let lock_key = crate::pathnorm::path_case_key(&canonical);
        let cancel = tokio_util::sync::CancellationToken::new();
        let held = acquire_edit_lock(&lock_key, &cancel).await.unwrap();

        let d_path = d.path().to_path_buf();
        let edit_task = tokio::spawn(async move {
            EditFileTool
                .execute(
                    &serde_json::json!({
                        "path": "race.rs",
                        "edits": [
                            { "old_string": "fn a() { 1 }", "new_string": "fn a() { 10 }" },
                            { "old_string": "fn b() { 2 }", "new_string": "fn b() { 20 }" },
                            { "old_string": "fn c() { 3 }", "new_string": "fn c() { 30 }" }
                        ]
                    })
                    .to_string(),
                    &ctx(&d_path),
                )
                .await
        });

        // Give the edit task a moment to snapshot the file and block on the lock.
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        // Concurrent writer changes `fn b() { 2 }` -> `fn b() { 999 }`.
        std::fs::write(&path, "fn a() { 1 }\nfn b() { 999 }\nfn c() { 3 }\n").unwrap();
        drop(held);

        let r = edit_task.await.unwrap();
        assert!(
            r.is_error,
            "concurrent retry with 1 miss must return is_error=true: {}",
            r.content
        );
        assert!(
            r.content
                .contains("Partially applied: 2/3 hunks succeeded. The file WAS modified."),
            "{}",
            r.content
        );
        assert!(r.content.contains("Applied: edits[0, 2]"), "{}", r.content);
        assert!(r.content.contains("Failed: edits[1]"), "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "fn a() { 10 }\nfn b() { 999 }\nfn c() { 30 }\n"
        );
    }

    #[tokio::test]
    async fn write_failure_never_reports_partial_success() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("readonly_partial.rs");
        let initial = "fn a() { 1 }\nfn b() { 2 }\n";
        std::fs::write(&path, initial).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&path, perms).unwrap();

        let r = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "readonly_partial.rs",
                    "edits": [
                        { "old_string": "fn a() { 1 }", "new_string": "fn a() { 10 }" },
                        { "old_string": "fn missing()", "new_string": "fn x()" }
                    ]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;

        // Restore writable so tempdir cleanup succeeds on Windows.
        let mut restore = std::fs::metadata(&path).unwrap().permissions();
        restore.set_readonly(false);
        let _ = std::fs::set_permissions(&path, restore);

        assert!(r.is_error);
        assert!(
            !r.content.contains("Partially applied:"),
            "write failure must never claim partial success: {}",
            r.content
        );
        assert!(r.content.contains("NOT modified"), "{}", r.content);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);
    }

    #[test]
    fn format_edit_index_list_collapses_long_contiguous_runs() {
        assert_eq!(format_edit_index_list(&[3]), "edits[3]");
        assert_eq!(
            format_edit_index_list(&[0, 1, 2, 4, 5, 6, 7, 8, 9]),
            "edits[0, 1, 2, 4, 5, 6, 7, 8, 9]"
        );
        assert_eq!(
            format_edit_index_list(&[0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]),
            "edits[0-2, 4-15]"
        );
    }

    #[tokio::test]
    async fn partial_success_excludes_token_normalized_overlap_both_directions() {
        // Subcase A: exact runs first (line 2), token-normalized `a\u{200b}bc();` fails;
        // independent tail hunk still commits while competing line 2 edit is excluded.
        let d = tempfile::tempdir().unwrap();
        let path_a = d.path().join("tok_a.rs");
        let initial_a = "fn keep() { 1 }\nabc();\nfn tail() { 2 }\n";
        std::fs::write(&path_a, initial_a).unwrap();

        let r_a = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "tok_a.rs",
                    "edits": [
                        { "old_string": "a\u{200b}bc();", "new_string": "token_new();" },
                        { "old_string": "abc();", "new_string": "exact_new();" },
                        { "old_string": "fn tail() { 2 }", "new_string": "fn tail() { 20 }" }
                    ]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;

        assert!(r_a.is_error, "{}", r_a.content);
        assert!(
            r_a.content
                .contains("Partially applied: 1/3 hunks succeeded. The file WAS modified."),
            "{}",
            r_a.content
        );
        assert!(r_a.content.contains("Applied: edits[2]"), "{}", r_a.content);
        assert!(r_a.content.contains("Failed: edits[0]"), "{}", r_a.content);
        assert!(
            r_a.content
                .contains("Excluded (overlaps/depends on failed): edits[1]"),
            "{}",
            r_a.content
        );
        assert!(
            r_a.content.contains("Overlap conflict: edits[0]"),
            "{}",
            r_a.content
        );
        assert_eq!(
            std::fs::read_to_string(&path_a).unwrap(),
            "fn keep() { 1 }\nabc();\nfn tail() { 20 }\n"
        );

        // Subcase B: only competing token-normalized and exact hunks -> file untouched.
        let path_b = d.path().join("tok_b.rs");
        let initial_b = "fn keep() { 1 }\nabc();\n";
        std::fs::write(&path_b, initial_b).unwrap();
        let r_b = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "tok_b.rs",
                    "edits": [
                        { "old_string": "a\u{200b}bc();", "new_string": "token_new();" },
                        { "old_string": "abc();", "new_string": "exact_new();" }
                    ]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;
        assert!(r_b.is_error);
        assert!(r_b.content.contains("NOT modified"), "{}", r_b.content);
        assert_eq!(std::fs::read_to_string(&path_b).unwrap(), initial_b);

        // Subcase C: line 1 puts both hunks at read_start=0 so edits[0] (token-normalized)
        // runs FIRST and succeeds, causing edits[1] (exact) to fail.
        let path_c = d.path().join("tok_c.rs");
        let initial_c = "abc();\nfn tail() { 2 }\n";
        std::fs::write(&path_c, initial_c).unwrap();
        let r_c = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "tok_c.rs",
                    "edits": [
                        { "old_string": "a\u{200b}bc();", "new_string": "token_new();" },
                        { "old_string": "abc();", "new_string": "exact_new();" },
                        { "old_string": "fn tail() { 2 }", "new_string": "fn tail() { 20 }" }
                    ]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;
        assert!(r_c.is_error, "{}", r_c.content);
        assert!(
            r_c.content
                .contains("Partially applied: 1/3 hunks succeeded. The file WAS modified."),
            "{}",
            r_c.content
        );
        assert!(r_c.content.contains("Applied: edits[2]"), "{}", r_c.content);
        assert!(r_c.content.contains("Failed: edits[1]"), "{}", r_c.content);
        assert!(
            r_c.content
                .contains("Excluded (overlaps/depends on failed): edits[0]"),
            "{}",
            r_c.content
        );
        assert_eq!(
            std::fs::read_to_string(&path_c).unwrap(),
            "abc();\nfn tail() { 20 }\n"
        );
    }

    #[tokio::test]
    async fn partial_success_excludes_comment_style_block_anchor_and_boundary_overlaps() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("fuzzy_overlap.java");
        let initial = [
            "class Demo {",
            "    /** 创建时间 */",
            "    private String createTime;",
            "    void work() {",
            "        stepAlpha();",
            "        stepBeta();",
            "        stepGamma();",
            "    }",
            "    void boundary() {",
            "        keepTop();",
            "        targetMid();",
            "        keepBot();",
            "    }",
            "    int independent = 1;",
            "}",
            "",
        ]
        .join("\n");
        std::fs::write(&path, &initial).unwrap();

        let r = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "fuzzy_overlap.java",
                    "edits": [
                        // comment-style overlap with edits[1]
                        {
                            "old_string": "    /**\n     * 创建时间\n     */\n    private String createTime;",
                            "new_string": "    /** 创建时间 */\n    private String createdAt;"
                        },
                        {
                            "old_string": "    private String createTime;",
                            "new_string": "    private String ts;"
                        },
                        // block-anchor overlap with edits[3] (interior typo on stepBeta)
                        {
                            "old_string": "    void work() {\n        stepAlpha();\n        stepBetaTypo();\n        stepGamma();\n    }",
                            "new_string": "    void work() {\n        rewritten();\n    }"
                        },
                        {
                            "old_string": "        stepBeta();",
                            "new_string": "        stepBetaOther();"
                        },
                        // trimmed-boundary overlap with edits[5] (extra matching first line;
                        // dropping it lets try_fuzzy_replace match lines 10-12 directly)
                        {
                            "old_string": "        extraFake();\n        keepTop();\n        targetMid();\n        keepBot();",
                            "new_string": "        extraFake();\n        keepTop();\n        boundaryNew();\n        keepBot();"
                        },
                        {
                            "old_string": "        targetMid();",
                            "new_string": "        targetOther();"
                        },
                        // independent hunk
                        {
                            "old_string": "    int independent = 1;",
                            "new_string": "    int independent = 2;"
                        }
                    ]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;

        assert!(r.is_error, "{}", r.content);
        assert!(
            r.content
                .contains("Partially applied: 1/7 hunks succeeded. The file WAS modified."),
            "{}",
            r.content
        );
        assert!(r.content.contains("Applied: edits[6]"), "{}", r.content);
        let updated = std::fs::read_to_string(&path).unwrap();
        assert!(updated.contains("private String createTime;"), "{updated}");
        assert!(updated.contains("stepBeta();"), "{updated}");
        assert!(updated.contains("targetMid();"), "{updated}");
        assert!(updated.contains("int independent = 2;"), "{updated}");
    }

    #[tokio::test]
    async fn miss_error_omits_outdated_exact_whitespace_claim() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("msg.rs"),
            "fn demo() {\n    let alpha = 1;\n    let beta = 2;\n    let gamma = 3;\n}\n",
        )
        .unwrap();

        let with_hint = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "msg.rs",
                    "edits": [{
                        "old_string": "    let alpha = 1;\n    let beta = WRONG;\n    let gamma = DIFFERENT;",
                        "new_string": "    let ok = true;"
                    }]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;
        assert!(with_hint.is_error);
        assert!(with_hint.content.contains("Could not find old_string in"));
        assert!(with_hint
            .content
            .contains("Current file content near old_string:"));
        assert!(!with_hint.content.contains("It must match exactly"));

        let without_hint = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "msg.rs",
                    "edits": [{
                        "old_string": "completely unrelated content that matches nothing at all",
                        "new_string": "x"
                    }]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;
        assert!(without_hint.is_error);
        assert!(without_hint
            .content
            .contains("Could not find old_string in"));
        assert!(!without_hint.content.contains("It must match exactly"));
    }

    #[tokio::test]
    async fn multi_match_never_rewrites_wrong_site_via_history() {
        // Regression for session 507d6a07 seq=1174 -> 1186 -> 1192:
        // adding a second identical line must NOT allow an ambiguous single-line
        // edit to bypass uniqueness by rebasing onto an earlier snapshot.
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("runtime.rs");
        let v0 = [
            "fn emit_tagged(tagged: Tagged) {",
            "    let gen = tagged.generation;",
            "    let _ = gen;",
            "}",
            "fn emit_direct(handle: Handle) {",
            "    let envelope = SequencedRuntimeEvent {",
            "        generation: handle.generation,",
            "        event: CodingRuntimeEvent::Agent(event),",
            "    };",
            "}",
            "",
        ]
        .join("\n");
        std::fs::write(&path, &v0).unwrap();

        let r1 = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "runtime.rs",
                    "edits": [{
                        "old_string": "    let _ = gen;",
                        "new_string": "    let envelope = SequencedRuntimeEvent {\n        generation: tagged.generation,\n        event: CodingRuntimeEvent::Agent(event),\n    };"
                    }]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;
        assert!(!r1.is_error, "{}", r1.content);
        let after_r1 = std::fs::read_to_string(&path).unwrap();

        let r2 = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "runtime.rs",
                    "edits": [{
                        "old_string": "        event: CodingRuntimeEvent::Agent(event),",
                        "new_string": "        event: unwrap_runtime_event_for_display(tagged.event),"
                    }]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;
        assert!(r2.is_error, "ambiguous edit must fail: {}", r2.content);
        assert!(
            r2.content.contains("old_string appears 2 times at lines"),
            "{}",
            r2.content
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), after_r1);
    }

    #[tokio::test]
    async fn trimmed_boundary_refuses_to_drop_structural_closing_delimiter() {
        // Regression for session 507d6a07 seq=1554:
        // when the file is missing `],`, boundary trimming must NOT silently drop
        // the trailing `],` from old_string/new_string and report success.
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("registry.rs");
        let initial = [
            "Ok(ListToolsResult {",
            "    tools: vec![",
            "        McpToolDefinition {",
            "            name: \"echo\".to_string(),",
            "        },",
            "})",
            "",
        ]
        .join("\n");
        std::fs::write(&path, &initial).unwrap();

        let r = EditFileTool
            .execute(
                &serde_json::json!({
                    "path": "registry.rs",
                    "edits": [{
                        "old_string": "        McpToolDefinition {\n            name: \"echo\".to_string(),\n        },\n    ],",
                        "new_string": "        McpToolDefinition {\n            name: \"echo\".to_string(),\n        },\n        McpToolDefinition {\n            name: \"update\".to_string(),\n        },\n    ],"
                    }]
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;

        assert!(r.is_error, "must not drop missing `],`: {}", r.content);
        assert!(
            r.content.contains("Current file content near old_string:"),
            "{}",
            r.content
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);
    }

    #[test]
    fn schema_describes_edits_as_json_array() {
        let schema = EditFileTool.parameters_schema();
        let desc = schema["properties"]["edits"]["description"]
            .as_str()
            .expect("edits description");
        assert!(
            desc.contains("JSON array"),
            "unexpected description: {desc}"
        );
    }
}
