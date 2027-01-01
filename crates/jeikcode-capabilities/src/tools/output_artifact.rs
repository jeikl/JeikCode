//! Content-addressed storage for full tool outputs — large blobs indexed by
//! sha256 hash, one directory per session. Conversation carries only previews;
//! full outputs live on disk, deduplicated by content.

use super::call_target::CallTargetTracker;
use crate::tools::artifact_watchdog::{ArtifactWatchdog, GLOBAL_MAX_CAPACITY};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

/// 16 lowercase hex chars of sha256 — deterministic content id (dedup + cache-safe).
pub fn artifact_id(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut s = String::with_capacity(16);
    for b in &digest[..8] {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn is_valid_id(id: &str) -> bool {
    (id.len() == 16 || id.len() == 64)
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Content-addressed store for full tool outputs.
///
/// Legacy mode writes 16-hex files inside a per-session `.artifacts/` directory;
/// when backed by [`GlobalBlobStore`] (Stage 3 `data/blobs/`), new writes emit
/// 64-hex SHA-256 digests into the global deduplicated pool while reads stay
/// backwards-compatible with existing 16-hex `.artifacts/` files.
pub struct ArtifactStore {
    dir: PathBuf,
    watchdog: Option<Arc<ArtifactWatchdog>>,
    #[cfg(all(feature = "session", feature = "codeintel"))]
    global_blobs: Option<Arc<crate::session::blob_store::GlobalBlobStore>>,
}

impl ArtifactStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            watchdog: Some(ArtifactWatchdog::global()),
            #[cfg(all(feature = "session", feature = "codeintel"))]
            global_blobs: None,
        }
    }

    pub fn new_standalone(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            watchdog: None,
            #[cfg(all(feature = "session", feature = "codeintel"))]
            global_blobs: None,
        }
    }

    pub fn with_watchdog(dir: impl Into<PathBuf>, watchdog: Arc<ArtifactWatchdog>) -> Self {
        Self {
            dir: dir.into(),
            watchdog: Some(watchdog),
            #[cfg(all(feature = "session", feature = "codeintel"))]
            global_blobs: None,
        }
    }

    /// Construct an artifact store writing new blobs to `data/blobs/` while keeping
    /// legacy `dir` readable for historical 16-hex `artifact://` handles.
    #[cfg(all(feature = "session", feature = "codeintel"))]
    pub fn new_global(dir: impl Into<PathBuf>, blobs_dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        match crate::session::blob_store::GlobalBlobStore::open_shared(blobs_dir) {
            Ok(global_blobs) => Self {
                dir,
                watchdog: None,
                global_blobs: Some(global_blobs),
            },
            Err(error) => {
                let in_sqlite = dir
                    .parent()
                    .and_then(crate::session::sqlite_context_for_bucket)
                    .is_some();
                if in_sqlite {
                    tracing::warn!(
                        target: "jeikcode::blob_store",
                        %error,
                        "failed to open global blob store in sqlite mode; keeping handle fail-closed"
                    );
                    return Self {
                        dir,
                        watchdog: None,
                        global_blobs: None,
                    };
                }
                tracing::warn!(
                    target: "jeikcode::blob_store",
                    %error,
                    "failed to open global blob store; falling back to per-session artifact dir"
                );
                Self::new(dir)
            }
        }
    }

    pub fn put(&self, bytes: &[u8]) -> std::io::Result<String> {
        #[cfg(all(feature = "session", feature = "codeintel"))]
        if let Some(store) = &self.global_blobs {
            return store.put_typed(
                bytes,
                crate::session::blob_store::BlobKind::ToolArtifact,
                None,
            );
        }
        let id = artifact_id(bytes);
        let path = self.dir.join(&id);
        if !path.exists() {
            std::fs::create_dir_all(&self.dir)?;
            let stored = encode_for_storage(bytes);
            // Write to a temp sibling then rename → readers never see a partial file.
            let tmp = self.dir.join(format!("{id}.tmp"));
            std::fs::write(&tmp, stored.as_ref())?;
            std::fs::rename(&tmp, &path)?;
            if let Some(wd) = &self.watchdog {
                // Capacity is disk capacity: count the compressed bytes actually stored.
                wd.record_addition(stored.len() as u64);
            }
        }
        Ok(id)
    }

    /// Protect an artifact from ROUTINE watchdog eviction (compaction archives).
    ///
    /// The marker is a zero-byte `<id>.pin` sibling. The global watchdog skips pinned
    /// artifacts in its periodic 30% cycle and only considers them last when the hard
    /// 7 GiB ceiling forces an emergency eviction. Idempotent.
    pub fn pin(&self, id: &str) -> std::io::Result<()> {
        if !is_valid_id(id) {
            return Ok(());
        }
        #[cfg(all(feature = "session", feature = "codeintel"))]
        if id.len() == 64 {
            if let Some(store) = &self.global_blobs {
                return store.set_pinned(id, true);
            }
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(self.dir.join(format!("{id}.pin")), b"")
    }

    /// 解除归档的 `.pin` 保护标记（供作废或覆盖预压缩暂存时释放磁盘配额）。
    pub fn unpin(&self, id: &str) -> std::io::Result<()> {
        if !is_valid_id(id) {
            return Ok(());
        }
        #[cfg(all(feature = "session", feature = "codeintel"))]
        if id.len() == 64 {
            if let Some(store) = &self.global_blobs {
                return store.set_pinned(id, false);
            }
            return Ok(());
        }
        let path = self.dir.join(format!("{id}.pin"));
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub fn get(&self, id: &str, offset: usize, limit: usize) -> std::io::Result<Option<Vec<u8>>> {
        if !is_valid_id(id) {
            return Ok(None);
        }
        #[cfg(all(feature = "session", feature = "codeintel"))]
        if id.len() == 64 {
            return match &self.global_blobs {
                Some(store) => store.get_slice(id, offset, limit),
                None => Ok(None),
            };
        }
        let path = self.dir.join(id);
        let mut bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        // Large UTF-8 artifacts use a private header + gzip payload. The header
        // (not the gzip magic alone) is what makes detection unambiguous: a
        // binary artifact may legitimately start with `1f 8b`, but it cannot
        // start with the full JEIKCODE marker by accident in practice.
        if bytes.len() >= ARTIFACT_GZIP_HEADER_LEN && bytes.starts_with(ARTIFACT_GZIP_MAGIC) {
            let expected = u64::from_le_bytes(
                bytes[ARTIFACT_GZIP_MAGIC.len()..ARTIFACT_GZIP_HEADER_LEN]
                    .try_into()
                    .expect("fixed 8-byte length"),
            ) as usize;
            let mut decoded = Vec::new();
            GzDecoder::new(&bytes[ARTIFACT_GZIP_HEADER_LEN..]).read_to_end(&mut decoded)?;
            if decoded.len() != expected {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "artifact gzip length mismatch",
                ));
            }
            bytes = decoded;
        }
        // Touch mtime on access so this artifact is marked recently used (true cross-platform LRU).
        touch_mtime(&path);

        let start = offset.min(bytes.len());
        let end = start.saturating_add(limit).min(bytes.len());
        Ok(Some(bytes[start..end].to_vec()))
    }

    /// Logical byte length of the stored artifact (the original bytes, before
    /// any on-disk gzip compression). `Ok(None)` for a missing file or an id
    /// that isn't `[0-9a-f]{16}`.
    pub fn size(&self, id: &str) -> std::io::Result<Option<u64>> {
        if !is_valid_id(id) {
            return Ok(None);
        }
        #[cfg(all(feature = "session", feature = "codeintel"))]
        if id.len() == 64 {
            return match &self.global_blobs {
                Some(store) => store.size(id),
                None => Ok(None),
            };
        }
        let path = self.dir.join(id);
        let metadata = match std::fs::metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if metadata.len() < ARTIFACT_GZIP_HEADER_LEN as u64 {
            return Ok(Some(metadata.len()));
        }
        let mut header = [0u8; ARTIFACT_GZIP_HEADER_LEN];
        let mut file = std::fs::File::open(&path)?;
        if file.read_exact(&mut header).is_err() || !header.starts_with(ARTIFACT_GZIP_MAGIC) {
            return Ok(Some(metadata.len()));
        }
        Ok(Some(u64::from_le_bytes(
            header[ARTIFACT_GZIP_MAGIC.len()..ARTIFACT_GZIP_HEADER_LEN]
                .try_into()
                .expect("fixed 8-byte length"),
        )))
    }
}

/// Text artifacts at or above 64 KiB are gzip-compressed on disk. The artifact
/// id still hashes the original bytes, so ids and dedup stay stable; `get`
/// transparently restores the original bytes. Binary data is never compressed.
const ARTIFACT_GZIP_THRESHOLD: usize = 64 * 1024;
const ARTIFACT_GZIP_MAGIC: &[u8] = b"JEIKCODE-GZIP-V1\0";
const ARTIFACT_GZIP_HEADER_LEN: usize = ARTIFACT_GZIP_MAGIC.len() + 8;

fn encode_for_storage(bytes: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if bytes.len() < ARTIFACT_GZIP_THRESHOLD || std::str::from_utf8(bytes).is_err() {
        return std::borrow::Cow::Borrowed(bytes);
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    if encoder.write_all(bytes).is_err() {
        return std::borrow::Cow::Borrowed(bytes);
    }
    let Ok(compressed) = encoder.finish() else {
        return std::borrow::Cow::Borrowed(bytes);
    };
    if compressed.len() + ARTIFACT_GZIP_HEADER_LEN >= bytes.len() {
        return std::borrow::Cow::Borrowed(bytes);
    }
    let mut stored = Vec::with_capacity(ARTIFACT_GZIP_HEADER_LEN + compressed.len());
    stored.extend_from_slice(ARTIFACT_GZIP_MAGIC);
    stored.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    stored.extend_from_slice(&compressed);
    std::borrow::Cow::Owned(stored)
}

/// Touch mtime to current timestamp on access (best effort, zero fail impact).
fn touch_mtime(path: &std::path::Path) {
    if let Ok(file) = std::fs::File::options().write(true).open(path) {
        let times = std::fs::FileTimes::new().set_modified(std::time::SystemTime::now());
        let _ = file.set_times(times);
    }
}

/// Default compression threshold: results larger than this (bytes) are replaced
/// by a head/tail preview plus an artifact-backed retrieval handle. This const
/// is only the FALLBACK when no config value is present — the shipped config
/// default is 64 KiB (`[tools.tool_output] max_bytes`). `read_file` self-caps at
/// 65 KiB and opts out via `never_truncate_result()`, so a default page is not
/// folded into fetch_output. Configurable per instance via
/// [`ArtifactMiddleware::with_threshold_bytes`]; `0` disables compression.
/// 基于模型有效输入预算的连续自适应输出预算（任意窗口）：
/// - 锚点 `256K`（有效预算 `W = 236_000`）→ 40 KiB；`1M`（`W = 980_000`）→ 50 KiB 封顶；
/// - 对数线性曲线适应任意窗口，小窗叠加 `0.8 × W` bytes 安全护栏（≈ 20% 上下文 token）；
/// - `read` 在 `256K` 及以上封顶 `2000 行 / 50 KiB`；预览随阈值连续缩放。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdaptiveToolOutputBudgets {
    /// L0 通用工具（含 `web_fetch`、`mcp__*` 等）单次直通/折叠门槛（字节）。
    pub general_fold_bytes: usize,
    /// 终端（`bash`）直通/折叠门槛（字节）。
    pub terminal_fold_bytes: usize,
    /// `grep` 目录 `content` 模式直通门槛（字节）。
    pub grep_inline_bytes: usize,
    /// `grep` 单文件/非降级分支硬上限（字节，上限 50 KiB）。
    pub grep_hard_bytes: usize,
    /// `grep` 单行显示最大字符数（`>= 256K`: 1000；随窗口升至 2000）。
    pub grep_line_chars: usize,
    /// `glob` 输出字节上限（字节）。
    pub glob_bytes: usize,
    /// `read` 本地源码默认单页行数上限（`>= 256K`: 2000 行）。
    pub read_line_limit: usize,
    /// `read` 本地源码单页字节上限（上限 50 KiB）。
    pub read_byte_budget: usize,
    /// 折叠预览：成功态头部体字节。
    pub preview_head_bytes: usize,
    /// 折叠预览：成功态尾部字节。
    pub preview_tail_bytes: usize,
    /// 折叠预览：失败态头部字节（较小）。
    pub preview_error_head_bytes: usize,
    /// 折叠预览：失败态尾部字节（较大，完整保留堆栈）。
    pub preview_tail_error_bytes: usize,
}

#[inline]
fn round_to_50(lines: f64) -> usize {
    (((lines / 50.0).round() as isize).max(0) as usize) * 50
}

/// 以 `256K`（有效预算 `W = 236_000`）为 40 KiB 锚点、`1M`（`W = 980_000`）为 50 KiB 封顶的
/// 对数线性连续曲线（任意窗口）；小窗口叠加 `floor(0.8 × W / 1024)` KiB 安全护栏。
/// grep 单行显示字符上限（500–2000，100 步进）：
/// ≤64K 贴底 500；64K→128K 慢升到 700；128K→256K 加速升到 1500；
/// 256K→512K 缓升到 1700；512K→1M 升到 2000 封顶。未知窗口 0 按 256K 锚点。
fn adaptive_grep_line_chars(context_window: u32) -> usize {
    fn lerp(x: f64, x0: f64, y0: f64, x1: f64, y1: f64) -> f64 {
        let t = ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
        y0 + t * (y1 - y0)
    }
    let w = if context_window == 0 {
        256_000.0
    } else {
        context_window as f64
    };
    let raw = if w <= 65_536.0 {
        500.0
    } else if w <= 131_072.0 {
        lerp(w, 65_536.0, 500.0, 131_072.0, 700.0)
    } else if w <= 262_144.0 {
        lerp(w, 131_072.0, 700.0, 262_144.0, 1500.0)
    } else if w <= 524_288.0 {
        lerp(w, 262_144.0, 1500.0, 524_288.0, 1700.0)
    } else {
        lerp(w, 524_288.0, 1700.0, 1_048_576.0, 2000.0)
    };
    ((raw / 100.0).round() * 100.0).clamp(500.0, 2000.0) as usize
}

pub fn adaptive_tool_output_budgets(context_window: u32) -> AdaptiveToolOutputBudgets {
    const ANCHOR_EFFECTIVE_BUDGET: f64 = 236_000.0;
    const ONE_M_EFFECTIVE_BUDGET: f64 = 980_000.0;
    let effective_budget = if context_window == 0 {
        ANCHOR_EFFECTIVE_BUDGET
    } else {
        let reserve = 20_000u32.min(context_window / 4);
        (context_window.saturating_sub(reserve)) as f64
    };
    let ratio = (effective_budget / ANCHOR_EFFECTIVE_BUDGET).max(1e-9);
    let ln_span = (ONE_M_EFFECTIVE_BUDGET / ANCHOR_EFFECTIVE_BUDGET).ln();
    let raw_core_kib = 40.0 + 10.0 * ratio.ln() / ln_span;
    let raw_core_kib = raw_core_kib.round().clamp(2.0, 50.0) as usize;
    let safety_kib = (((0.8 * effective_budget) / 1024.0).floor() as usize).max(2);
    let core_kib = raw_core_kib.min(safety_kib).max(2);

    let general_fold_bytes = core_kib * 1024;
    let terminal_fold_bytes = core_kib * 1024;
    let grep_inline_bytes = core_kib * 1024;
    let grep_hard_bytes = core_kib.saturating_add(10).min(50) * 1024;
    let grep_line_chars = adaptive_grep_line_chars(context_window);
    let glob_bytes = core_kib * 1024;

    let read_scale = ratio.powf(0.25).min(1.0);
    let read_line_limit = round_to_50(2000.0 * read_scale).clamp(200, 2000);
    let read_byte_kib = ((50.0 * ratio.powf(0.10).min(1.0)).round() as usize).clamp(28, 50);
    let read_byte_budget = read_byte_kib.min(safety_kib).max(2) * 1024;

    // 预留 1 KiB 给 marker；成功态 40%/60%，失败态 25%/75%。
    let preview_total_kib = core_kib.saturating_sub(1).max(2);
    let preview_head_kib = ((preview_total_kib as f64) * 0.40).round() as usize;
    let preview_tail_kib = preview_total_kib.saturating_sub(preview_head_kib);
    let preview_error_head_kib = ((preview_total_kib as f64) * 0.25).round() as usize;
    let preview_tail_error_kib = preview_total_kib.saturating_sub(preview_error_head_kib);

    AdaptiveToolOutputBudgets {
        general_fold_bytes,
        terminal_fold_bytes,
        grep_inline_bytes,
        grep_hard_bytes,
        grep_line_chars,
        glob_bytes,
        read_line_limit,
        read_byte_budget,
        preview_head_bytes: preview_head_kib * 1024,
        preview_tail_bytes: preview_tail_kib * 1024,
        preview_error_head_bytes: preview_error_head_kib * 1024,
        preview_tail_error_bytes: preview_tail_error_kib * 1024,
    }
}

/// 通用工具默认折叠门槛（未知窗口按 256K 锚点：40 KiB）。
pub const THRESHOLD_BYTES: usize = 40 * 1024;
/// 终端工具默认折叠门槛（未知窗口按 256K 锚点：40 KiB）。
pub const TERMINAL_THRESHOLD_BYTES: usize = 40 * 1024;
/// MCP 工具默认折叠门槛（与通用工具自适应锚点对齐）。
/// Stable marker substring embedded in a conversation-visible result when the complete
/// tool output was replaced by an artifact-backed preview.
pub const ARTIFACT_TRUNCATION_MARKER_PREFIX: &str = "section of output folded";

/// Detect if a tool result indicates a command failure / error state (exit code != 0).
fn is_failure_outcome(result: &jeikcode_kernel::tool::ToolResult) -> bool {
    if result.is_error {
        return true;
    }
    if let Some(pos) = result.content.rfind("[exit code ") {
        let after = &result.content[pos + 11..];
        if let Some(end) = after.find(']') {
            let code_str = after[..end].trim();
            if let Ok(code) = code_str.parse::<i32>() {
                return code != 0;
            }
        }
    }
    false
}

/// Largest char-boundary index ≤ n.
fn head_boundary(s: &str, n: usize) -> usize {
    let mut i = n.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Smallest char-boundary index ≥ (len - n).
fn tail_start(s: &str, n: usize) -> usize {
    let mut i = s.len().saturating_sub(n);
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

pub struct ArtifactMiddleware {
    store: Arc<ArtifactStore>,
    /// 当前窗口预算快照（未绑定共享窗口时使用；绑定共享窗口时实时重算）。
    budgets: AdaptiveToolOutputBudgets,
    /// Compression threshold for THIS instance. `0` disables compression.
    threshold_bytes: usize,
    /// Earlier line for terminal (shell) tools — their effective line is
    /// `min(threshold_bytes, this)`. `0` drops the terminal early line
    /// (terminal tools then follow `threshold_bytes`). Defaults to
    /// [`TERMINAL_THRESHOLD_BYTES`] unless overridden by env.
    terminal_threshold_bytes: usize,
    /// 可选共享模型上下文窗口句柄；运行中热切换模型时实时生效（未设置显式覆盖的维度）。
    shared_context_window: Option<Arc<AtomicU32>>,
    /// 显式阈值覆盖（env / 测试注入），一旦设置优先于 `shared_context_window`。
    threshold_override: Option<usize>,
    terminal_threshold_override: Option<usize>,

    /// Tool names whose output must reach the model verbatim (never
    /// compressed), configured via `[tools.tool_output] no_fold_tools`.
    /// Batch-friendly: every listed tool name opts out of compression, on top
    /// of the intrinsic `Tool::never_truncate_result()` contract.
    no_fold_tools: std::collections::HashSet<String>,
    tracker: CallTargetTracker,
}

impl ArtifactMiddleware {
    pub fn new(store: Arc<ArtifactStore>) -> Self {
        let budgets = adaptive_tool_output_budgets(0);
        Self {
            store,
            budgets,
            threshold_bytes: THRESHOLD_BYTES,
            terminal_threshold_bytes: TERMINAL_THRESHOLD_BYTES,
            shared_context_window: None,
            threshold_override: None,
            terminal_threshold_override: None,
            no_fold_tools: std::collections::HashSet::new(),
            tracker: CallTargetTracker::default(),
        }
    }

    /// 按模型配置窗口一次性应用自适应阈值（后续可再叠加显式覆盖）。
    pub fn with_context_window(mut self, context_window: u32) -> Self {
        let budgets = adaptive_tool_output_budgets(context_window);
        self.budgets = budgets;
        self.threshold_bytes = budgets.general_fold_bytes;
        self.terminal_threshold_bytes = budgets.terminal_fold_bytes;
        self
    }

    fn current_budgets(&self) -> AdaptiveToolOutputBudgets {
        if let Some(shared) = &self.shared_context_window {
            return adaptive_tool_output_budgets(shared.load(Ordering::Acquire));
        }
        self.budgets
    }

    /// 绑定由 runtime 共享的模型上下文窗口，在未配置显式 env 覆盖时实时响应运行期模型切换。
    pub fn with_shared_context_window(mut self, context_window: Arc<AtomicU32>) -> Self {
        let cur = context_window.load(Ordering::Acquire);
        self.shared_context_window = Some(context_window);
        self.with_context_window(cur)
    }

    /// Override the compression threshold for this instance (bytes). `0`
    /// disables compression — every result passes through verbatim.
    pub fn with_threshold_bytes(mut self, bytes: usize) -> Self {
        self.threshold_bytes = bytes;
        self.threshold_override = Some(bytes);
        self
    }

    /// Override the terminal early line for this instance (bytes). `0` drops
    /// the early line — terminal tools then follow the general threshold.
    pub fn with_terminal_threshold_bytes(mut self, bytes: usize) -> Self {
        self.terminal_threshold_bytes = bytes;
        self.terminal_threshold_override = Some(bytes);
        self
    }

    fn effective_thresholds(&self) -> (usize, usize) {
        if let Some(shared) = &self.shared_context_window {
            let budgets = self.current_budgets();
            (
                self.threshold_override
                    .unwrap_or(budgets.general_fold_bytes),
                self.terminal_threshold_override
                    .unwrap_or(budgets.terminal_fold_bytes),
            )
        } else {
            (self.threshold_bytes, self.terminal_threshold_bytes)
        }
    }

    pub fn with_target_tracker(mut self, tracker: CallTargetTracker) -> Self {
        self.tracker = tracker;
        self
    }

    /// Batch-register tool names that are exempt from folding (config-driven
    /// whitelist). Empty/duplicate names are ignored.
    pub fn with_no_fold_tools<I: IntoIterator<Item = String>>(mut self, names: I) -> Self {
        self.no_fold_tools = names
            .into_iter()
            .filter(|n| !n.trim().is_empty())
            .map(|n| n.trim().to_string())
            .collect();
        self
    }

    /// 将单条超限内容懒落盘写入 `ArtifactStore` 并替换为头尾预览 + `artifact://` 句柄。
    fn fold_content_with_preview(
        &self,
        content: &str,
        raw_for_store: &str,
        existing_artifact_id: Option<String>,
        is_failure: bool,
        threshold_bytes: usize,
        batch_reason: Option<&str>,
    ) -> String {
        let budgets = self.current_budgets();
        let head_budget = if is_failure {
            budgets.preview_error_head_bytes
        } else {
            budgets.preview_head_bytes
        };
        let tail_budget = if is_failure {
            budgets.preview_tail_error_bytes
        } else {
            budgets.preview_tail_bytes
        };
        // 显式降低阈值（env/测试）时，预览总预算也按阈值收敛，预留 1 KiB marker；
        // 防止大窗口预览（head+tail）反而大于小阈值导致折叠后体积变大或首尾重叠。
        let preview_total = (head_budget + tail_budget)
            .min(threshold_bytes.saturating_sub(1024))
            .max(256);
        let (head_budget, tail_budget) = if is_failure {
            let head = ((preview_total as f64) * 0.25).round() as usize;
            (head, preview_total.saturating_sub(head))
        } else {
            let head = ((preview_total as f64) * 0.40).round() as usize;
            (head, preview_total.saturating_sub(head))
        };
        let head_end = head_boundary(content, head_budget);
        let tail_begin = tail_start(content, tail_budget);
        let head = &content[..head_end];
        let tail = &content[tail_begin..];
        let elided_content = if tail_begin >= head_end {
            &content[head_end..tail_begin]
        } else {
            ""
        };
        let elided_lines = elided_content.lines().count();
        let total_lines = content.lines().count();
        let total_bytes = raw_for_store.len();
        let reason_prefix = batch_reason.map(|r| format!("{r}: ")).unwrap_or_default();

        if (raw_for_store.len() as u64) > GLOBAL_MAX_CAPACITY {
            let position_desc = if !head.is_empty() && !tail.is_empty() {
                format!(
                    "{reason_prefix}Middle section of output folded ({elided_lines} of {total_lines} lines elided, {total_bytes} bytes total)"
                )
            } else {
                format!(
                    "{reason_prefix}Subsequent section of output folded ({elided_lines} of {total_lines} lines truncated, {total_bytes} bytes total)"
                )
            };
            let marker = format!(
                "\n\n[{position_desc}. Full output unavailable (exceeds {GLOBAL_MAX_CAPACITY}-byte artifact ceiling).]\n\n"
            );
            return format!("{head}{marker}{tail}");
        }

        let artifact_id =
            existing_artifact_id.or_else(|| self.store.put(raw_for_store.as_bytes()).ok());
        let marker = match artifact_id {
            Some(id) => {
                let position_desc = if !head.is_empty() && !tail.is_empty() {
                    format!(
                        "{reason_prefix}Middle section of output folded ({elided_lines} of {total_lines} lines elided, {total_bytes} bytes total)"
                    )
                } else {
                    format!(
                        "{reason_prefix}Subsequent section of output folded ({elided_lines} of {total_lines} lines truncated, {total_bytes} bytes total)"
                    )
                };
                format!(
                    "\n\n[{position_desc}, saved as artifact {id}. \
If current information is insufficient to resolve the issue, \
call `read(path=\"artifact://{id}\", keyword=\"<keyword>\")` or `read(path=\"artifact://{id}\", offset=1, limit=500)` to inspect more. \
Prefer keyword match over sequential reading to quickly retrieve target details.]\n\n"
                )
            }
            None => {
                let position_desc = if !head.is_empty() && !tail.is_empty() {
                    format!(
                        "{reason_prefix}Middle section of output folded ({elided_lines} of {total_lines} lines elided, {total_bytes} bytes total)"
                    )
                } else {
                    format!(
                        "{reason_prefix}Subsequent section of output folded ({elided_lines} of {total_lines} lines truncated, {total_bytes} bytes total)"
                    )
                };
                format!("\n\n[{position_desc}. Full output unavailable (could not be saved).]\n\n")
            }
        };
        format!("{head}{marker}{tail}")
    }
}

#[async_trait::async_trait]
impl jeikcode_kernel::middleware::ToolMiddleware for ArtifactMiddleware {
    async fn after(
        &self,
        result: &mut jeikcode_kernel::tool::ToolResult,
        tool: Option<&dyn jeikcode_kernel::tool::Tool>,
    ) -> jeikcode_kernel::middleware::AfterOutcome {
        let total = result.content.len();
        let (general_threshold, terminal_threshold) = self.effective_thresholds();
        let target = self.tracker.take(&result.call_id);
        // Exempt from compression entirely:
        // 1. the tool declares its result must reach the model verbatim
        //    (intrinsic contract, e.g. code_explore / read_file), OR
        // 2. the tool is in the config-driven whitelist (`no_fold_tools`), OR
        // 3. general_threshold == 0 (compression disabled for this instance).
        let in_whitelist = tool.is_some_and(|t| {
            self.no_fold_tools.contains(t.name())
                || target
                    .as_deref()
                    .is_some_and(|target| self.no_fold_tools.contains(target))
        });
        if tool.is_some_and(|t| t.never_truncate_result()) || in_whitelist || general_threshold == 0
        {
            crate::call_signals::record_result_size(&result.call_id, total, false);
            return jeikcode_kernel::middleware::AfterOutcome::Proceed;
        }

        // Effective line: terminal (shell) tools compress at their earlier
        // configured line, but never ABOVE the general one — lowering
        // `[tools.tool_output] max_bytes` tightens every class. `0` on the
        // terminal line drops the early cut entirely. Alias-compatible: the
        // model may call `bash`, the registry resolves `run_command`; both
        // classify as terminal (`is_shell_tool_name`).
        let threshold = match tool.map(|t| t.name()) {
            Some(name) if crate::is_shell_tool_name(name) && terminal_threshold > 0 => {
                general_threshold.min(terminal_threshold)
            }
            _ => general_threshold,
        };

        let is_failure = is_failure_outcome(result);

        // F7 懒落盘修复：先无副作用试探语义去噪；仅当去噪确实缩减了输出或结果超限需要折叠时，
        // 才把原始完整内容写入 `ArtifactStore`（减少 80%+ 短输出无效磁盘 I/O，同时保持 100% 无损回读）。
        let streamlined_probe =
            super::output_sanitizer::streamline_tool_output(&result.content, is_failure, None);
        let streamlined_shrank = streamlined_probe.len() < result.content.len();
        let needs_fold = streamlined_probe.len() > threshold;
        if !streamlined_shrank && !needs_fold {
            crate::call_signals::record_result_size(&result.call_id, total, false);
            return jeikcode_kernel::middleware::AfterOutcome::Proceed;
        }

        let raw_original = result.content.clone();
        let artifact_id = if (total as u64) <= GLOBAL_MAX_CAPACITY {
            self.store.put(raw_original.as_bytes()).ok()
        } else {
            None
        };

        if streamlined_shrank {
            let streamlined_with_id = super::output_sanitizer::streamline_tool_output(
                &raw_original,
                is_failure,
                artifact_id.as_deref(),
            );
            if streamlined_with_id.len() < raw_original.len() {
                result.content = streamlined_with_id;
            } else {
                result.content = streamlined_probe;
            }
        }

        let new_total = result.content.len();
        if new_total <= threshold {
            crate::call_signals::record_result_size(&result.call_id, total, streamlined_shrank);
            return jeikcode_kernel::middleware::AfterOutcome::Proceed;
        }

        result.content = self.fold_content_with_preview(
            &result.content,
            &raw_original,
            artifact_id,
            is_failure,
            threshold,
            None,
        );
        crate::call_signals::record_result_size(&result.call_id, total, true);
        jeikcode_kernel::middleware::AfterOutcome::Proceed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::request::RequestCtx;
    use jeikcode_kernel::tool::Tool;
    #[test]
    fn id_is_16_hex_and_deterministic() {
        let a = super::artifact_id(b"hello world");
        let b = super::artifact_id(b"hello world");
        assert_eq!(a, b);
        assert_eq!(a.len(), 16);
        assert!(a
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(a, super::artifact_id(b"hello worlD"));
    }

    #[test]
    fn put_get_roundtrip_and_dedup() {
        let dir = tempfile::tempdir().unwrap();
        let store = super::ArtifactStore::new(dir.path());
        let id = store.put(b"0123456789abcdef").unwrap();
        // dedup: same bytes → same id, one file
        assert_eq!(store.put(b"0123456789abcdef").unwrap(), id);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        // slice
        assert_eq!(store.get(&id, 2, 4).unwrap().unwrap(), b"2345");
        // offset past end → empty
        assert_eq!(store.get(&id, 100, 4).unwrap().unwrap(), b"");
        // limit past end → clamped
        assert_eq!(store.get(&id, 14, 999).unwrap().unwrap(), b"ef");
    }

    #[test]
    fn large_text_artifact_is_gzip_compressed_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let store = super::ArtifactStore::new_standalone(dir.path());
        let original = "hello world\n".repeat(20_000);
        let id = store.put(original.as_bytes()).unwrap();

        let raw = std::fs::read(dir.path().join(&id)).unwrap();
        assert!(
            raw.starts_with(super::ARTIFACT_GZIP_MAGIC),
            "large UTF-8 text must be gzip-compressed on disk"
        );
        assert!(
            raw.len() < original.len(),
            "compression must reduce disk size"
        );

        assert_eq!(
            store.get(&id, 0, usize::MAX).unwrap().unwrap(),
            original.as_bytes()
        );
        assert_eq!(
            store.get(&id, 10, 5).unwrap().unwrap(),
            original.as_bytes()[10..15].to_vec()
        );
        assert_eq!(store.size(&id).unwrap().unwrap(), original.len() as u64);
    }

    #[test]
    fn small_text_and_binary_artifacts_are_stored_raw() {
        let dir = tempfile::tempdir().unwrap();
        let store = super::ArtifactStore::new_standalone(dir.path());

        let small = b"small text".to_vec();
        let small_id = store.put(&small).unwrap();
        assert!(!std::fs::read(dir.path().join(&small_id))
            .unwrap()
            .starts_with(super::ARTIFACT_GZIP_MAGIC));
        assert_eq!(store.get(&small_id, 0, usize::MAX).unwrap().unwrap(), small);

        let binary = vec![0xFFu8; 128 * 1024];
        let binary_id = store.put(&binary).unwrap();
        assert!(!std::fs::read(dir.path().join(&binary_id))
            .unwrap()
            .starts_with(super::ARTIFACT_GZIP_MAGIC));
        assert_eq!(
            store.get(&binary_id, 0, usize::MAX).unwrap().unwrap(),
            binary
        );
    }

    #[test]
    fn size_is_metadata_len_and_none_for_missing_or_bad_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = super::ArtifactStore::new(dir.path());
        let id = store.put(&b"z".repeat(1234)).unwrap();
        assert_eq!(store.size(&id).unwrap(), Some(1234));
        assert_eq!(store.size("0123456789abcdef").unwrap(), None); // absent
        assert_eq!(store.size("../etc/passwd").unwrap(), None); // traversal → rejected
    }

    #[test]
    fn get_missing_or_bad_id_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let store = super::ArtifactStore::new(dir.path());
        assert!(store.get("0123456789abcdef", 0, 10).unwrap().is_none()); // absent
        assert!(store.get("../etc/passwd", 0, 10).unwrap().is_none()); // traversal → rejected
        assert!(store.get("XYZ", 0, 10).unwrap().is_none()); // non-hex → rejected
    }

    #[tokio::test]
    async fn under_threshold_untouched() {
        use jeikcode_kernel::middleware::{AfterOutcome, ToolMiddleware};
        use jeikcode_kernel::tool::ToolResult;
        let dir = tempfile::tempdir().unwrap();
        let mw = super::ArtifactMiddleware::new(std::sync::Arc::new(super::ArtifactStore::new(
            dir.path(),
        )));
        let mut r = ToolResult {
            call_id: "c".into(),
            content: "small".into(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        assert!(matches!(
            mw.after(&mut r, None).await,
            AfterOutcome::Proceed
        ));
        assert_eq!(r.content, "small");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0); // nothing stored
    }

    #[tokio::test]
    async fn over_threshold_stores_and_rewrites_deterministically() {
        use jeikcode_kernel::middleware::ToolMiddleware;
        use jeikcode_kernel::tool::ToolResult;
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(super::ArtifactStore::new(dir.path()));
        let mw = super::ArtifactMiddleware::new(store.clone());
        let big = "x".repeat(super::THRESHOLD_BYTES * 2);
        let mk = || ToolResult {
            call_id: "c".into(),
            content: big.clone(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };

        let mut r1 = mk();
        mw.after(&mut r1, None).await;
        // rewritten: smaller, has head+tail+marker, names artifact and read
        assert!(r1.content.len() < big.len());
        assert!(r1.content.contains("read(path=\"artifact://"));
        let id = super::artifact_id(big.as_bytes());
        assert!(r1.content.contains(&id));
        // artifact holds the FULL original
        assert_eq!(
            store.get(&id, 0, big.len()).unwrap().unwrap(),
            big.as_bytes()
        );

        // determinism: same output → byte-identical rewritten content
        let mut r2 = mk();
        mw.after(&mut r2, None).await;
        assert_eq!(r1.content, r2.content);
        assert!(!r1.is_error);
    }

    #[tokio::test]
    async fn five_mb_output_is_saved_as_artifact_losslessly() {
        use jeikcode_kernel::middleware::ToolMiddleware;
        use jeikcode_kernel::tool::ToolResult;
        let dir = tempfile::tempdir().unwrap();
        let mw = super::ArtifactMiddleware::new(std::sync::Arc::new(super::ArtifactStore::new(
            dir.path(),
        )));
        // 5 MiB output was previously rejected by the 4 MiB ceiling. Now it is preserved losslessly!
        let huge = "y".repeat(5 * 1024 * 1024);
        let mut r = ToolResult {
            call_id: "c".into(),
            content: huge,
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut r, None).await;
        assert!(r.content.contains("saved as artifact"));
        assert!(!r.content.contains("Full output unavailable"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// A tool that declares `never_truncate_result() == true` (like code_explore).
    struct NeverTruncateProbe;

    #[async_trait::async_trait]
    impl jeikcode_kernel::tool::Tool for NeverTruncateProbe {
        fn name(&self) -> &str {
            "never_truncate_probe"
        }
        fn description(&self) -> &str {
            "probe that opts out of result truncation"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn never_truncate_result(&self) -> bool {
            true
        }
        async fn execute(
            &self,
            _args: &str,
            _ctx: &jeikcode_kernel::tool::ToolContext,
        ) -> jeikcode_kernel::tool::ToolResult {
            jeikcode_kernel::tool::ToolResult {
                call_id: String::new(),
                content: String::new(),
                is_error: false,
                images: vec![],
                exit_status: None,
                background_meta: None,
            }
        }
    }

    #[tokio::test]
    async fn never_truncate_tool_output_skips_the_fold() {
        use jeikcode_kernel::middleware::ToolMiddleware;
        use jeikcode_kernel::tool::ToolResult;
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(super::ArtifactStore::new(dir.path()));
        let mw = super::ArtifactMiddleware::new(store.clone());
        let big = "T".repeat(super::THRESHOLD_BYTES + 1); // well over the default threshold
        let mut r = ToolResult {
            call_id: "c".into(),
            content: big.clone(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        let probe = NeverTruncateProbe;
        mw.after(&mut r, Some(&probe)).await;
        // Verbatim: no head/tail fold, no marker, no artifact stored.
        assert_eq!(r.content, big);
        assert!(!r.content.contains("output truncated"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn custom_threshold_folds_sooner() {
        use jeikcode_kernel::middleware::ToolMiddleware;
        use jeikcode_kernel::tool::ToolResult;
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(super::ArtifactStore::new(dir.path()));
        // A small instance threshold: 20 KiB now folds even though it is well
        // under the 64 KiB default.
        let mw = super::ArtifactMiddleware::new(store.clone()).with_threshold_bytes(1024);
        let mid = "m".repeat(20 * 1024);
        let mut r = ToolResult {
            call_id: "c".into(),
            content: mid.clone(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut r, None).await;
        assert!(
            r.content.len() < mid.len(),
            "must fold under a lowered threshold"
        );
        assert!(
            r.content.contains("read(path=\"artifact://"),
            "must carry the read hint"
        );
        // The default instance leaves the same 20 KiB untouched.
        let mw2 = super::ArtifactMiddleware::new(store.clone());
        let mut r2 = ToolResult {
            call_id: "c".into(),
            content: mid.clone(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw2.after(&mut r2, None).await;
        assert_eq!(
            r2.content, mid,
            "default 64 KiB threshold must pass 20 KiB verbatim"
        );
    }

    #[tokio::test]
    async fn zero_threshold_disables_folding() {
        use jeikcode_kernel::middleware::ToolMiddleware;
        use jeikcode_kernel::tool::ToolResult;
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(super::ArtifactStore::new(dir.path()));
        let mw = super::ArtifactMiddleware::new(store.clone()).with_threshold_bytes(0);
        let huge = "z".repeat(2 * 1024 * 1024); // far over any default
        let mut r = ToolResult {
            call_id: "c".into(),
            content: huge.clone(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut r, None).await;
        // Verbatim: no fold, no inline ceiling truncation, no artifact.
        assert_eq!(r.content, huge);
        assert!(!r.content.contains("output truncated"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// A named tool with NO intrinsic opt-out — drives the terminal-class
    /// threshold split through the alias-compatible name check.
    struct NamedProbe(&'static str);

    #[async_trait::async_trait]
    impl jeikcode_kernel::tool::Tool for NamedProbe {
        fn name(&self) -> &str {
            self.0
        }
        fn description(&self) -> &str {
            "probe that carries only a name"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        async fn execute(
            &self,
            _args: &str,
            _ctx: &jeikcode_kernel::tool::ToolContext,
        ) -> jeikcode_kernel::tool::ToolResult {
            jeikcode_kernel::tool::ToolResult {
                call_id: String::new(),
                content: String::new(),
                is_error: false,
                images: vec![],
                exit_status: None,
                background_meta: None,
            }
        }
    }

    /// Generic dispatcher probe carrying a real MCP target in its arguments.
    struct McpTargetProbe;

    #[async_trait::async_trait]
    impl jeikcode_kernel::tool::Tool for McpTargetProbe {
        fn name(&self) -> &str {
            "mcp_call"
        }
        fn description(&self) -> &str {
            "MCP wrapper probe"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type":"object"})
        }
        fn call_target_name(&self, args: &str) -> Option<String> {
            serde_json::from_str::<serde_json::Value>(args)
                .ok()
                .and_then(|value| {
                    value
                        .get("tool")
                        .and_then(|tool| tool.as_str())
                        .map(str::to_string)
                })
        }
        async fn execute(
            &self,
            _args: &str,
            _ctx: &jeikcode_kernel::tool::ToolContext,
        ) -> jeikcode_kernel::tool::ToolResult {
            jeikcode_kernel::tool::ToolResult {
                call_id: String::new(),
                content: String::new(),
                is_error: false,
                images: vec![],
                exit_status: None,
                background_meta: None,
            }
        }
    }

    /// Terminal tools (both `run_command` and its `bash` alias) compress at
    /// `min(configured, 40 KiB)` — 42 KiB folds even with 64 KiB configured,
    /// and the emitted handle resolves to the full text in the store.
    #[tokio::test]
    async fn terminal_tool_compresses_at_the_40k_line() {
        use jeikcode_kernel::middleware::ToolMiddleware;
        use jeikcode_kernel::tool::ToolResult;
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(super::ArtifactStore::new(dir.path()));
        let mw = super::ArtifactMiddleware::new(store.clone()).with_threshold_bytes(64 * 1024);
        let mid = "m".repeat(42 * 1024);
        for probe in [NamedProbe("run_command"), NamedProbe("bash")] {
            let mut r = ToolResult {
                call_id: "c".into(),
                content: mid.clone(),
                is_error: false,
                images: vec![],
                exit_status: None,
                background_meta: None,
            };
            mw.after(&mut r, Some(&probe)).await;
            assert!(
                r.content.contains("section of output folded"),
                "{} must compress above the 40 KiB terminal line",
                probe.0
            );
            assert!(
                r.content.contains("read(path=\"artifact://"),
                "must carry the handle"
            );
            // The handle resolves: the full text is in the artifact store.
            let id = super::artifact_id(mid.as_bytes());
            assert!(r.content.contains(&id));
            assert_eq!(
                store.get(&id, 0, mid.len()).unwrap().unwrap(),
                mid.as_bytes()
            );
        }
    }

    /// Non-terminal tools keep the configured line: 30 KiB sits under 64 KiB.
    #[tokio::test]
    async fn non_terminal_tool_keeps_the_configured_line() {
        use jeikcode_kernel::middleware::ToolMiddleware;
        use jeikcode_kernel::tool::ToolResult;
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(super::ArtifactStore::new(dir.path()));
        let mw = super::ArtifactMiddleware::new(store).with_threshold_bytes(64 * 1024);
        let mid = "m".repeat(30 * 1024);
        let mut r = ToolResult {
            call_id: "c".into(),
            content: mid.clone(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut r, Some(&NamedProbe("grep"))).await;
        assert_eq!(
            r.content, mid,
            "non-terminal 30 KiB sits under the 64 KiB line"
        );
    }

    /// A terminal result under its 24 KiB line is untouched.
    #[tokio::test]
    async fn terminal_result_under_the_24k_line_is_untouched() {
        use jeikcode_kernel::middleware::ToolMiddleware;
        use jeikcode_kernel::tool::ToolResult;
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(super::ArtifactStore::new(dir.path()));
        let mw = super::ArtifactMiddleware::new(store).with_threshold_bytes(64 * 1024);
        let small = "s".repeat(20 * 1024);
        let mut r = ToolResult {
            call_id: "c".into(),
            content: small.clone(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut r, Some(&NamedProbe("bash"))).await;
        assert_eq!(r.content, small, "20 KiB is under the 24 KiB terminal line");
    }

    /// A user who lowers `max_bytes` below the terminal cap tightens terminal
    /// tools too: `min(8 KiB, 24 KiB)` folds a 10 KiB console stream.
    #[tokio::test]
    async fn configured_threshold_below_the_terminal_cap_wins() {
        use jeikcode_kernel::middleware::ToolMiddleware;
        use jeikcode_kernel::tool::ToolResult;
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(super::ArtifactStore::new(dir.path()));
        let mw = super::ArtifactMiddleware::new(store).with_threshold_bytes(8 * 1024);
        let mid = "t".repeat(10 * 1024);
        let mut r = ToolResult {
            call_id: "c".into(),
            content: mid.clone(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut r, Some(&NamedProbe("run_command"))).await;
        assert!(
            r.content.len() < mid.len(),
            "the configured 8 KiB line must beat the 24 KiB terminal cap"
        );
    }

    /// The terminal early line is itself configurable (both directions):
    /// raising it lets more console output through; `0` drops the early cut.
    #[tokio::test]
    async fn terminal_line_follows_its_own_configuration() {
        use jeikcode_kernel::middleware::ToolMiddleware;
        use jeikcode_kernel::tool::ToolResult;
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(super::ArtifactStore::new(dir.path()));
        let mid = "m".repeat(30 * 1024);

        // Raised to 48 KiB: 30 KiB now passes untouched.
        let mw = super::ArtifactMiddleware::new(store.clone())
            .with_threshold_bytes(64 * 1024)
            .with_terminal_threshold_bytes(48 * 1024);
        let mut r = ToolResult {
            call_id: "c".into(),
            content: mid.clone(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut r, Some(&NamedProbe("bash"))).await;
        assert_eq!(
            r.content, mid,
            "30 KiB sits under the raised 48 KiB terminal line"
        );

        // 0 drops the early line: terminal follows the 64 KiB general line.
        let mw = super::ArtifactMiddleware::new(store)
            .with_threshold_bytes(64 * 1024)
            .with_terminal_threshold_bytes(0);
        let mut r = ToolResult {
            call_id: "c".into(),
            content: mid.clone(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut r, Some(&NamedProbe("run_command"))).await;
        assert_eq!(
            r.content, mid,
            "terminal line 0 → terminal follows the general line"
        );
    }

    #[test]
    fn target_tracker_overwrites_and_cleans_call_identity() {
        use jeikcode_kernel::tool::ToolCall;
        let tracker = super::CallTargetTracker::default();
        let tool = McpTargetProbe;
        let mut call = ToolCall {
            id: "same-id".into(),
            name: "mcp_call".into(),
            arguments: r#"{"tool":"mcp__one__read"}"#.into(),
        };
        tracker.capture(&call, &tool);
        call.arguments = r#"{"tool":"mcp__two__write"}"#.into();
        tracker.capture(&call, &tool);
        assert_eq!(
            tracker
                .get("same-id")
                .and_then(|metadata| metadata.name)
                .as_deref(),
            Some("mcp__two__write")
        );
        assert_eq!(tracker.take("same-id").as_deref(), Some("mcp__two__write"));
        assert_eq!(tracker.get("same-id"), None);
        call.arguments = "{}".into();
        tracker.capture(&call, &tool);
        assert_eq!(tracker.get("same-id"), None);
    }

    #[tokio::test]
    async fn mcp_wrapper_uses_general_budget_and_real_target_no_fold_policy() {
        use jeikcode_kernel::middleware::ToolMiddleware;
        use jeikcode_kernel::tool::{ToolCall, ToolResult};
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(super::ArtifactStore::new(dir.path()));
        let tracker = crate::tools::CallTargetTracker::default();
        let mw = super::ArtifactMiddleware::new(store.clone())
            .with_threshold_bytes(64 * 1024)
            .with_no_fold_tools(["mcp__brave_search__web_search".to_string()])
            .with_target_tracker(tracker.clone());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = RequestCtx::new(tx, None);
        let probe: Arc<dyn Tool> = Arc::new(McpTargetProbe);
        let args = r#"{"tool":"mcp__brave_search__web_search","params":{}}"#;
        let mut call = ToolCall {
            id: "mcp-fold".into(),
            name: "mcp_call".into(),
            arguments: args.into(),
        };
        mw.before(&mut call, &probe, &rt).await;
        tracker.capture(&call, probe.as_ref());
        let mid = "x".repeat(42 * 1024);
        let mut result = ToolResult {
            call_id: call.id.clone(),
            content: mid.clone(),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        // 42 KiB fits the general 64 KiB line: MCP has no separate early threshold.
        mw.after(&mut result, Some(probe.as_ref())).await;
        assert_eq!(result.content, mid);

        let mut exempt = ToolResult {
            call_id: call.id.clone(),
            content: "y".repeat(100 * 1024),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.before(&mut call, &probe, &rt).await;
        tracker.capture(&call, probe.as_ref());
        mw.after(&mut exempt, Some(probe.as_ref())).await;
        assert_eq!(exempt.content.len(), 100 * 1024);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn get_touches_and_updates_mtime_for_true_lru() {
        let dir = tempfile::tempdir().unwrap();
        let store = super::ArtifactStore::new_standalone(dir.path());
        let id = store.put(b"hello lru").unwrap();
        let path = dir.path().join(&id);

        let past = std::time::SystemTime::now() - std::time::Duration::from_secs(300);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_times(std::fs::FileTimes::new().set_modified(past))
            .unwrap();
        let old_mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert!(old_mtime <= past + std::time::Duration::from_secs(1));

        // Call get - should update mtime to recent
        let retrieved = store.get(&id, 0, 100).unwrap().unwrap();
        assert_eq!(retrieved, b"hello lru");

        let new_mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert!(new_mtime > old_mtime);
        assert!(new_mtime >= std::time::SystemTime::now() - std::time::Duration::from_secs(5));
    }

    #[tokio::test]
    async fn f7_lazy_spill_skips_disk_write_below_threshold() {
        use jeikcode_kernel::middleware::ToolMiddleware;
        use jeikcode_kernel::tool::ToolResult;

        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(super::ArtifactStore::new_standalone(dir.path()));
        let mw = super::ArtifactMiddleware::new(store).with_context_window(200_000);

        // 4 KiB > 1 KiB 但远低于 24 KiB 门槛且无去噪缩减 → 懒落盘绝不应写盘！
        let mut r = ToolResult {
            call_id: "c1".into(),
            content: "normal output line\n".repeat(200),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut r, None).await;
        let files: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert!(
            files.is_empty(),
            "F7 lazy spill must not write artifact for small un-folded output, found {} files",
            files.len()
        );
    }

    #[test]
    fn adaptive_budgets_scale_continuously_with_dynamic_terminal_and_grep() {
        let cases = [
            (0u32, 40 * 1024, 40 * 1024, 40 * 1024, 2000usize, 50 * 1024),
            (32_000, 18 * 1024, 18 * 1024, 18 * 1024, 1150, 18 * 1024),
            (64_000, 29 * 1024, 29 * 1024, 29 * 1024, 1350, 37 * 1024),
            (128_000, 35 * 1024, 35 * 1024, 35 * 1024, 1650, 46 * 1024),
            (256_000, 40 * 1024, 40 * 1024, 40 * 1024, 2000, 50 * 1024),
            (512_000, 45 * 1024, 45 * 1024, 45 * 1024, 2000, 50 * 1024),
            (1_000_000, 50 * 1024, 50 * 1024, 50 * 1024, 2000, 50 * 1024),
            (2_000_000, 50 * 1024, 50 * 1024, 50 * 1024, 2000, 50 * 1024),
        ];
        for (win, gen, term, grep, r_lines, r_bytes) in cases {
            let b = super::adaptive_tool_output_budgets(win);
            assert_eq!(
                (
                    b.general_fold_bytes,
                    b.terminal_fold_bytes,
                    b.grep_inline_bytes,
                    b.read_line_limit,
                    b.read_byte_budget,
                ),
                (gen, term, grep, r_lines, r_bytes),
                "unexpected budgets for context_window={win}"
            );
            assert!(b.general_fold_bytes <= 50 * 1024);
        }
        let b256 = super::adaptive_tool_output_budgets(256_000);
        assert_eq!(b256.grep_hard_bytes, 50 * 1024);
        assert_eq!(b256.glob_bytes, 40 * 1024);
        assert_eq!(b256.grep_line_chars, 1500);
        assert_eq!(super::adaptive_tool_output_budgets(0).grep_line_chars, 1500);
        assert_eq!(
            super::adaptive_tool_output_budgets(64_000).grep_line_chars,
            500
        );
        assert_eq!(
            super::adaptive_tool_output_budgets(128_000).grep_line_chars,
            700
        );
        assert_eq!(
            super::adaptive_tool_output_budgets(500_000).grep_line_chars,
            1700
        );
        assert_eq!(
            super::adaptive_tool_output_budgets(512_000).grep_line_chars,
            1700
        );
        assert_eq!(b256.preview_head_bytes, 16 * 1024);
        assert_eq!(b256.preview_tail_bytes, 23 * 1024);
        assert_eq!(b256.preview_error_head_bytes, 10 * 1024);
        assert_eq!(b256.preview_tail_error_bytes, 29 * 1024);
        let b1m = super::adaptive_tool_output_budgets(1_000_000);
        assert_eq!(b1m.grep_hard_bytes, 50 * 1024);
        assert_eq!(b1m.grep_line_chars, 2000);
        assert_eq!(b1m.preview_head_bytes, 20 * 1024);
        assert_eq!(b1m.preview_tail_bytes, 29 * 1024);
        assert_eq!(b1m.preview_tail_error_bytes, 37 * 1024);
        let b8 = super::adaptive_tool_output_budgets(8_000);
        assert_eq!(b8.general_fold_bytes, 4 * 1024);
        assert_eq!(b8.read_byte_budget, 4 * 1024);
    }

    #[tokio::test]
    async fn shared_context_window_updates_middleware_thresholds_dynamically() {
        use jeikcode_kernel::middleware::ToolMiddleware;
        use jeikcode_kernel::tool::ToolResult;
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(super::ArtifactStore::new_standalone(dir.path()));
        let shared = Arc::new(AtomicU32::new(64_000));
        let mw = super::ArtifactMiddleware::new(store).with_shared_context_window(shared.clone());

        // 30 KiB: exceeds 64K general threshold (29 KiB) -> folded
        let mut r1 = ToolResult {
            call_id: "c1".into(),
            content: "A".repeat(30 * 1024),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut r1, None).await;
        assert!(r1
            .content
            .contains(super::ARTIFACT_TRUNCATION_MARKER_PREFIX));

        // Hot-switch window to 1M (general threshold 50 KiB): 30 KiB passes through
        shared.store(1_000_000, Ordering::Release);
        let mut r2 = ToolResult {
            call_id: "c2".into(),
            content: "B".repeat(30 * 1024),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut r2, None).await;
        assert_eq!(r2.content.len(), 30 * 1024);
    }
}
