use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use tokio::fs::{File, OpenOptions};
use tokio::io::AsyncWriteExt;

pub const MAX_LOG_BYTES: u64 = 10 * 1024 * 1024; // 10 MB 单文件上限
pub const MAX_LOG_LINES: usize = 2000; // 最多保留 2000 行
pub const MAX_GLOBAL_LOG_FILES: usize = 50; // 全局最多 50 个日志文件
const LOG_FLUSH_BATCH_BYTES: usize = 8 * 1024;
const LOG_FLUSH_MAX_INTERVAL: Duration = Duration::from_millis(250);

/// Log file prefix and suffix pattern for background task logs.
pub const LOG_PREFIX: &str = "jeikcode-back-";
pub const LOG_SUFFIX: &str = ".log";

/// Generate a standardized log file path for a session and PID.
pub fn format_log_filename(session_id: &str, pid: u32) -> String {
    let sanitized_session = sanitize_session_component(session_id);
    format!("{LOG_PREFIX}{sanitized_session}-{pid}{LOG_SUFFIX}")
}

/// 从 `jeikcode-back-<session>-<pid>.log` 文件名中解析出 `(sanitized_session, pid)`。
pub fn parse_log_filename(file_name: &str) -> Option<(&str, u32)> {
    let inner = file_name
        .strip_prefix(LOG_PREFIX)?
        .strip_suffix(LOG_SUFFIX)?;
    let (session_part, pid_part) = inner.rsplit_once('-')?;
    let pid: u32 = pid_part.parse().ok()?;
    Some((session_part, pid))
}

fn count_lines_in_chunk(chunk: &str) -> u64 {
    if chunk.is_empty() {
        return 0;
    }
    chunk.lines().count() as u64
}

/// Sanitize session id for use in filenames.
pub fn sanitize_session_component(session_id: &str) -> String {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        return "default".to_string();
    }
    trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Managed background log writer with 10MB/2000-line rolling window and global LRU enforcement.
pub struct BackgroundLogWriter {
    path: PathBuf,
    file: Option<File>,
    written_bytes: u64,
    total_lines_emitted: u64,
    pending_flush_bytes: usize,
    last_flush_at: Instant,
}

impl BackgroundLogWriter {
    /// Initialize a new log writer for the given session and PID.
    pub async fn create(session_id: &str, pid: u32, initial_output: &str) -> std::io::Result<Self> {
        let temp_dir = std::env::temp_dir();
        // 1. Enforce global LRU pool quota (max 50 files) before creating a new one
        enforce_global_lru_pool(&temp_dir, MAX_GLOBAL_LOG_FILES).await;

        let filename = format_log_filename(session_id, pid);
        let path = temp_dir.join(filename);

        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
            .await?;

        let mut written_bytes = 0;
        let total_lines_emitted = count_lines_in_chunk(initial_output);
        if !initial_output.is_empty() {
            file.write_all(initial_output.as_bytes()).await?;
            file.flush().await?;
            written_bytes = initial_output.len() as u64;
        }

        Ok(Self {
            path,
            file: Some(file),
            written_bytes,
            total_lines_emitted,
            pending_flush_bytes: 0,
            last_flush_at: Instant::now(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn path_display(&self) -> String {
        crate::pathnorm::to_display(&self.path)
    }

    /// 单调递增逻辑总行数（不受磁盘滚动截断重写影响）。
    pub fn total_lines_emitted(&self) -> u64 {
        self.total_lines_emitted
    }

    /// 主动刷盘当前缓冲写入，供停机/巡检/退出收口时调用。
    pub async fn flush(&mut self) -> std::io::Result<()> {
        if let Some(ref mut file) = self.file {
            file.flush().await?;
        }
        self.pending_flush_bytes = 0;
        self.last_flush_at = Instant::now();
        Ok(())
    }

    /// 在任务终结/强杀并排空全部剩余字节后，向日志文件末尾物理写入终止印章并关闭句柄。
    pub async fn stamp_termination(&mut self, stamp_body: &str) -> std::io::Result<()> {
        if let Some(ref mut file) = self.file {
            let block = format!(
                "\n--------------------------------------------------------------------------------\n{stamp_body}\n--------------------------------------------------------------------------------\n"
            );
            file.write_all(block.as_bytes()).await?;
            file.flush().await?;
            self.written_bytes += block.len() as u64;
            self.total_lines_emitted += count_lines_in_chunk(&block);
        }
        self.pending_flush_bytes = 0;
        self.last_flush_at = Instant::now();
        self.file = None;
        Ok(())
    }

    /// Append a chunk of stdout/stderr data to the log file.
    pub async fn append(&mut self, chunk: &str) -> std::io::Result<()> {
        if chunk.is_empty() {
            return Ok(());
        }

        self.total_lines_emitted += count_lines_in_chunk(chunk);

        if let Some(ref mut file) = self.file {
            file.write_all(chunk.as_bytes()).await?;
            self.written_bytes += chunk.len() as u64;
            self.pending_flush_bytes += chunk.len();
            if self.pending_flush_bytes >= LOG_FLUSH_BATCH_BYTES
                || self.last_flush_at.elapsed() >= LOG_FLUSH_MAX_INTERVAL
            {
                file.flush().await?;
                self.pending_flush_bytes = 0;
                self.last_flush_at = Instant::now();
            }
        }

        // Check if rolling truncation is needed (exceeds 10MB)
        if self.written_bytes > MAX_LOG_BYTES {
            self.perform_rolling_truncation().await?;
        }

        Ok(())
    }

    /// Truncate file when exceeding size limit, keeping head context and the latest 2000 lines.
    pub async fn perform_rolling_truncation(&mut self) -> std::io::Result<()> {
        // Temporarily close handle to rewrite the file safely
        if let Some(mut f) = self.file.take() {
            let _ = f.flush().await;
        }
        self.pending_flush_bytes = 0;

        if let Ok(content) = tokio::fs::read_to_string(&self.path).await {
            let lines: Vec<&str> = content.lines().collect();
            if lines.len() > MAX_LOG_LINES {
                // Keep the first 50 lines (header/startup) and the latest 1950 lines
                let head_count = 50.min(lines.len());
                let tail_count = MAX_LOG_LINES.saturating_sub(head_count);

                let head = &lines[..head_count];
                let tail = &lines[lines.len().saturating_sub(tail_count)..];

                let mut truncated = String::with_capacity(head_count * 80 + tail_count * 80 + 100);
                for l in head {
                    truncated.push_str(l);
                    truncated.push('\n');
                }
                truncated
                    .push_str("\n... [middle lines truncated by jeikcode log rolling] ...\n\n");
                for l in tail {
                    truncated.push_str(l);
                    truncated.push('\n');
                }

                tokio::fs::write(&self.path, truncated.as_bytes()).await?;
                self.written_bytes = truncated.len() as u64;
            }
        }

        // Reopen in append mode
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .await
            .ok();
        self.last_flush_at = Instant::now();

        Ok(())
    }
}

/// 判断日志文件名对应的后台任务是否仍在 OS 或活跃会话中运行（豁免 LRU 淘汰）。
fn is_log_protected_from_lru(file_name: &str) -> bool {
    let Some((session_component, pid)) = parse_log_filename(file_name) else {
        return false;
    };
    if crate::process_utils::pid_is_alive(pid) {
        return true;
    }
    #[cfg(feature = "tools")]
    if crate::tools::bash_runtime::has_active_session_or_pid(session_component, pid) {
        return true;
    }
    #[cfg(not(feature = "tools"))]
    let _ = session_component;
    false
}

/// Enforce global log quota across the temp directory by evicting oldest non-protected files (LRU by mtime).
pub async fn enforce_global_lru_pool(dir: &Path, max_allowed: usize) {
    let mut entries = Vec::new();
    let mut protected_count = 0usize;

    let mut read_dir = match tokio::fs::read_dir(dir).await {
        Ok(rd) => rd,
        Err(_) => return,
    };

    while let Ok(Some(entry)) = read_dir.next_entry().await {
        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();
        if name_str.starts_with(LOG_PREFIX) && name_str.ends_with(LOG_SUFFIX) {
            if let Ok(meta) = entry.metadata().await {
                if meta.is_file() {
                    if is_log_protected_from_lru(&name_str) {
                        protected_count += 1;
                        continue;
                    }
                    let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    entries.push((entry.path(), mtime));
                }
            }
        }
    }

    let total = protected_count + entries.len();
    if total > max_allowed {
        // Sort oldest evictable first
        entries.sort_by_key(|(_, mtime)| *mtime);
        let evict_count = (total - max_allowed).min(entries.len());
        for (path, _) in entries.into_iter().take(evict_count) {
            let _ = tokio::fs::remove_file(path).await;
        }
    }
}

/// Delete all log files belonging to a specific session_id.
pub async fn cleanup_session_logs(session_id: &str) -> usize {
    let temp_dir = std::env::temp_dir();
    let sanitized = sanitize_session_component(session_id);
    let session_prefix = format!("{LOG_PREFIX}{sanitized}-");

    let mut removed = 0;
    let mut read_dir = match tokio::fs::read_dir(&temp_dir).await {
        Ok(rd) => rd,
        Err(_) => return 0,
    };

    while let Ok(Some(entry)) = read_dir.next_entry().await {
        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();
        if name_str.starts_with(&session_prefix) && name_str.ends_with(LOG_SUFFIX) {
            if tokio::fs::remove_file(entry.path()).await.is_ok() {
                removed += 1;
            }
        }
    }

    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_log_filename_formatting_and_sanitization() {
        assert_eq!(
            format_log_filename("sess-123", 456),
            "jeikcode-back-sess-123-456.log"
        );
        assert_eq!(
            format_log_filename("  ", 456),
            "jeikcode-back-default-456.log"
        );
        assert_eq!(
            format_log_filename("sess/abc:1", 789),
            "jeikcode-back-sess_abc_1-789.log"
        );
    }

    fn next_dead_pid(cursor: &mut u32) -> u32 {
        while crate::process_utils::pid_is_alive(*cursor) {
            *cursor = cursor.saturating_add(1);
        }
        let pid = *cursor;
        *cursor = cursor.saturating_add(1);
        pid
    }

    #[tokio::test]
    async fn test_lru_cleanup_evicts_oldest_files() {
        let dir = tempfile::tempdir().unwrap();
        let dir_path = dir.path();

        // 选用未占用的 PID 命名样本文件，避免 Unix 平台碰撞 init(1)/kthreadd(2) 被误豁免淘汰。
        let mut cursor = 900_001u32;
        let files: Vec<PathBuf> = (0..3)
            .map(|_| {
                let dead_pid = next_dead_pid(&mut cursor);
                dir_path.join(format!("{LOG_PREFIX}test-{dead_pid}{LOG_SUFFIX}"))
            })
            .collect();

        // Create 3 files
        for p in &files {
            tokio::fs::write(p, b"data").await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        // Limit to 2 files -> oldest must be deleted
        enforce_global_lru_pool(dir_path, 2).await;

        assert!(!files[0].exists());
        assert!(files[1].exists());
        assert!(files[2].exists());
    }

    #[tokio::test]
    async fn test_cleanup_session_logs_matches_session_id() {
        let temp = std::env::temp_dir();
        let s1_file = temp.join(format!("{LOG_PREFIX}unit-sess-a-991{LOG_SUFFIX}"));
        let s2_file = temp.join(format!("{LOG_PREFIX}unit-sess-b-992{LOG_SUFFIX}"));

        tokio::fs::write(&s1_file, b"s1").await.unwrap();
        tokio::fs::write(&s2_file, b"s2").await.unwrap();

        let count = cleanup_session_logs("unit-sess-a").await;
        assert!(count >= 1);
        assert!(!s1_file.exists());
        assert!(s2_file.exists());

        let _ = tokio::fs::remove_file(s2_file).await;
    }

    #[tokio::test]
    async fn test_monotonic_total_lines_survives_rolling_truncation_and_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("jeikcode-back-mono-12345.log");
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&log_path)
            .await
            .unwrap();
        let mut writer = BackgroundLogWriter {
            path: log_path.clone(),
            file: Some(file),
            written_bytes: 0,
            total_lines_emitted: 0,
            pending_flush_bytes: 0,
            last_flush_at: Instant::now(),
        };
        let mut chunk = String::new();
        for i in 1..=2500 {
            chunk.push_str(&format!("line {i}\n"));
        }
        writer.append(&chunk).await.unwrap();
        assert_eq!(writer.total_lines_emitted(), 2500);
        // 触发磁盘滚动截断后，逻辑总行数仍只增不减，并在印章写入后再递增。
        writer.perform_rolling_truncation().await.unwrap();
        assert_eq!(writer.total_lines_emitted(), 2500);
        writer.append("tail line\n").await.unwrap();
        assert_eq!(writer.total_lines_emitted(), 2501);
        writer
            .stamp_termination("[jeikcode] 🛑 Terminated by User")
            .await
            .unwrap();
        assert!(writer.total_lines_emitted() > 2501);
        let disk = tokio::fs::read_to_string(&log_path).await.unwrap();
        assert!(disk.contains("[jeikcode] 🛑 Terminated by User"));
    }

    #[tokio::test]
    async fn test_lru_cleanup_protects_live_pid_files() {
        let dir = tempfile::tempdir().unwrap();
        let dir_path = dir.path();
        let live_pid = std::process::id();
        let live_file = dir_path.join(format!("{LOG_PREFIX}live-sess-{live_pid}{LOG_SUFFIX}"));
        let mut cursor = 910_001u32;
        let dead_pid_old = next_dead_pid(&mut cursor);
        let dead_pid_new = next_dead_pid(&mut cursor);
        let dead_old = dir_path.join(format!("{LOG_PREFIX}dead-sess-{dead_pid_old}{LOG_SUFFIX}"));
        let dead_new = dir_path.join(format!("{LOG_PREFIX}dead-sess-{dead_pid_new}{LOG_SUFFIX}"));

        tokio::fs::write(&live_file, b"alive").await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        tokio::fs::write(&dead_old, b"dead1").await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        tokio::fs::write(&dead_new, b"dead2").await.unwrap();

        // 虽然 `live_file` mtime 最老，但 PID 仍在操作系统运行，必须被免疫保留；改为淘汰最老死进程日志。
        enforce_global_lru_pool(dir_path, 2).await;
        assert!(live_file.exists());
        assert!(!dead_old.exists());
        assert!(dead_new.exists());
    }
}
