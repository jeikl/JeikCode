//! `write` — create or overwrite a file (auto-creating parent dirs). Mutates
//! the filesystem ⇒ always `Risky`. Neutral core ported from the production writer,
//! minus the coding enrichments (file_history backup, file_store/read_cache
//! invalidation, LSP notify).

use super::{err, ok, resolve_path};
use crate::tool_feedback::parse_tool_args;
use async_trait::async_trait;
use jeikcode_kernel::tool::{RiskLevel, Tool, ToolContext, ToolResult};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

pub struct WriteFileTool;

#[derive(Deserialize)]
struct Args {
    #[serde(alias = "file_path")]
    path: String,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    confirm_last: bool,
}

#[async_trait]
impl Tool for WriteFileTool {
    fn name(&self) -> &str {
        "write"
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["write_file", "create_file"]
    }
    fn description(&self) -> &str {
        "Write content to a file. Creates file and parent directories if absent, or overwrites existing file content."
    }
    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "File path to write (relative or absolute). Parent directories are created automatically if absent." },
                "content": { "type": "string", "description": "Content to write. If the write is rejected, the rejected content is temporarily kept in the staging buffer to be written again when appropriate." },
                "confirm_last": {
                    "type": "boolean",
                    "default": false,
                    "description": "Optional (default false). Set true only when a write was intercepted, the target file content was shown, and both the original content and the intended change match your expectation: when true, the staged content is applied directly to the target file. Ignored when false/omitted or when there is no staged write (for example, the target file's last write succeeded)."
                },
                "priority": super::priority_schema_property(),
                "require_prior_success": super::require_prior_success_schema_property()
            },
            "required": ["path"]
        })
    }
    fn execution_priority(&self, args: &str) -> i32 {
        super::parse_execution_priority(args)
    }
    fn require_prior_success(&self, args: &str) -> bool {
        super::parse_require_prior_success(args)
    }
    fn risk(&self, _args: &str) -> RiskLevel {
        RiskLevel::Risky // creates / overwrites files
    }
    fn always_grant_scope(&self, _args: &str) -> String {
        // Tool-wide: "总是 / Always" approves every write this session (v1 parity).
        String::new()
    }
    async fn execute(&self, args: &str, ctx: &ToolContext) -> ToolResult {
        let a: Args =
            match parse_tool_args("write", args, r#"{"path":"<path>","content":"<text>"}"#)
                .or_else(|_| {
                    parse_tool_args(
                        "write_file",
                        args,
                        r#"{"path":"<path>","content":"<text>"}"#,
                    )
                })
                .or_else(|_| {
                    parse_tool_args(
                        "create_file",
                        args,
                        r#"{"path":"<path>","content":"<text>"}"#,
                    )
                }) {
                Ok(a) => a,
                Err(e) => return e.into_tool_result(),
            };
        let path = resolve_path(&a.path, &ctx.working_dir);
        let disp = crate::pathnorm::to_display(&path);

        // Acquire the normalized path write lock shared with `EditFileTool` so
        // concurrent subagents or scheduled tasks editing/writing the same file serialize cleanly.
        let lock_key = super::edit::lock_key_for_write_path(path.clone()).await;
        let _lock = match super::edit::acquire_edit_lock(&lock_key, &ctx.cancel).await {
            Ok(guard) => guard,
            Err(e) => return err(e),
        };

        // Peek the cached write before `check_write_permitted` may roll the per-turn
        // state forward, so a confirm_last retry can reuse the content from the last
        // unread-file interception without the model resending it.
        let existed = tokio::fs::try_exists(&path).await.unwrap_or(false);
        let pending = if a.content.is_none() {
            crate::tools::write_state::peek_pending_write(&path)
        } else {
            None
        };
        let mut applying_cached = false;
        let effective_content: Arc<String> = match a.content {
            Some(content) => {
                // Fresh content supersedes any cached write from an earlier intercept.
                crate::tools::write_state::clear_pending_write(&path);
                Arc::new(content)
            }
            None if a.confirm_last => match pending.as_ref() {
                Some(pending) => {
                    applying_cached = true;
                    Arc::clone(&pending.content)
                }
                None => {
                    return err(format!(
                        "write: missing required parameter `content`: confirm_last=true was ignored because the staging buffer is empty for {disp} (no immediately preceding unread-file interception). Provide `content` and retry."
                    ));
                }
            },
            None => {
                return err(
                    "write: missing required parameter `content`. Provide `content`.".to_string(),
                );
            }
        };

        // State machine check: if file exists, enforce read confirmation in current turn
        if existed
            && crate::tools::write_state::check_write_permitted(&path)
                == crate::tools::write_state::WritePermission::RefusedUnread
        {
            let refusal_msg = crate::tools::write_state::build_unread_refusal_message(
                &path,
                &disp,
                Arc::clone(&effective_content),
            )
            .await;
            return err(refusal_msg);
        }

        // Applying cached content is based on the snapshot shown by the interception;
        // refuse if the file changed since then instead of overwriting unseen changes.
        let verified_bytes = if applying_cached {
            let snapshot = pending
                .as_ref()
                .expect("applying_cached implies a pending write snapshot")
                .snapshot
                .clone();
            match tokio::fs::read(&path).await {
                Ok(bytes) if snapshot.matches(&bytes) => Some(bytes),
                Ok(_) => {
                    crate::tools::write_state::clear_pending_write(&path);
                    return err(format!(
                        "write: confirm_last refused: `{disp}` changed after the unread-file interception, so the staging buffer is invalidated. Resend `write` with new `content`."
                    ));
                }
                Err(e) => {
                    crate::tools::write_state::clear_pending_write(&path);
                    return err(format!(
                        "write: confirm_last refused: cannot verify `{disp}` against the intercepted snapshot ({e}); the staging buffer is invalidated. Resend `write` with new `content`."
                    ));
                }
            }
        } else {
            None
        };

        // Capture pre-existing content and line count for an overwrite diff message.
        let old_content = match verified_bytes {
            Some(bytes) => String::from_utf8(bytes).ok(),
            None => tokio::fs::read_to_string(&path).await.ok(),
        };
        let old_lines = old_content.as_ref().map(|s| s.lines().count());

        if let Some(parent) = path.parent() {
            if let Err(e) = tokio::fs::create_dir_all(parent).await {
                return err(format!(
                    "write: failed to create parent directory {}: {e}",
                    crate::pathnorm::to_display(parent)
                ));
            }
        }
        let new_lines = effective_content.lines().count();
        let bytes = effective_content.len();
        if let Err(e) = tokio::fs::write(&path, effective_content.as_str()).await {
            return err(format!("write: failed to write {disp}: {e}"));
        }

        crate::tools::write_state::record_write_success(&path);

        #[cfg(feature = "codeintel")]
        crate::codeintel::notify_code_index_file_changed(&path, Some(effective_content.as_str()));

        let msg = match old_lines {
            Some(old) => {
                let diff_count = new_lines as i64 - old as i64;
                let sign = if diff_count >= 0 { "+" } else { "" };
                let mut m = format!(
                    "Overwrote {disp} (was {old} lines, now {new_lines} lines, {sign}{diff_count})"
                );
                // Warn on a large shrink — the model may have dropped content.
                if old > 20 && new_lines < old / 2 {
                    m.push_str(&format!(
                        "\n⚠ WARNING: file shrank by {}%. Verify no important content was lost.",
                        100 - (new_lines * 100 / old)
                    ));
                }
                if let Some(old_text) = old_content.as_deref() {
                    let diff = super::edit::build_compact_diff(
                        old_text,
                        effective_content.as_str(),
                        Some(&path),
                    );
                    if !diff.is_empty() {
                        m.push('\n');
                        m.push_str(&diff);
                    }
                }
                m
            }
            None => {
                let mut m = format!("Created {disp} ({bytes} bytes, {new_lines} lines)");
                // 新建文件的前端预览：整份内容都是新增，复用编辑工具的紧凑 unified diff。
                // 该 diff 仅用于人类展示——provider 投影到模型上下文前会调用
                // `strip_tool_result_diff_for_model` 剥离它，模型只看到上面那行摘要。
                // 既有文件但旧内容读不出（非 UTF-8 / 权限）时不伪造“全新增” diff。
                if !existed {
                    let diff = super::edit::build_compact_diff(
                        "",
                        effective_content.as_str(),
                        Some(&path),
                    );
                    if diff.contains("@@") {
                        m.push('\n');
                        m.push_str(&diff);
                    }
                }
                m
            }
        };
        ok(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
    async fn creates_new_file_and_parents() {
        let d = tempfile::tempdir().unwrap();
        let r = WriteFileTool
            .execute(
                r#"{"file_path":"nested/dir/a.txt","content":"hello\nworld\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("Created"), "{}", r.content);
        let on_disk = std::fs::read_to_string(d.path().join("nested/dir/a.txt")).unwrap();
        assert_eq!(on_disk, "hello\nworld\n");
    }

    #[tokio::test]
    async fn overwrite_reports_line_diff() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("a.txt");
        std::fs::write(&target, "1\n2\n3\n").unwrap();
        crate::tools::write_state::advance_turn_for_dir(d.path());
        crate::tools::write_state::record_read(&target);
        let r = WriteFileTool
            .execute(
                r#"{"file_path":"a.txt","content":"1\n2\n3\n4\n5\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r.content.contains("Overwrote"), "{}", r.content);
        assert!(
            r.content.contains("was 3 lines, now 5 lines, +2"),
            "{}",
            r.content
        );
        assert!(
            r.content.contains("--- a/"),
            "output should retain unified diff for presentation: {}",
            r.content
        );
        assert!(
            r.content.contains("+++ b/"),
            "output should retain unified diff for presentation: {}",
            r.content
        );
        let model_view = crate::provider::strip_tool_result_diff_for_model(&r.content);
        assert!(
            !model_view.contains("--- a/"),
            "model view must strip diff: {model_view}"
        );
        assert!(
            model_view.contains("was 3 lines, now 5 lines, +2"),
            "model view must retain concise summary: {model_view}"
        );
    }

    #[tokio::test]
    async fn create_emits_presentation_diff_and_model_view_stays_concise() {
        let d = tempfile::tempdir().unwrap();
        let r = WriteFileTool
            .execute(
                r#"{"path":"new.rs","content":"fn main() {\n    println!(\"hi\");\n}\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("Created "), "{}", r.content);
        // 新建文件的 diff：old 侧 0 行，整份内容都是新增（前端/TUI 解析 @@ 渲染绿色 diff）
        assert!(
            r.content.contains("--- a/") && r.content.contains("+++ b/"),
            "output should retain unified diff headers for presentation: {}",
            r.content
        );
        assert!(
            r.content.contains("@@ -0,0 +1,3 @@"),
            "new-file hunk must start at old line 0: {}",
            r.content
        );
        assert!(
            r.content.contains("\n+fn main() {"),
            "every created line must be an addition: {}",
            r.content
        );

        // 人类展示层保留 diff；投影到模型上下文时只留摘要
        let model_view = crate::provider::strip_tool_result_diff_for_model(&r.content);
        assert!(
            !model_view.contains("@@") && !model_view.contains("+fn main()"),
            "model view must strip the presentation diff: {model_view}"
        );
        assert!(
            model_view.contains("Created ") && model_view.contains("3 lines"),
            "model view must retain the concise creation summary: {model_view}"
        );
    }

    #[tokio::test]
    async fn create_with_empty_content_has_no_diff_block() {
        let d = tempfile::tempdir().unwrap();
        let r = WriteFileTool
            .execute(r#"{"path":"empty.txt","content":""}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("Created "), "{}", r.content);
        assert!(
            !r.content.contains("@@"),
            "an empty file has nothing to diff: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn large_shrink_warns() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("a.txt");
        let big: String = (0..100).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&target, big).unwrap();
        crate::tools::write_state::advance_turn_for_dir(d.path());
        crate::tools::write_state::record_read(&target);
        let r = WriteFileTool
            .execute(
                r#"{"file_path":"a.txt","content":"tiny\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r.content.contains("WARNING: file shrank"), "{}", r.content);
    }

    #[tokio::test]
    async fn write_is_risky() {
        assert_eq!(WriteFileTool.risk("{}"), RiskLevel::Risky);
    }

    // =========================================================================
    // Write State Machine Tests
    // =========================================================================

    #[tokio::test]
    async fn test_unread_existing_file_is_intercepted_with_1500_lines_content() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("unread.txt");
        std::fs::write(&target, "line 1\nline 2\nline 3\n").unwrap();

        // Advance turn for this workspace directory to ensure fresh unread state
        crate::tools::write_state::advance_turn_for_dir(d.path());

        let r = WriteFileTool
            .execute(
                r#"{"file_path":"unread.txt","content":"overwritten"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r.is_error,
            "writing to unread existing file must be intercepted"
        );
        assert!(
            r.content
                .contains("Write Intercepted: File Unread Confirmation Required"),
            "{}",
            r.content
        );
        assert!(
            r.content
                .contains("Please verify the existing content before writing"),
            "{}",
            r.content
        );
        assert!(r.content.contains("1→line 1"), "{}", r.content);
        assert!(r.content.contains("line 2"), "{}", r.content);
        assert!(r.content.contains("complete content"), "{}", r.content);

        // Verify disk content was untouched
        let disk = std::fs::read_to_string(&target).unwrap();
        assert_eq!(disk, "line 1\nline 2\nline 3\n");

        // Because full content was returned, state is now marked as read.
        // A second write in the same turn should succeed directly!
        let r2 = WriteFileTool
            .execute(
                r#"{"file_path":"unread.txt","content":"overwritten directly\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            !r2.is_error,
            "subsequent write in same turn must succeed: {}",
            r2.content
        );
        let disk2 = std::fs::read_to_string(&target).unwrap();
        assert_eq!(disk2, "overwritten directly\n");
    }

    #[tokio::test]
    async fn test_unread_existing_file_truncated_when_over_1500_lines() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("huge.txt");
        let content: String = (1..=1600).map(|i| format!("content line {i}\n")).collect();
        std::fs::write(&target, content).unwrap();

        crate::tools::write_state::advance_turn_for_dir(d.path());

        let r = WriteFileTool
            .execute(
                r#"{"file_path":"huge.txt","content":"new content"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r.is_error,
            "writing to unread huge file must be intercepted"
        );
        assert!(
            r.content
                .contains("[Showing lines 1-1500 of 1600. 100 lines remaining.]"),
            "{}",
            r.content
        );
        assert!(
            r.content.contains("Please read the complete file (using `read` with offset=1501, limit=1500) before writing."),
            "{}",
            r.content
        );

        // Because the file was truncated (not full content), it should NOT be marked as read yet.
        // A second write without reading the remainder must still be intercepted.
        let r2 = WriteFileTool
            .execute(
                r#"{"file_path":"huge.txt","content":"still not permitted"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r2.is_error,
            "must still be intercepted because file was truncated"
        );
    }

    #[tokio::test]
    async fn test_read_file_then_write_file_succeeds() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("flow.txt");
        std::fs::write(&target, "initial content\n").unwrap();

        crate::tools::write_state::advance_turn_for_dir(d.path());

        // 1. Read file first
        let read_res = crate::tools::read::ReadFileTool::default()
            .execute(r#"{"file_path":"flow.txt"}"#, &ctx(d.path()))
            .await;
        assert!(!read_res.is_error, "{}", read_res.content);

        // 2. Write file
        let write_res = WriteFileTool
            .execute(
                r#"{"file_path":"flow.txt","content":"modified content\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            !write_res.is_error,
            "write after read must succeed: {}",
            write_res.content
        );

        let disk = std::fs::read_to_string(&target).unwrap();
        assert_eq!(disk, "modified content\n");
    }

    #[tokio::test]
    async fn test_multi_write_in_same_turn_persists() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("multi.txt");
        std::fs::write(&target, "start\n").unwrap();

        crate::tools::write_state::advance_turn_for_dir(d.path());

        // Read once
        crate::tools::write_state::record_read(&target);

        // 1st write
        let r1 = WriteFileTool
            .execute(
                r#"{"file_path":"multi.txt","content":"v1\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r1.is_error, "1st write must succeed: {}", r1.content);

        // 2nd write without re-reading (same turn persists)
        let r2 = WriteFileTool
            .execute(
                r#"{"file_path":"multi.txt","content":"v2\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            !r2.is_error,
            "2nd write in same turn must succeed: {}",
            r2.content
        );

        let disk = std::fs::read_to_string(&target).unwrap();
        assert_eq!(disk, "v2\n");
    }

    #[tokio::test]
    async fn test_next_turn_resets_read_status_to_zero() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("turn_reset.txt");
        std::fs::write(&target, "base\n").unwrap();

        crate::tools::write_state::advance_turn_for_dir(d.path());

        // Turn 1: Read + Write succeeds
        crate::tools::write_state::record_read(&target);
        let r1 = WriteFileTool
            .execute(
                r#"{"file_path":"turn_reset.txt","content":"turn1\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r1.is_error, "Turn 1 write must succeed: {}", r1.content);

        // Advance to Turn 2
        crate::tools::write_state::advance_turn_for_dir(d.path());

        // Turn 2: Attempt write without read -> must be intercepted!
        let r2 = WriteFileTool
            .execute(
                r#"{"file_path":"turn_reset.txt","content":"turn2\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r2.is_error,
            "Turn 2 write without read must be intercepted: {}",
            r2.content
        );
        assert!(r2
            .content
            .contains("Write Intercepted: File Unread Confirmation Required"));

        // Turn 2: Read then write -> succeeds!
        crate::tools::write_state::record_read(&target);
        let r3 = WriteFileTool
            .execute(
                r#"{"file_path":"turn_reset.txt","content":"turn2_ok\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            !r3.is_error,
            "Turn 2 write after read must succeed: {}",
            r3.content
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "turn2_ok\n");
    }

    #[tokio::test]
    async fn test_edit_between_read_and_write_resets_read_confirmation() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("interleaved.txt");
        std::fs::write(&target, "content\n").unwrap();

        crate::tools::write_state::advance_turn_for_dir(d.path());

        // Read file
        crate::tools::write_state::record_read(&target);
        // An edit occurs before write
        crate::tools::write_state::record_edit(&target);

        // Attempt write: last_op was Edit, not Read -> must be intercepted
        let r = WriteFileTool
            .execute(
                r#"{"file_path":"interleaved.txt","content":"new\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r.is_error, "write after edit must be intercepted");
        assert!(r
            .content
            .contains("Write Intercepted: File Unread Confirmation Required"));

        // Read again, then write -> succeeds
        crate::tools::write_state::record_read(&target);
        let r2 = WriteFileTool
            .execute(
                r#"{"file_path":"interleaved.txt","content":"new\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r2.is_error, "{}", r2.content);
    }

    #[tokio::test]
    async fn create_file_alias_creates_new_file() {
        let d = tempfile::tempdir().unwrap();
        let tool = WriteFileTool;
        assert!(tool.aliases().contains(&"create_file"));
        let r = tool
            .execute(
                r#"{"path":"created.txt","content":"hello from create_file\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        let on_disk = std::fs::read_to_string(d.path().join("created.txt")).unwrap();
        assert_eq!(on_disk, "hello from create_file\n");
    }

    #[tokio::test]
    async fn test_intercept_full_content_survives_across_turn_start_grace() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("intercept_retry.txt");
        std::fs::write(&target, "existing line 1\nexisting line 2\n").unwrap();

        // Turn 1: Force fresh turn
        crate::tools::write_state::advance_turn_for_dir(d.path());

        // Turn 1: Attempt write -> must be intercepted and return full content
        let r1 = WriteFileTool
            .execute(
                r#"{"path":"intercept_retry.txt","content":"new content v1\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r1.is_error, "Turn 1 must be intercepted: {}", r1.content);
        assert!(r1.content.contains("existing line 1"));
        assert!(r1.content.contains("complete content"));

        // Simulate Turn 2 start via actual LifecycleHooks (turn counter increments)
        let hook = crate::tools::write_state::WriteStateHook::with_dir(d.path());
        let mut convo = jeikcode_kernel::message::Conversation::new();
        jeikcode_kernel::hook::LifecycleHooks::turn_start(&hook, &mut convo).await;

        // Turn 2: Retried write must succeed across the turn boundary!
        let r2 = WriteFileTool
            .execute(
                r#"{"path":"intercept_retry.txt","content":"new content v1\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            !r2.is_error,
            "Turn 2 retry write must succeed via grace period: {}",
            r2.content
        );
        let on_disk = std::fs::read_to_string(&target).unwrap();
        assert_eq!(on_disk, "new content v1\n");

        // Simulate Turn 3 start (after successful write, grace is consumed)
        jeikcode_kernel::hook::LifecycleHooks::turn_start(&hook, &mut convo).await;

        // Turn 3: Attempt write without read must be intercepted again!
        let r3 = WriteFileTool
            .execute(
                r#"{"path":"intercept_retry.txt","content":"blind overwrite\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r3.is_error,
            "Turn 3 blind write must be intercepted again: {}",
            r3.content
        );
    }

    #[tokio::test]
    async fn write_and_edit_share_normalized_per_file_lock() {
        let d = tempfile::tempdir().unwrap();
        let existing = d.path().join("shared.txt");
        std::fs::write(&existing, "initial\n").unwrap();

        let key_via_dot =
            crate::tools::edit::lock_key_for_write_path(d.path().join(".").join("shared.txt"))
                .await;
        let key_direct = crate::tools::edit::lock_key_for_write_path(existing.clone()).await;
        assert_eq!(key_via_dot, key_direct);

        let brand_new = d.path().join("nested").join("new_file.txt");
        let brand_new_dot = d
            .path()
            .join(".")
            .join("nested")
            .join("..")
            .join("nested")
            .join("new_file.txt");
        let new_k1 = crate::tools::edit::lock_key_for_write_path(brand_new).await;
        let new_k2 = crate::tools::edit::lock_key_for_write_path(brand_new_dot).await;
        assert_eq!(new_k1, new_k2);

        let cancel = CancellationToken::new();
        let guard = crate::tools::edit::acquire_edit_lock(&key_direct, &cancel)
            .await
            .expect("first lock acquisition must succeed");
        let blocked = tokio::time::timeout(
            std::time::Duration::from_millis(60),
            crate::tools::edit::acquire_edit_lock(&key_via_dot, &cancel),
        )
        .await;
        assert!(
            blocked.is_err(),
            "concurrent write/edit on normalized identical path must wait while guard is held"
        );
        drop(guard);
        let acquired = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            crate::tools::edit::acquire_edit_lock(&key_via_dot, &cancel),
        )
        .await
        .expect("lock must become available once previous holder drops")
        .expect("lock reacquisition should succeed");
        drop(acquired);
    }

    #[tokio::test]
    async fn write_schema_and_execute_accept_priority_and_require_prior_success() {
        let schema = WriteFileTool.parameters_schema();
        let props = &schema["properties"];
        assert_eq!(props["priority"]["type"], "integer");
        assert_eq!(props["require_prior_success"]["type"], "boolean");
        assert_eq!(props["confirm_last"]["type"], "boolean");
        assert_eq!(props["confirm_last"]["default"], false);
        assert_eq!(schema["required"], json!(["path"]));

        let args =
            r#"{"path":"out.txt","content":"ok\n","priority":7,"require_prior_success":true}"#;
        assert_eq!(WriteFileTool.execution_priority(args), 7);
        assert!(WriteFileTool.require_prior_success(args));

        let d = tempfile::tempdir().unwrap();
        let r = WriteFileTool.execute(args, &ctx(d.path())).await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("out.txt")).unwrap(),
            "ok\n"
        );
    }

    #[tokio::test]
    async fn confirm_last_applies_cached_content_without_resending() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("cached.txt");
        std::fs::write(&target, "original content\n").unwrap();
        crate::tools::write_state::advance_turn_for_dir(d.path());

        let big = "new content line\n".repeat(4000);
        let first_args = json!({"file_path": "cached.txt", "content": big}).to_string();
        let r1 = WriteFileTool.execute(&first_args, &ctx(d.path())).await;
        assert!(r1.is_error, "{}", r1.content);
        assert!(r1.content.contains("confirm_last=true"), "{}", r1.content);
        assert!(r1.content.contains("original content"), "{}", r1.content);
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "original content\n"
        );

        let r2 = WriteFileTool
            .execute(
                r#"{"file_path":"cached.txt","confirm_last":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r2.is_error, "{}", r2.content);
        assert!(r2.content.contains("Overwrote"), "{}", r2.content);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), big);

        // Buffer is cleared after the successful confirmed write.
        let r3 = WriteFileTool
            .execute(
                r#"{"file_path":"cached.txt","confirm_last":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r3.is_error, "{}", r3.content);
        assert!(
            r3.content.contains("staging buffer is empty"),
            "{}",
            r3.content
        );
    }

    #[tokio::test]
    async fn confirm_last_with_content_replaces_cache_and_clears_after_write() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("replace.txt");
        std::fs::write(&target, "old\n").unwrap();
        crate::tools::write_state::advance_turn_for_dir(d.path());

        let r1 = WriteFileTool
            .execute(
                r#"{"path":"replace.txt","content":"first\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r1.is_error, "{}", r1.content);

        let r2 = WriteFileTool
            .execute(
                r#"{"path":"replace.txt","content":"second\n","confirm_last":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r2.is_error, "{}", r2.content);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "second\n");

        let r3 = WriteFileTool
            .execute(
                r#"{"path":"replace.txt","confirm_last":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(
            r3.is_error,
            "buffer must be empty after success: {}",
            r3.content
        );
    }

    #[tokio::test]
    async fn normal_write_success_clears_cached_write() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("normal.txt");
        std::fs::write(&target, "start\n").unwrap();
        crate::tools::write_state::advance_turn_for_dir(d.path());

        let r1 = WriteFileTool
            .execute(
                r#"{"path":"normal.txt","content":"cached\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r1.is_error, "{}", r1.content);

        let r2 = WriteFileTool
            .execute(
                r#"{"path":"normal.txt","content":"direct\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r2.is_error, "{}", r2.content);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "direct\n");

        let r3 = WriteFileTool
            .execute(
                r#"{"path":"normal.txt","confirm_last":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r3.is_error, "{}", r3.content);
    }

    #[tokio::test]
    async fn confirm_last_refuses_when_file_changed_after_intercept() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("changed.txt");
        std::fs::write(&target, "before\n").unwrap();
        crate::tools::write_state::advance_turn_for_dir(d.path());

        let r1 = WriteFileTool
            .execute(
                r#"{"path":"changed.txt","content":"cached\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r1.is_error, "{}", r1.content);

        std::fs::write(&target, "changed externally\n").unwrap();
        let r2 = WriteFileTool
            .execute(
                r#"{"path":"changed.txt","confirm_last":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r2.is_error, "{}", r2.content);
        assert!(r2.content.contains("changed after"), "{}", r2.content);
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "changed externally\n"
        );

        let r3 = WriteFileTool
            .execute(
                r#"{"path":"changed.txt","confirm_last":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r3.is_error, "stale cache must be cleared: {}", r3.content);
    }

    #[tokio::test]
    async fn confirm_last_does_not_bypass_read_for_truncated_file() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("huge.txt");
        let original: String = (1..=1600).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&target, original).unwrap();
        crate::tools::write_state::advance_turn_for_dir(d.path());

        let r1 = WriteFileTool
            .execute(
                r#"{"path":"huge.txt","content":"replacement\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r1.is_error, "{}", r1.content);
        assert!(r1.content.contains("confirm_last=true"), "{}", r1.content);

        // Without reading the remainder, confirm_last cannot bypass the unread guard.
        let r2 = WriteFileTool
            .execute(r#"{"path":"huge.txt","confirm_last":true}"#, &ctx(d.path()))
            .await;
        assert!(r2.is_error, "{}", r2.content);
        assert!(std::fs::read_to_string(&target)
            .unwrap()
            .starts_with("line 1\n"));

        let read = crate::tools::read::ReadFileTool::default()
            .execute(
                r#"{"file_path":"huge.txt","offset":1501,"limit":1500}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!read.is_error, "{}", read.content);

        let r3 = WriteFileTool
            .execute(r#"{"path":"huge.txt","confirm_last":true}"#, &ctx(d.path()))
            .await;
        assert!(!r3.is_error, "{}", r3.content);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "replacement\n");
    }

    #[tokio::test]
    async fn confirm_last_applies_empty_cached_content() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("empty.txt");
        std::fs::write(&target, "non-empty\n").unwrap();
        crate::tools::write_state::advance_turn_for_dir(d.path());

        let r1 = WriteFileTool
            .execute(r#"{"path":"empty.txt","content":""}"#, &ctx(d.path()))
            .await;
        assert!(r1.is_error, "{}", r1.content);

        let r2 = WriteFileTool
            .execute(
                r#"{"path":"empty.txt","confirm_last":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r2.is_error, "{}", r2.content);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "");
    }

    #[tokio::test]
    async fn confirm_last_survives_one_turn_grace() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("grace.txt");
        std::fs::write(&target, "original\n").unwrap();
        crate::tools::write_state::advance_turn_for_dir(d.path());

        let r1 = WriteFileTool
            .execute(
                r#"{"path":"grace.txt","content":"cached\n"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r1.is_error, "{}", r1.content);

        crate::tools::write_state::advance_turn_for_dir(d.path());
        let r2 = WriteFileTool
            .execute(
                r#"{"path":"grace.txt","confirm_last":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r2.is_error, "{}", r2.content);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "cached\n");
    }

    #[tokio::test]
    async fn confirm_last_is_ignored_without_cache() {
        let d = tempfile::tempdir().unwrap();
        // New file: confirm_last has no cache to apply, so it is ignored and content writes normally.
        let r = WriteFileTool
            .execute(
                r#"{"path":"fresh.txt","content":"hello\n","confirm_last":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            std::fs::read_to_string(d.path().join("fresh.txt")).unwrap(),
            "hello\n"
        );

        // Existing unread file: buffer is empty, so confirm_last is ignored and normal intercept applies.
        let existing = d.path().join("existing.txt");
        std::fs::write(&existing, "original\n").unwrap();
        crate::tools::write_state::advance_turn_for_dir(d.path());
        let r2 = WriteFileTool
            .execute(
                r#"{"path":"existing.txt","content":"overwrite\n","confirm_last":true}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(r2.is_error, "{}", r2.content);
        assert!(r2.content.contains("original"), "{}", r2.content);
        assert_eq!(std::fs::read_to_string(&existing).unwrap(), "original\n");
    }
}
