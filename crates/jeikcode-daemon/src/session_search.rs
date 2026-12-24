//! 会话全局检索与快速预筛引擎（Phase-1 `LegacyFsInfra` 优化路径）。
//!
//! 贴近 `docs/sqlite-storage-concurrency-migration-report-2026-11-19.md` 的演进边界：
//! - **合作式取消**：通过 [`SearchCancelToken`] / [`SearchCancelGuard`] 绑定 Axum 请求生命周期，
//!   前端 `AbortController` 中断或连续输入时立即停止工作线程的磁盘扫描与 JSON 解析；
//! - **原始字节预筛**：利用 `memchr` SIMD 在反序列化 `.display.jsonl` / `.snapshot` 前排除绝大部分不命中会话，
//!   同时对含 `\uXXXX` 与 `İ`/`K` 的边界保持零漏报（fail-open）；
//! - **零分配部件匹配**：在内存记录遍历与片段提取路径避免无谓的 `collapse_search_whitespace` / `.to_lowercase()` 拷贝，
//!   到达单会话上限后跳过摘要构造，并在仅需 `first_request_at` 时只流式读取头部首条用户消息；
//! - **接口收敛**：对外保留与未来 `DataInfra`（`SqliteDataInfra` + `trigram` FTS5）兼容的查询与结果契约。

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use jeikcode_capabilities::session::{CatalogEntry, CatalogPresence, DisplayRecord, SessionMeta};
use serde::Serialize;

use crate::{
    active_catalog_location, catalog_entry_is_visible, catalog_entry_with_project,
    catalog_scan_in_root, display_record_identity, is_system_temp_dir,
    merge_catalog_session_messages_for_display, peek_display_cached, strip_vision_marker,
    MessageInfo, NativeSessionManager, SearchQuery, SessionMetaWithProject,
};

pub const SEARCH_MAX_MATCHES_PER_SESSION: usize = 20;

/// 小于等于此阈值的展示日志单次读入工作线程复用缓冲区，兼具取消检查与免重复 open/read。
const INLINE_RAW_SCAN_LIMIT: u64 = 8 * 1024 * 1024;
/// 流式读取/预筛分块大小（256 KiB）。
const STREAM_CHUNK_BYTES: usize = 256 * 1024;
/// 未命中上限前记录扫描的取消检查步长。
const CANCEL_CHECK_RECORD_STRIDE: usize = 128;

/// 跨工作线程共享的合作式搜索取消令牌。
#[derive(Clone, Default)]
pub struct SearchCancelToken {
    cancelled: Arc<AtomicBool>,
}

impl SearchCancelToken {
    pub fn new() -> (Self, SearchCancelGuard) {
        let token = Self::default();
        let guard = SearchCancelGuard {
            cancelled: Arc::clone(&token.cancelled),
            disarmed: false,
        };
        (token, guard)
    }

    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    #[inline]
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

/// 绑定在 Axum 异步处理 Future 上的 Drop 守卫：客户端 Abort 或断连时自动置位取消标志。
pub struct SearchCancelGuard {
    cancelled: Arc<AtomicBool>,
    disarmed: bool,
}

impl SearchCancelGuard {
    pub fn disarm(&mut self) {
        self.disarmed = true;
    }
}

impl Drop for SearchCancelGuard {
    fn drop(&mut self) {
        if !self.disarmed {
            self.cancelled.store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SearchContentMatchWire {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    pub message_index: usize,
    pub part_kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    pub snippet: String,
    pub match_start: usize,
    pub match_len: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionSearchHitWire {
    #[serde(flatten)]
    pub base: SessionMetaWithProject,
    pub title_match: bool,
    pub match_count: usize,
    pub matches: Vec<SearchContentMatchWire>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchStatusFilterWire {
    #[default]
    All,
    Running,
    Idle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchTimeFieldWire {
    #[default]
    LastActive,
    FirstRequest,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SessionSearchFilters {
    pub status: SearchStatusFilterWire,
    pub time_field: SearchTimeFieldWire,
    pub start_at_ms: Option<u64>,
    pub end_at_ms: Option<u64>,
}

pub(crate) fn normalize_wire_ts_ms(raw: u64) -> u64 {
    if raw > 0 && raw < 1_000_000_000_000 {
        raw.saturating_mul(1_000)
    } else {
        raw
    }
}

impl SessionSearchFilters {
    pub(crate) fn has_any_filter(&self) -> bool {
        self.status != SearchStatusFilterWire::All
            || self.time_field == SearchTimeFieldWire::FirstRequest
            || self.start_at_ms.is_some()
            || self.end_at_ms.is_some()
    }

    pub(crate) fn has_time_bounds(&self) -> bool {
        self.start_at_ms.is_some() || self.end_at_ms.is_some()
    }

    pub(crate) fn matches_status(
        &self,
        session_id: &str,
        active_ids: &std::collections::HashSet<String>,
    ) -> bool {
        match self.status {
            SearchStatusFilterWire::All => true,
            SearchStatusFilterWire::Running => active_ids.contains(session_id),
            SearchStatusFilterWire::Idle => !active_ids.contains(session_id),
        }
    }

    pub(crate) fn matches_time_ms(&self, ts_ms: u64) -> bool {
        if !self.has_time_bounds() {
            return true;
        }
        if ts_ms == 0 {
            return false;
        }
        if let Some(start) = self.start_at_ms {
            if ts_ms < start {
                return false;
            }
        }
        if let Some(end) = self.end_at_ms {
            if ts_ms > end {
                return false;
            }
        }
        true
    }
}

fn parse_search_bound_ms(raw: Option<&str>) -> Result<Option<u64>, &'static str> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let parsed = trimmed
        .parse::<u64>()
        .map_err(|_| "Invalid timestamp filter bound")?;
    Ok(Some(normalize_wire_ts_ms(parsed)))
}

pub(crate) fn parse_search_filters(
    query: &SearchQuery,
) -> Result<SessionSearchFilters, &'static str> {
    let status = match query
        .status
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        None | Some("") | Some("all") => SearchStatusFilterWire::All,
        Some("running") => SearchStatusFilterWire::Running,
        Some("idle") | Some("not_running") => SearchStatusFilterWire::Idle,
        Some(_) => return Err("Invalid status filter (expected all, running, or idle)"),
    };
    let time_field = match query
        .time_field
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        None | Some("") | Some("last_active") => SearchTimeFieldWire::LastActive,
        Some("first_request") => SearchTimeFieldWire::FirstRequest,
        Some(_) => return Err("Invalid time_field (expected last_active or first_request)"),
    };
    let start_at_ms = parse_search_bound_ms(query.start_at.as_deref())?;
    let end_at_ms = parse_search_bound_ms(query.end_at.as_deref())?;
    Ok(SessionSearchFilters {
        status,
        time_field,
        start_at_ms,
        end_at_ms,
    })
}

/// 判定单个 `DisplayRecord` 是否为计算 `first_request_at` 的有效首条用户请求。
#[inline]
fn first_request_ms_from_display_record(record: &DisplayRecord) -> Option<u64> {
    let internal = (record.synthetic && record.system_event.is_none())
        || record.internal_origin.as_deref() == Some("verify_cadence");
    if internal || record.role.eq_ignore_ascii_case("system") {
        return None;
    }
    let is_notice = record.system_event.is_some()
        || record.internal_origin.as_deref() == Some("turn_diagnostic")
        || record.notice_kind.is_some()
        || record.event_id.is_some();
    if is_notice {
        return None;
    }
    if record.role.eq_ignore_ascii_case("user") {
        if let Some(ts) = record.created_at.filter(|&v| v > 0) {
            return Some(normalize_wire_ts_ms(ts));
        }
    }
    None
}

fn first_request_ms_from_display_records(records: &[DisplayRecord]) -> Option<u64> {
    records
        .iter()
        .find_map(first_request_ms_from_display_record)
}

#[inline]
fn line_may_contain_user_role(line: &[u8]) -> bool {
    if memchr::memmem::find(line, b"\"user\"").is_some() {
        return true;
    }
    // 兼容极少数大小写混用 `"User"` 的历史行
    PreScreenToken::from_bytes(b"\"user\"".to_vec()).matches_in(line)
}

fn first_request_ms_from_display_bytes(bytes: &[u8]) -> Option<u64> {
    for line in bytes.split(|b| *b == b'\n') {
        if line.is_empty() || !line_may_contain_user_role(line) {
            continue;
        }
        if let Ok(record) = serde_json::from_slice::<DisplayRecord>(line) {
            if let Some(ms) = first_request_ms_from_display_record(&record) {
                return Some(ms);
            }
        }
    }
    None
}

fn stream_first_request_ms_from_display_file(path: &Path) -> Option<u64> {
    let file = std::fs::File::open(path).ok()?;
    let mut reader = BufReader::with_capacity(16 * 1024, file);
    let mut line_buf = Vec::with_capacity(4096);
    loop {
        line_buf.clear();
        let read = reader.read_until(b'\n', &mut line_buf).ok()?;
        if read == 0 {
            return None;
        }
        let line = line_buf.strip_suffix(b"\n").unwrap_or(&line_buf);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() || !line_may_contain_user_role(line) {
            continue;
        }
        if let Ok(record) = serde_json::from_slice::<DisplayRecord>(line) {
            if let Some(ms) = first_request_ms_from_display_record(&record) {
                return Some(ms);
            }
        }
    }
}

fn first_request_ms_from_message_infos(messages: &[MessageInfo]) -> Option<u64> {
    for msg in messages {
        if msg.role.eq_ignore_ascii_case("system")
            || msg.internal.unwrap_or(false)
            || msg.synthetic
            || msg.system_event.is_some()
            || msg.notice.is_some()
            || msg.internal_origin.as_deref() == Some("turn_diagnostic")
        {
            continue;
        }
        if msg.role.eq_ignore_ascii_case("user") {
            if let Some(ts) = msg.created_at.filter(|&v| v > 0) {
                return Some(normalize_wire_ts_ms(ts));
            }
        }
    }
    None
}

/// 优先从内存缓存或 `.display.jsonl` 头部首条 user 记录提取首次请求时间，
/// 仅在缺失或不完整时回落加载完整会话视图。
pub(crate) fn load_first_request_ms_for_entry(sessions_root: &Path, entry: &CatalogEntry) -> u64 {
    let fallback_ms = u64::try_from(entry.created_at_ms.max(0)).unwrap_or(0);
    let display_manager =
        NativeSessionManager::with_root(sessions_root.join(&entry.project_bucket));
    if let Some((_, records)) = peek_display_cached(&display_manager, &entry.id) {
        if let Some(ms) = first_request_ms_from_display_records(&records) {
            return ms;
        }
    }
    if let Ok(Some(_)) = display_manager.read_complete_display_meta(&entry.id) {
        if let Some((data_dir, _)) =
            jeikcode_capabilities::session::sqlite_context_for_bucket(display_manager.root())
        {
            if let Ok(store) =
                jeikcode_capabilities::session::SqliteSessionStore::open_shared(&data_dir)
            {
                if let Ok(Some(bytes)) = store.load_session_doc(&entry.id, "display_log") {
                    if let Some(ms) = first_request_ms_from_display_bytes(&bytes) {
                        return ms;
                    }
                }
            }
        } else if let Ok(path) = display_manager.display_path(&entry.id) {
            if let Some(ms) = stream_first_request_ms_from_display_file(&path) {
                return ms;
            }
        }
    }
    if let Ok(Some(view)) = crate::legacy_convert::load_catalog_session_view_in_project_root(
        sessions_root,
        &entry.project_bucket,
        &entry.id,
    ) {
        if let Ok(msgs) = merge_catalog_session_messages_for_display(&view) {
            if let Some(ms) = first_request_ms_from_message_infos(&msgs) {
                return ms;
            }
        }
    }
    fallback_ms
}

// ---------------------------------------------------------------------------
// 原始字节预筛 & 零分配文本匹配
// ---------------------------------------------------------------------------

#[inline]
fn is_caseless_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3041..=0x3096 // Hiragana
            | 0x30A1..=0x30FA // Katakana
            | 0x3400..=0x4DBF // CJK Extension A
            | 0x4E00..=0x9FFF // CJK Unified Ideographs
            | 0xAC00..=0xD7AF // Hangul Syllables
    )
}

#[derive(Clone)]
struct PreScreenToken {
    /// UTF-8 字节串，其中 ASCII 字母已规范为小写，非 ASCII 为无大小写变化的 CJK/假名/谚文字节。
    bytes: Vec<u8>,
    /// 最适合做 SIMD 单字节锚点扫描的偏移下标。
    anchor_pos: usize,
    /// `bytes[anchor_pos]` 是否为 ASCII 小写字母（需要 `memchr2(lo, hi)`）。
    anchor_is_ascii_alpha: bool,
    /// 令牌内是否包含 `'i'` 或 `'k'`（用于拦截 `İ`/`K` 极端 Unicode 小写膨胀边界）。
    has_i_or_k: bool,
}

impl PreScreenToken {
    fn from_bytes(bytes: Vec<u8>) -> Self {
        let mut best_pos = 0usize;
        let mut best_score = 0u8;
        let mut has_i_or_k = false;
        for (idx, &b) in bytes.iter().enumerate() {
            if b == b'i' || b == b'k' {
                has_i_or_k = true;
            }
            let score = if b >= 0x80 && b <= 0xBF {
                // UTF-8 续字节分布最均匀，作为 CJK 锚点选择性最高
                4
            } else if b >= 0x80 {
                3
            } else if !b.is_ascii_alphabetic() {
                3
            } else if !matches!(
                b,
                b'e' | b't' | b'a' | b'o' | b'i' | b'n' | b's' | b'h' | b'r' | b'd' | b'l' | b'u'
            ) {
                2
            } else {
                1
            };
            if score > best_score {
                best_score = score;
                best_pos = idx;
            }
        }
        let anchor_is_ascii_alpha = bytes[best_pos].is_ascii_lowercase();
        Self {
            bytes,
            anchor_pos: best_pos,
            anchor_is_ascii_alpha,
            has_i_or_k,
        }
    }

    #[inline]
    fn matches_in(&self, haystack: &[u8]) -> bool {
        let len = self.bytes.len();
        if len == 0 || haystack.len() < len {
            return false;
        }
        let anchor_pos = self.anchor_pos;
        let anchor_byte = self.bytes[anchor_pos];
        let tail_needed = len - anchor_pos;
        let end_search = haystack.len() - tail_needed + 1;
        let mut offset = anchor_pos;

        while offset < end_search {
            let slice = &haystack[offset..end_search];
            let found = if self.anchor_is_ascii_alpha {
                memchr::memchr2(anchor_byte, anchor_byte - 32, slice)
            } else {
                memchr::memchr(anchor_byte, slice)
            };
            let Some(rel) = found else {
                return false;
            };
            let abs_anchor = offset + rel;
            let start = abs_anchor - anchor_pos;
            if bytes_match_token(&haystack[start..start + len], &self.bytes) {
                return true;
            }
            offset = abs_anchor + 1;
        }
        false
    }
}

#[inline]
fn bytes_match_token(hay: &[u8], token_lower: &[u8]) -> bool {
    debug_assert_eq!(hay.len(), token_lower.len());
    for (&hb, &tb) in hay.iter().zip(token_lower.iter()) {
        if tb.is_ascii_lowercase() {
            if (hb | 0x20) != tb {
                return false;
            }
        } else if hb != tb {
            return false;
        }
    }
    true
}

/// 从小写查询串提取的 SIMD 多子串预筛器。
struct NeedlePreScreen {
    tokens: Vec<PreScreenToken>,
    /// 查询串全部字符均落入单 token 且无空白/转义敏感字符时为 `true`，
    /// 此时对已解码内存字符串命中即代表严格精确匹配。
    covers_full_needle: bool,
    has_non_ascii: bool,
    any_has_i_or_k: bool,
    max_token_len: usize,
}

impl NeedlePreScreen {
    fn new(needle_lower: &str) -> Self {
        let mut raw_tokens: Vec<Vec<u8>> = Vec::new();
        let mut current: Vec<u8> = Vec::new();
        let mut had_split = false;

        for ch in needle_lower.chars() {
            let safe_ascii = ch.is_ascii()
                && !ch.is_whitespace()
                && !ch.is_control()
                && !matches!(ch, '"' | '\\' | '/' | '<' | '>' | '&');
            if safe_ascii {
                current.push(ch as u8);
            } else if is_caseless_cjk(ch) {
                let mut buf = [0u8; 4];
                let encoded = ch.encode_utf8(&mut buf);
                current.extend_from_slice(encoded.as_bytes());
            } else {
                had_split = true;
                if !current.is_empty() {
                    raw_tokens.push(std::mem::take(&mut current));
                }
            }
        }
        if !current.is_empty() {
            raw_tokens.push(current);
        }

        let covers_full_needle = !had_split && raw_tokens.len() == 1;
        // 最长/含非 ASCII 的 token 排前，提高早退率。
        raw_tokens.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        raw_tokens.dedup();
        if raw_tokens.len() > 64 {
            raw_tokens.truncate(64);
        }

        let mut max_token_len = 0usize;
        let mut any_has_i_or_k = false;
        let tokens: Vec<PreScreenToken> = raw_tokens
            .into_iter()
            .map(|bytes| {
                max_token_len = max_token_len.max(bytes.len());
                let tok = PreScreenToken::from_bytes(bytes);
                any_has_i_or_k |= tok.has_i_or_k;
                tok
            })
            .collect();

        Self {
            tokens,
            covers_full_needle,
            has_non_ascii: !needle_lower.is_ascii(),
            any_has_i_or_k,
            max_token_len,
        }
    }

    #[inline]
    fn contains_special_unicode_case_bytes(bytes: &[u8]) -> bool {
        // 仅当存在 `İ` (U+0130 = C4 B0) 或 `K` (U+212A = E2 84 AA) 时触发兜底
        memchr::memmem::find(bytes, &[0xC4, 0xB0]).is_some()
            || memchr::memmem::find(bytes, &[0xE2, 0x84, 0xAA]).is_some()
    }

    /// 检查已解码的内存字符串是否**可能**包含查询串（零堆分配）。
    #[inline]
    fn raw_text_may_match(&self, text: &str) -> bool {
        if self.tokens.is_empty() {
            return true;
        }
        let bytes = text.as_bytes();
        for tok in &self.tokens {
            if !tok.matches_in(bytes) {
                if tok.has_i_or_k && Self::contains_special_unicode_case_bytes(bytes) {
                    return true;
                }
                return false;
            }
        }
        true
    }

    /// 检查原始 JSON/JSONL 文件字节是否**可能**命中查询串（零堆分配）。
    #[inline]
    fn raw_json_bytes_may_match(&self, bytes: &[u8]) -> bool {
        if self.tokens.is_empty() {
            return true;
        }
        let mut missed = false;
        let mut missed_i_or_k = false;
        for tok in &self.tokens {
            if !tok.matches_in(bytes) {
                missed = true;
                if tok.has_i_or_k {
                    missed_i_or_k = true;
                }
            }
        }
        if !missed {
            return true;
        }
        if missed_i_or_k && Self::contains_special_unicode_case_bytes(bytes) {
            return true;
        }
        if self.has_non_ascii && contains_non_ansi_unicode_escape(bytes) {
            return true;
        }
        false
    }

    /// 流式分块扫描大文件（支持跨越分块边界的 token 与取消检测）。
    fn stream_json_file_may_match(
        &self,
        path: &Path,
        scratch: &mut Vec<u8>,
        cancel: &SearchCancelToken,
    ) -> std::io::Result<bool> {
        if self.tokens.is_empty() {
            return Ok(true);
        }
        let mut file = std::fs::File::open(path)?;
        let overlap = self.max_token_len.max(3).saturating_sub(1);
        scratch.resize(overlap + STREAM_CHUNK_BYTES, 0);
        let mut valid_prefix = 0usize;
        let mut found_mask: u64 = 0;
        let target_mask: u64 = if self.tokens.len() == 64 {
            u64::MAX
        } else {
            (1u64 << self.tokens.len()) - 1
        };
        let mut saw_fallback_bytes = false;

        loop {
            if cancel.is_cancelled() {
                return Ok(false);
            }
            let n = file.read(&mut scratch[valid_prefix..])?;
            if n == 0 {
                break;
            }
            let total = valid_prefix + n;
            let window = &scratch[..total];
            for (idx, tok) in self.tokens.iter().enumerate() {
                let bit = 1u64 << idx;
                if (found_mask & bit) == 0 && tok.matches_in(window) {
                    found_mask |= bit;
                }
            }
            if found_mask == target_mask {
                return Ok(true);
            }
            if !saw_fallback_bytes {
                if (self.any_has_i_or_k && Self::contains_special_unicode_case_bytes(window))
                    || (self.has_non_ascii && contains_non_ansi_unicode_escape(window))
                {
                    saw_fallback_bytes = true;
                }
            }
            if overlap > 0 && total > overlap {
                scratch.copy_within(total - overlap..total, 0);
                valid_prefix = overlap;
            } else {
                valid_prefix = 0;
            }
        }

        Ok(found_mask == target_mask || saw_fallback_bytes)
    }
}

/// 区分真正可能编码非 ASCII 字符的 `\uXXXX` 与终端输出里高频出现的 ANSI 转义 `\u001b`/`\u001B`，
/// 避免日志里一个 ESC 字符就让中文查询退化成全量 JSON 反序列化。
fn contains_non_ansi_unicode_escape(bytes: &[u8]) -> bool {
    let mut offset = 0usize;
    while let Some(rel) = memchr::memmem::find(&bytes[offset..], b"\\u") {
        let pos = offset + rel;
        let hex_start = pos + 2;
        if hex_start + 4 <= bytes.len() {
            let hex = &bytes[hex_start..hex_start + 4];
            if hex.eq_ignore_ascii_case(b"001b") {
                offset = hex_start + 4;
                continue;
            }
        }
        return true;
    }
    false
}

/// 将小于等于 `INLINE_RAW_SCAN_LIMIT` 的文件带取消检测地一次性读入复用缓冲区。
fn read_file_into_buf_cancellable(
    path: &Path,
    buf: &mut Vec<u8>,
    cancel: &SearchCancelToken,
) -> std::io::Result<bool> {
    let mut file = std::fs::File::open(path)?;
    let len_hint = file.metadata().map(|m| m.len()).unwrap_or(0);
    buf.clear();
    if len_hint > 0 && len_hint <= INLINE_RAW_SCAN_LIMIT {
        buf.reserve((len_hint as usize).saturating_sub(buf.capacity()));
    }
    let mut chunk = [0u8; 128 * 1024];
    loop {
        if cancel.is_cancelled() {
            return Ok(false);
        }
        let n = file.read(&mut chunk)?;
        if n == 0 {
            return Ok(true);
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() as u64 > INLINE_RAW_SCAN_LIMIT {
            return Err(std::io::Error::new(
                std::io::ErrorKind::FileTooLarge,
                "exceeded inline raw scan limit",
            ));
        }
    }
}

fn collapse_search_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_ws = true;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn find_case_insensitive_byte_span(text: &str, needle_lower: &str) -> Option<(usize, usize)> {
    let needle_chars: Vec<char> = needle_lower.chars().collect();
    if needle_chars.is_empty() {
        return None;
    }
    for (start_byte, _) in text.char_indices() {
        let mut ni = 0usize;
        let mut end_byte = start_byte;
        let mut matched = false;
        'outer: for (rel_idx, ch) in text[start_byte..].char_indices() {
            let char_end = start_byte + rel_idx + ch.len_utf8();
            for lc in ch.to_lowercase() {
                if needle_chars.get(ni) != Some(&lc) {
                    break 'outer;
                }
                ni += 1;
                if ni == needle_chars.len() {
                    end_byte = char_end;
                    matched = true;
                    break 'outer;
                }
            }
        }
        if matched {
            return Some((start_byte, end_byte));
        }
    }
    None
}

fn build_search_snippet(
    raw_text: &str,
    needle_lower: &str,
    pre_screen: &NeedlePreScreen,
    context_before: usize,
    context_after: usize,
) -> Option<(String, usize, usize)> {
    if needle_lower.is_empty() || raw_text.is_empty() || !pre_screen.raw_text_may_match(raw_text) {
        return None;
    }
    let compact = collapse_search_whitespace(raw_text);
    if compact.is_empty() {
        return None;
    }
    let (match_byte_start, match_byte_end) =
        find_case_insensitive_byte_span(&compact, needle_lower)?;
    let ctx_start = compact[..match_byte_start]
        .char_indices()
        .rev()
        .nth(context_before.saturating_sub(1))
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    let ctx_end = compact[match_byte_end..]
        .char_indices()
        .nth(context_after)
        .map(|(rel, _)| match_byte_end + rel)
        .unwrap_or(compact.len());
    let prefix = if ctx_start > 0 { "…" } else { "" };
    let suffix = if ctx_end < compact.len() { "…" } else { "" };
    let slice = &compact[ctx_start..ctx_end];
    let snippet = format!("{prefix}{slice}{suffix}");
    let match_start =
        prefix.encode_utf16().count() + compact[ctx_start..match_byte_start].encode_utf16().count();
    let match_len = compact[match_byte_start..match_byte_end]
        .encode_utf16()
        .count();
    Some((snippet, match_start, match_len))
}

#[inline]
fn text_matches_exact(raw_text: &str, needle_lower: &str, pre_screen: &NeedlePreScreen) -> bool {
    if needle_lower.is_empty() || raw_text.is_empty() || !pre_screen.raw_text_may_match(raw_text) {
        return false;
    }
    // 无空白且全为安全字符的单 token：若不含特殊 Unicode 膨胀，预筛命中即代表严格命中
    if pre_screen.covers_full_needle
        && !(pre_screen.any_has_i_or_k
            && NeedlePreScreen::contains_special_unicode_case_bytes(raw_text.as_bytes()))
    {
        return true;
    }
    let compact = collapse_search_whitespace(raw_text);
    !compact.is_empty() && find_case_insensitive_byte_span(&compact, needle_lower).is_some()
}

fn collect_task_subtask_texts(
    tool_name: &str,
    arguments: &str,
    pre_screen: &NeedlePreScreen,
) -> Vec<String> {
    if tool_name != "task" || arguments.trim().is_empty() {
        return Vec::new();
    }
    // 只有当原始参数串可能命中时才解析 JSON（同时兼容内部含 `\uXXXX` 的情形）
    if !pre_screen.raw_json_bytes_may_match(arguments.as_bytes()) {
        return Vec::new();
    }
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(arguments) else {
        return Vec::new();
    };
    let Some(tasks) = parsed.get("tasks").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(tasks.len());
    for item in tasks {
        let mut pieces = Vec::new();
        for key in ["subagent_type", "description", "prompt"] {
            if let Some(s) = item.get(key).and_then(serde_json::Value::as_str) {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    pieces.push(trimmed);
                }
            }
        }
        if !pieces.is_empty() {
            out.push(pieces.join(" · "));
        }
    }
    out
}

struct SessionMatchCollector<'a> {
    needle_lower: &'a str,
    pre_screen: &'a NeedlePreScreen,
    max_matches: usize,
    total: usize,
    matches: Vec<SearchContentMatchWire>,
    seen_call_outputs: std::collections::HashSet<String>,
    tool_owner_by_call_id: std::collections::HashMap<String, (Option<String>, usize, String)>,
}

impl<'a> SessionMatchCollector<'a> {
    fn new(needle_lower: &'a str, pre_screen: &'a NeedlePreScreen, max_matches: usize) -> Self {
        Self {
            needle_lower,
            pre_screen,
            max_matches,
            total: 0,
            matches: Vec::new(),
            seen_call_outputs: std::collections::HashSet::new(),
            tool_owner_by_call_id: std::collections::HashMap::new(),
        }
    }

    fn push_hit(
        &mut self,
        message_index: usize,
        message_id: Option<String>,
        part_kind: &'static str,
        text: Option<&str>,
        tool_name: Option<&str>,
    ) -> bool {
        let Some(raw) = text.filter(|s| !s.is_empty()) else {
            return false;
        };
        if self.matches.len() < self.max_matches {
            let Some((snippet, match_start, match_len)) =
                build_search_snippet(raw, self.needle_lower, self.pre_screen, 28, 52)
            else {
                return false;
            };
            self.total += 1;
            self.matches.push(SearchContentMatchWire {
                message_id,
                message_index,
                part_kind,
                tool_name: tool_name.map(str::to_string),
                snippet,
                match_start,
                match_len,
            });
            true
        } else if text_matches_exact(raw, self.needle_lower, self.pre_screen) {
            self.total += 1;
            true
        } else {
            false
        }
    }

    fn process_tool_calls<'b, I>(&mut self, msg_index: usize, msg_id: Option<&str>, tool_calls: I)
    where
        I: Iterator<Item = (&'b str, &'b str, &'b str)>,
    {
        for (call_id, raw_name, raw_args) in tool_calls {
            let t_name = if raw_name.is_empty() {
                "tool"
            } else {
                raw_name
            };
            if !call_id.is_empty() {
                self.tool_owner_by_call_id.insert(
                    call_id.to_string(),
                    (msg_id.map(str::to_string), msg_index, t_name.to_string()),
                );
            }
            if !raw_name.is_empty() {
                self.push_hit(
                    msg_index,
                    msg_id.map(str::to_string),
                    "tool_name",
                    Some(raw_name),
                    Some(t_name),
                );
            }
            let subtasks = collect_task_subtask_texts(raw_name, raw_args, self.pre_screen);
            let mut hit_subtask = false;
            for st_text in subtasks {
                if self.push_hit(
                    msg_index,
                    msg_id.map(str::to_string),
                    "tool_subtask",
                    Some(&st_text),
                    Some(t_name),
                ) {
                    hit_subtask = true;
                }
            }
            if !hit_subtask && !raw_args.is_empty() {
                self.push_hit(
                    msg_index,
                    msg_id.map(str::to_string),
                    "tool_args",
                    Some(raw_args),
                    Some(t_name),
                );
            }
        }
    }

    fn scan_display_records(
        &mut self,
        records: &[DisplayRecord],
        cancel: &SearchCancelToken,
    ) -> bool {
        for (idx, record) in records.iter().enumerate() {
            if idx % CANCEL_CHECK_RECORD_STRIDE == 0 && cancel.is_cancelled() {
                return false;
            }
            let internal = (record.synthetic && record.system_event.is_none())
                || record.internal_origin.as_deref() == Some("verify_cadence");
            if record.role.eq_ignore_ascii_case("system") || internal {
                continue;
            }
            let msg_id = Some(display_record_identity(record));
            let is_notice = record.system_event.is_some()
                || record.internal_origin.as_deref() == Some("turn_diagnostic")
                || record.notice_kind.is_some()
                || record.event_id.is_some();
            if is_notice {
                self.push_hit(idx, msg_id, "notice", Some(record.content.as_str()), None);
                continue;
            }
            if record.role.eq_ignore_ascii_case("user") {
                let (clean_user, _) = strip_vision_marker(&record.content);
                let clean_user =
                    jeikcode_capabilities::reminder::strip_injected_reminders_for_display(
                        &clean_user,
                    );
                self.push_hit(idx, msg_id, "user", Some(clean_user.as_str()), None);
                continue;
            }
            if record.role.eq_ignore_ascii_case("assistant") {
                self.push_hit(
                    idx,
                    msg_id.clone(),
                    "reasoning",
                    record.reasoning.as_deref(),
                    None,
                );
                let msg_id_ref = msg_id.as_deref();
                self.process_tool_calls(
                    idx,
                    msg_id_ref,
                    record
                        .tool_calls
                        .iter()
                        .map(|tc| (tc.id.as_str(), tc.name.as_str(), tc.arguments.as_str())),
                );
                self.push_hit(idx, msg_id, "text", Some(record.content.as_str()), None);
                continue;
            }
            if record.role.eq_ignore_ascii_case("tool") {
                let call_id = record.tool_call_id.as_deref().unwrap_or("");
                if !call_id.is_empty() && !self.seen_call_outputs.insert(call_id.to_string()) {
                    continue;
                }
                let (target_id, target_idx, tool_name) = self
                    .tool_owner_by_call_id
                    .get(call_id)
                    .cloned()
                    .map(|(oid, oidx, tname)| (oid, oidx, Some(tname)))
                    .unwrap_or_else(|| (msg_id, idx, None));
                self.push_hit(
                    target_idx,
                    target_id,
                    "tool_output",
                    Some(record.content.as_str()),
                    tool_name.as_deref(),
                );
                continue;
            }
            self.push_hit(idx, msg_id, "notice", Some(record.content.as_str()), None);
        }
        true
    }

    fn scan_message_infos(&mut self, messages: &[MessageInfo], cancel: &SearchCancelToken) -> bool {
        for (idx, msg) in messages.iter().enumerate() {
            if idx % CANCEL_CHECK_RECORD_STRIDE == 0 && cancel.is_cancelled() {
                return false;
            }
            if msg.role.eq_ignore_ascii_case("system") || msg.internal.unwrap_or(false) {
                continue;
            }
            let msg_id = msg.id.clone();
            let is_notice = msg.system_event.is_some()
                || msg.internal_origin.as_deref() == Some("turn_diagnostic")
                || msg.notice.is_some();
            if is_notice {
                self.push_hit(idx, msg_id, "notice", Some(msg.content.as_str()), None);
                continue;
            }
            if msg.role.eq_ignore_ascii_case("user") {
                let text = msg.display_text.as_deref().unwrap_or(msg.content.as_str());
                let clean_user =
                    jeikcode_capabilities::reminder::strip_injected_reminders_for_display(text);
                self.push_hit(idx, msg_id, "user", Some(clean_user.as_str()), None);
                continue;
            }
            if msg.role.eq_ignore_ascii_case("assistant") {
                self.push_hit(
                    idx,
                    msg_id.clone(),
                    "reasoning",
                    msg.reasoning.as_deref(),
                    None,
                );
                if let Some(calls) = msg.tool_calls.as_deref() {
                    self.process_tool_calls(
                        idx,
                        msg_id.as_deref(),
                        calls
                            .iter()
                            .map(|tc| (tc.id.as_str(), tc.name.as_str(), tc.arguments.as_str())),
                    );
                }
                self.push_hit(idx, msg_id, "text", Some(msg.content.as_str()), None);
                continue;
            }
            if msg.role.eq_ignore_ascii_case("tool") {
                let call_id = msg
                    .tool_result
                    .as_ref()
                    .map(|r| r.call_id.as_str())
                    .unwrap_or("");
                if !call_id.is_empty() && !self.seen_call_outputs.insert(call_id.to_string()) {
                    continue;
                }
                let out_text = msg
                    .tool_result
                    .as_ref()
                    .filter(|_| msg.content.is_empty())
                    .map(|r| r.summary.as_str())
                    .unwrap_or(msg.content.as_str());
                let (target_id, target_idx, tool_name) = self
                    .tool_owner_by_call_id
                    .get(call_id)
                    .cloned()
                    .map(|(oid, oidx, tname)| (oid, oidx, Some(tname)))
                    .unwrap_or_else(|| (msg_id, idx, None));
                self.push_hit(
                    target_idx,
                    target_id,
                    "tool_output",
                    Some(out_text),
                    tool_name.as_deref(),
                );
                continue;
            }
            self.push_hit(idx, msg_id, "notice", Some(msg.content.as_str()), None);
        }
        true
    }
}

#[inline]
fn entry_matches_title_or_id(
    entry: &CatalogEntry,
    needle_lower: &str,
    pre: &NeedlePreScreen,
) -> bool {
    if needle_lower.is_empty() {
        return false;
    }
    if entry.id.to_lowercase().starts_with(needle_lower) {
        return true;
    }
    if pre.raw_text_may_match(&entry.name) && entry.name.to_lowercase().contains(needle_lower) {
        return true;
    }
    let dir = entry.working_dir.to_string_lossy();
    pre.raw_text_may_match(&dir) && dir.to_lowercase().contains(needle_lower)
}

/// 在回落加载完整会话视图前，对 `.snapshot`/`.snapshot.inflight`/`.ui.json`/`.json`/`.display.jsonl`
/// 做原始字节预筛；任何现存候选文件命中即返回 `true`。
fn fallback_session_files_may_match(
    sessions_root: &Path,
    entry: &CatalogEntry,
    pre_screen: &NeedlePreScreen,
    file_buf: &mut Vec<u8>,
    cancel: &SearchCancelToken,
) -> bool {
    // In SQLite mode residual files in `sessions/` may be stale relative to live shard data.
    if jeikcode_capabilities::session::sqlite_engine::sqlite_data_dir_for_sessions_root(
        sessions_root,
    )
    .is_some()
    {
        return true;
    }
    let bucket_dir = sessions_root.join(&entry.project_bucket);
    let mut candidates = Vec::with_capacity(5);
    if entry.presence == CatalogPresence::LegacyOnly {
        candidates.push(bucket_dir.join(format!("{}.json", entry.id)));
    } else {
        candidates.push(bucket_dir.join(format!("{}.snapshot", entry.id)));
        candidates.push(bucket_dir.join(format!("{}.snapshot.inflight", entry.id)));
        candidates.push(bucket_dir.join(format!("{}.ui.json", entry.id)));
        candidates.push(bucket_dir.join(format!("{}.display.jsonl", entry.id)));
        if entry.presence == CatalogPresence::Both {
            candidates.push(bucket_dir.join(format!("{}.json", entry.id)));
        }
    }

    let mut checked_any = false;
    for path in candidates {
        if cancel.is_cancelled() {
            return false;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        checked_any = true;
        if meta.len() <= INLINE_RAW_SCAN_LIMIT {
            match read_file_into_buf_cancellable(&path, file_buf, cancel) {
                Ok(true) => {
                    if pre_screen.raw_json_bytes_may_match(file_buf) {
                        return true;
                    }
                }
                Ok(false) => return false,
                Err(_) => return true,
            }
        } else {
            match pre_screen.stream_json_file_may_match(&path, file_buf, cancel) {
                Ok(true) => return true,
                Ok(false) => {}
                Err(_) => return true,
            }
        }
    }
    // 若无法确定磁盘候选文件，保守放行交由现有加载器兜底
    !checked_any
}

/// 跨全部项目执行可取消的穿透检索（标题 + 对话正文/思考/工具入参输出/通知 + 状态与时间范围过滤）。
pub(crate) fn search_sessions_deep_in_root_cancellable(
    sessions_root: &Path,
    keyword: &str,
    filters: SessionSearchFilters,
    active_ids: &std::collections::HashSet<String>,
    cancel: &SearchCancelToken,
) -> std::io::Result<Vec<SessionSearchHitWire>> {
    let needle_lower = keyword.trim().to_lowercase();
    if needle_lower.is_empty() && !filters.has_any_filter() {
        return Ok(Vec::new());
    }
    if cancel.is_cancelled() {
        return Ok(Vec::new());
    }

    let scan = catalog_scan_in_root(sessions_root)?;
    if cancel.is_cancelled() {
        return Ok(Vec::new());
    }
    let active = active_catalog_location(&scan.entries);
    let mut entries: Vec<_> = scan
        .entries
        .into_iter()
        .filter(|entry| {
            !is_system_temp_dir(&entry.working_dir)
                && catalog_entry_is_visible(sessions_root, entry, active.as_ref())
                && filters.matches_status(&entry.id, active_ids)
                && (filters.time_field != SearchTimeFieldWire::LastActive
                    || filters
                        .matches_time_ms(u64::try_from(entry.updated_at_ms.max(0)).unwrap_or(0)))
        })
        .collect();
    if entries.is_empty() || cancel.is_cancelled() {
        return Ok(Vec::new());
    }
    entries.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));

    let pre_screen = NeedlePreScreen::new(&needle_lower);
    let has_needle = !needle_lower.is_empty();
    let n = entries.len();
    let max_workers = std::thread::available_parallelism()
        .map(|p| p.get())
        .unwrap_or(6)
        .clamp(4, 8);
    let worker_count = n.min(max_workers).max(1);
    let cursor = AtomicUsize::new(0);
    let results: Vec<Mutex<Option<SessionSearchHitWire>>> =
        (0..n).map(|_| Mutex::new(None)).collect();

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            scope.spawn(|| {
                let mut file_buf: Vec<u8> = Vec::with_capacity(64 * 1024);
                loop {
                    if cancel.is_cancelled() {
                        break;
                    }
                    let idx = cursor.fetch_add(1, Ordering::Relaxed);
                    if idx >= n {
                        break;
                    }
                    let base_entry = &entries[idx];
                    let display_manager = NativeSessionManager::with_root(
                        sessions_root.join(&base_entry.project_bucket),
                    );
                    let fallback_created_ms =
                        u64::try_from(base_entry.created_at_ms.max(0)).unwrap_or(0);
                    let updated_ms = u64::try_from(base_entry.updated_at_ms.max(0)).unwrap_or(0);

                    let cached_display = peek_display_cached(&display_manager, &base_entry.id);
                    let mut first_request_ms: Option<u64> = cached_display
                        .as_ref()
                        .and_then(|(_, records)| first_request_ms_from_display_records(records));

                    // 若按 FirstRequest 过滤时间范围，先仅读头部确认时间窗口，窗口外直接跳过正文扫描
                    if filters.time_field == SearchTimeFieldWire::FirstRequest
                        && filters.has_time_bounds()
                    {
                        let resolved_fr = first_request_ms.unwrap_or_else(|| {
                            load_first_request_ms_for_entry(sessions_root, base_entry)
                        });
                        first_request_ms = Some(resolved_fr);
                        if !filters.matches_time_ms(resolved_fr) {
                            continue;
                        }
                    }

                    let mut title_match =
                        entry_matches_title_or_id(base_entry, &needle_lower, &pre_screen);
                    let mut collector = SessionMatchCollector::new(
                        &needle_lower,
                        &pre_screen,
                        SEARCH_MAX_MATCHES_PER_SESSION,
                    );
                    let mut loaded_view_name: Option<String> = None;

                    if has_needle {
                        if let Some((ref meta, ref records)) = cached_display {
                            if meta.complete {
                                if !collector.scan_display_records(records, cancel) {
                                    break;
                                }
                            } else if title_match
                                || fallback_session_files_may_match(
                                    sessions_root,
                                    base_entry,
                                    &pre_screen,
                                    &mut file_buf,
                                    cancel,
                                )
                            {
                                if cancel.is_cancelled() {
                                    break;
                                }
                                if let Ok(Some(view)) =
                                    crate::legacy_convert::load_catalog_session_view_in_project_root(
                                        sessions_root,
                                        &base_entry.project_bucket,
                                        &base_entry.id,
                                    )
                                {
                                    loaded_view_name = Some(view.meta.name.clone());
                                    if let Ok(msgs) =
                                        merge_catalog_session_messages_for_display(&view)
                                    {
                                        if first_request_ms.is_none() {
                                            first_request_ms =
                                                first_request_ms_from_message_infos(&msgs);
                                        }
                                        if !collector.scan_message_infos(&msgs, cancel) {
                                            break;
                                        }
                                    } else if !collector.scan_display_records(records, cancel) {
                                        break;
                                    }
                                } else if !collector.scan_display_records(records, cancel) {
                                    break;
                                }
                            }
                        } else if let Ok(Some(display_meta)) =
                            display_manager.read_complete_display_meta(&base_entry.id)
                        {
                            let display_path = match display_manager.display_path(&base_entry.id) {
                                Ok(p) => p,
                                Err(_) => continue,
                            };
                            let sqlite_dir =
                                jeikcode_capabilities::session::sqlite_context_for_bucket(
                                    display_manager.root(),
                                )
                                .map(|(d, _)| d);
                            let file_len = if sqlite_dir.is_some() {
                                0
                            } else {
                                std::fs::metadata(&display_path)
                                    .map(|m| m.len())
                                    .unwrap_or(u64::MAX)
                            };
                            let mut parsed_records: Option<Vec<DisplayRecord>> = None;
                            let mut parsed_inline_attempted = false;
                            let mut raw_matched = false;

                            if let Some(data_dir) = sqlite_dir {
                                let loaded =
                                    jeikcode_capabilities::session::SqliteSessionStore::open_shared(
                                        &data_dir,
                                    )
                                    .and_then(|store| {
                                        store.load_session_doc(&base_entry.id, "display_log")
                                    });
                                match loaded {
                                    Ok(Some(bytes)) => {
                                        file_buf = bytes;
                                        raw_matched =
                                            pre_screen.raw_json_bytes_may_match(&file_buf);
                                        if !raw_matched && !title_match {
                                            continue;
                                        }
                                        if first_request_ms.is_none() && !raw_matched {
                                            first_request_ms =
                                                first_request_ms_from_display_bytes(&file_buf);
                                        }
                                        if raw_matched {
                                            parsed_inline_attempted = true;
                                            if let Ok(Some(recs)) =
                                                NativeSessionManager::parse_display_records_bytes(
                                                    &display_meta,
                                                    &file_buf,
                                                )
                                            {
                                                if first_request_ms.is_none() {
                                                    first_request_ms =
                                                        first_request_ms_from_display_records(
                                                            &recs,
                                                        );
                                                }
                                                parsed_records = Some(recs);
                                            }
                                        }
                                    }
                                    Ok(None) => {
                                        if !title_match {
                                            continue;
                                        }
                                    }
                                    Err(_) => {
                                        raw_matched = true;
                                    }
                                }
                            } else if file_len <= INLINE_RAW_SCAN_LIMIT {
                                match read_file_into_buf_cancellable(
                                    &display_path,
                                    &mut file_buf,
                                    cancel,
                                ) {
                                    Ok(true) => {
                                        raw_matched =
                                            pre_screen.raw_json_bytes_may_match(&file_buf);
                                        if !raw_matched && !title_match {
                                            continue;
                                        }
                                        if first_request_ms.is_none() && !raw_matched {
                                            first_request_ms =
                                                first_request_ms_from_display_bytes(&file_buf);
                                        }
                                        if raw_matched {
                                            parsed_inline_attempted = true;
                                            if let Ok(Some(recs)) =
                                                NativeSessionManager::parse_display_records_bytes(
                                                    &display_meta,
                                                    &file_buf,
                                                )
                                            {
                                                if first_request_ms.is_none() {
                                                    first_request_ms =
                                                        first_request_ms_from_display_records(
                                                            &recs,
                                                        );
                                                }
                                                parsed_records = Some(recs);
                                            }
                                        }
                                    }
                                    Ok(false) => break,
                                    Err(_) => {
                                        raw_matched = true;
                                    }
                                }
                            } else {
                                match pre_screen.stream_json_file_may_match(
                                    &display_path,
                                    &mut file_buf,
                                    cancel,
                                ) {
                                    Ok(true) => {
                                        raw_matched = true;
                                    }
                                    Ok(false) => {
                                        if !title_match {
                                            continue;
                                        }
                                        if first_request_ms.is_none() {
                                            first_request_ms =
                                                stream_first_request_ms_from_display_file(
                                                    &display_path,
                                                );
                                        }
                                    }
                                    Err(_) => {
                                        raw_matched = true;
                                    }
                                }
                            }

                            if raw_matched {
                                if let Some(recs) = parsed_records {
                                    if !collector.scan_display_records(&recs, cancel) {
                                        break;
                                    }
                                } else if let Some((_, recs)) = (!parsed_inline_attempted)
                                    .then(|| display_manager.read_display(&base_entry.id).ok().flatten())
                                    .flatten()
                                {
                                    if first_request_ms.is_none() {
                                        first_request_ms =
                                            first_request_ms_from_display_records(&recs);
                                    }
                                    if !collector.scan_display_records(&recs, cancel) {
                                        break;
                                    }
                                } else if let Ok(Some(view)) =
                                    crate::legacy_convert::load_catalog_session_view_in_project_root(
                                        sessions_root,
                                        &base_entry.project_bucket,
                                        &base_entry.id,
                                    )
                                {
                                    loaded_view_name = Some(view.meta.name.clone());
                                    if let Ok(msgs) =
                                        merge_catalog_session_messages_for_display(&view)
                                    {
                                        if first_request_ms.is_none() {
                                            first_request_ms =
                                                first_request_ms_from_message_infos(&msgs);
                                        }
                                        if !collector.scan_message_infos(&msgs, cancel) {
                                            break;
                                        }
                                    }
                                }
                            }
                        } else {
                            // 无完整 `.display.jsonl` 时，对 `.snapshot`/`.ui.json`/`.json` 做原始字节预筛
                            if !title_match
                                && !fallback_session_files_may_match(
                                    sessions_root,
                                    base_entry,
                                    &pre_screen,
                                    &mut file_buf,
                                    cancel,
                                )
                            {
                                continue;
                            }
                            if cancel.is_cancelled() {
                                break;
                            }
                            if let Ok(Some(view)) =
                                crate::legacy_convert::load_catalog_session_view_in_project_root(
                                    sessions_root,
                                    &base_entry.project_bucket,
                                    &base_entry.id,
                                )
                            {
                                loaded_view_name = Some(view.meta.name.clone());
                                if let Ok(msgs) = merge_catalog_session_messages_for_display(&view)
                                {
                                    if first_request_ms.is_none() {
                                        first_request_ms =
                                            first_request_ms_from_message_infos(&msgs);
                                    }
                                    if !collector.scan_message_infos(&msgs, cancel) {
                                        break;
                                    }
                                }
                            }
                        }
                    }

                    if !has_needle || title_match || collector.total > 0 {
                        if first_request_ms.is_none() {
                            first_request_ms = Some(load_first_request_ms_for_entry(
                                sessions_root,
                                base_entry,
                            ));
                        }
                        let resolved_first_request_ms =
                            first_request_ms.unwrap_or(fallback_created_ms);
                        let target_ts_ms = match filters.time_field {
                            SearchTimeFieldWire::FirstRequest => resolved_first_request_ms,
                            SearchTimeFieldWire::LastActive => updated_ms,
                        };
                        if !filters.matches_time_ms(target_ts_ms) {
                            continue;
                        }

                        // 仅对最终命中且标题仍是占位名的会话做延迟修复，避免全盘预先扫描
                        let mut repaired_entry = base_entry.clone();
                        if SessionMeta::name_needs_fallback(&repaired_entry.name, &repaired_entry.id)
                        {
                            if let Some(name) = loaded_view_name {
                                repaired_entry.name = name;
                            } else {
                                crate::legacy_convert::repair_catalog_names_for_display_in_root(
                                    sessions_root,
                                    std::slice::from_mut(&mut repaired_entry),
                                );
                            }
                            if has_needle {
                                title_match = entry_matches_title_or_id(
                                    &repaired_entry,
                                    &needle_lower,
                                    &pre_screen,
                                );
                                if !title_match && collector.total == 0 {
                                    continue;
                                }
                            }
                        }

                        let mut base = catalog_entry_with_project(&repaired_entry);
                        base.meta.first_request_at = Some(resolved_first_request_ms / 1_000);
                        let hit = SessionSearchHitWire {
                            base,
                            title_match,
                            match_count: collector.total,
                            matches: collector.matches,
                        };
                        if let Ok(mut slot) = results[idx].lock() {
                            *slot = Some(hit);
                        }
                    }
                }
            });
        }
    });

    if cancel.is_cancelled() {
        return Ok(Vec::new());
    }

    Ok(results
        .into_iter()
        .filter_map(|slot| slot.into_inner().ok().flatten())
        .collect())
}

#[cfg(test)]
pub(crate) fn search_sessions_deep_in_root(
    sessions_root: &Path,
    keyword: &str,
    filters: SessionSearchFilters,
    active_ids: &std::collections::HashSet<String>,
) -> std::io::Result<Vec<SessionSearchHitWire>> {
    search_sessions_deep_in_root_cancellable(
        sessions_root,
        keyword,
        filters,
        active_ids,
        &SearchCancelToken::default(),
    )
}

/// 仅按标题 / 工作目录 / 会话 ID 检索跨项目会话，支持状态与时间筛选以及合作式取消。
pub(crate) fn search_sessions_by_name_in_root_cancellable(
    sessions_root: &Path,
    keyword: &str,
    filters: SessionSearchFilters,
    active_ids: &std::collections::HashSet<String>,
    cancel: &SearchCancelToken,
) -> std::io::Result<Vec<SessionMetaWithProject>> {
    let keyword_lower = keyword.trim().to_lowercase();
    let pre_screen = NeedlePreScreen::new(&keyword_lower);
    let mut entries: Vec<_> = catalog_scan_in_root(sessions_root)?
        .entries
        .into_iter()
        .filter(|entry| {
            entry.message_count > 0
                && !is_system_temp_dir(&entry.working_dir)
                && filters.matches_status(&entry.id, active_ids)
                && (filters.time_field != SearchTimeFieldWire::LastActive
                    || filters
                        .matches_time_ms(u64::try_from(entry.updated_at_ms.max(0)).unwrap_or(0)))
        })
        .collect();
    if cancel.is_cancelled() {
        return Ok(Vec::new());
    }
    crate::legacy_convert::repair_catalog_names_for_display_in_root(sessions_root, &mut entries);
    let mut out = Vec::new();
    for entry in &entries {
        if cancel.is_cancelled() {
            return Ok(Vec::new());
        }
        if !keyword_lower.is_empty()
            && !entry_matches_title_or_id(entry, &keyword_lower, &pre_screen)
        {
            continue;
        }
        let first_req_ms = if filters.time_field == SearchTimeFieldWire::FirstRequest {
            load_first_request_ms_for_entry(sessions_root, entry)
        } else {
            u64::try_from(entry.created_at_ms.max(0)).unwrap_or(0)
        };
        let target_ts_ms = match filters.time_field {
            SearchTimeFieldWire::FirstRequest => first_req_ms,
            SearchTimeFieldWire::LastActive => {
                u64::try_from(entry.updated_at_ms.max(0)).unwrap_or(0)
            }
        };
        if !filters.matches_time_ms(target_ts_ms) {
            continue;
        }
        let mut meta = catalog_entry_with_project(entry);
        meta.meta.first_request_at = Some(first_req_ms / 1_000);
        out.push(meta);
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) fn search_sessions_by_name_in_root(
    sessions_root: &Path,
    keyword: &str,
    filters: SessionSearchFilters,
    active_ids: &std::collections::HashSet<String>,
) -> std::io::Result<Vec<SessionMetaWithProject>> {
    search_sessions_by_name_in_root_cancellable(
        sessions_root,
        keyword,
        filters,
        active_ids,
        &SearchCancelToken::default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prescreen_matches_ascii_cjk_mixed_and_json_escaped_strings() {
        let pre = NeedlePreScreen::new("taskcoordinator");
        assert!(pre.raw_json_bytes_may_match(br#"{"content":"pub struct TaskCoordinator"}"#));
        assert!(!pre.raw_json_bytes_may_match(br#"{"content":"no match here"}"#));

        let cjk = NeedlePreScreen::new("并发安全");
        assert!(cjk.raw_json_bytes_may_match("{\"content\":\"请检查并发安全\"}".as_bytes()));
        assert!(!cjk.raw_json_bytes_may_match("{\"content\":\"请检查内存安全\"}".as_bytes()));
        // 含 `\uXXXX` 转义且查询含非 ASCII 时保守放行
        assert!(cjk.raw_json_bytes_may_match(br#"{"content":"\u5e76\u53d1\u5b89\u5168"}"#));

        let mixed = NeedlePreScreen::new("死锁mutex");
        assert!(mixed.raw_json_bytes_may_match("死锁Mutex锁".as_bytes()));
        assert!(!mixed.raw_json_bytes_may_match("死锁RwLock".as_bytes()));

        let multi = NeedlePreScreen::new("foo \"bar\" baz");
        assert!(multi.raw_json_bytes_may_match(br#"{"args":"foo\n\"bar\"\tbaz"}"#));
        assert!(!multi.raw_json_bytes_may_match(br#"{"args":"foo\n\"qux\"\tbaz"}"#));
    }

    #[test]
    fn prescreen_handles_special_unicode_case_folding_without_false_negatives() {
        let pre_k = NeedlePreScreen::new("kelvin");
        // K (U+212A) 小写为 'k'，存在特殊字节时保守放行
        assert!(pre_k.raw_text_may_match("\u{212A}elvin"));
        let pre_i = NeedlePreScreen::new("i");
        assert!(pre_i.raw_text_may_match("\u{0130}"));
    }

    #[test]
    fn stream_prescreen_catches_tokens_spanning_chunk_boundary() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("chunked.display.jsonl");
        let mut payload = vec![b'x'; STREAM_CHUNK_BYTES - 4];
        payload.extend_from_slice(b"NeedleSpanBoundary");
        payload.extend_from_slice(&vec![b'y'; 1024]);
        std::fs::write(&path, &payload).unwrap();

        let pre = NeedlePreScreen::new("needlespanboundary");
        let mut scratch = Vec::new();
        let cancel = SearchCancelToken::default();
        assert!(pre
            .stream_json_file_may_match(&path, &mut scratch, &cancel)
            .unwrap());

        cancel.cancel();
        assert!(!pre
            .stream_json_file_may_match(&path, &mut scratch, &cancel)
            .unwrap());
    }

    #[test]
    fn deep_search_counts_beyond_max_matches_and_respects_cancel_guard() {
        use jeikcode_capabilities::session::{
            DisplayRecord, PresentationFile, SessionManager, SessionMeta, SessionOrigin,
            StorageOwner,
        };

        let tmp = tempfile::tempdir().unwrap();
        let bucket = "0123456789abcdef";
        let sid = "deep-many-hits";
        let manager = SessionManager::with_root(tmp.path().join(bucket));
        let lease = manager.acquire_lease(sid).unwrap();
        let mut msgs = Vec::new();
        let mut records = Vec::new();
        for i in 0..25u64 {
            let text = format!("needle_overflow line #{i}");
            msgs.push(jeikcode_kernel::message::Message::user(text.clone()));
            records.push(DisplayRecord {
                turn_id: i + 1,
                index: 0,
                seq: i + 1,
                role: "user".into(),
                id: Some(format!("u-{i}")),
                content: text,
                created_at: Some(1_762_400_000_000 + i * 1000),
                ..Default::default()
            });
        }
        let snapshot = jeikcode_kernel::message::SessionSnapshot::new(msgs);
        let mut meta = SessionMeta::new(sid, "/overflow/proj", 1_762_400_000_000);
        meta.name = "多命中统计会话".into();
        meta.user_renamed = true;
        meta.owner = StorageOwner::Native;
        meta.origin = SessionOrigin::Manual;
        meta.message_count = 25;
        manager
            .commit_native_import(
                &lease,
                Some(&snapshot),
                Some(&PresentationFile::default()),
                &meta,
            )
            .unwrap();
        manager.write_display_backfill(sid, &records, 25).unwrap();
        drop(lease);

        let hits = search_sessions_deep_in_root(
            tmp.path(),
            "needle_overflow",
            SessionSearchFilters::default(),
            &std::collections::HashSet::new(),
        )
        .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].match_count, 25);
        assert_eq!(hits[0].matches.len(), SEARCH_MAX_MATCHES_PER_SESSION);
        assert_eq!(hits[0].base.meta.first_request_at, Some(1_762_400_000));

        // 模拟 Drop 守卫触发取消：一旦 Future 被中断，搜索立即返回空而不继续扫盘
        let (token, guard) = SearchCancelToken::new();
        drop(guard);
        assert!(token.is_cancelled());
        let aborted = search_sessions_deep_in_root_cancellable(
            tmp.path(),
            "needle_overflow",
            SessionSearchFilters::default(),
            &std::collections::HashSet::new(),
            &token,
        )
        .unwrap();
        assert!(aborted.is_empty());
    }

    #[test]
    fn deep_search_repairs_placeholder_name_lazily_without_false_default_hit() {
        use jeikcode_capabilities::session::{
            DisplayRecord, PresentationFile, SessionManager, SessionMeta, SessionOrigin,
            StorageOwner,
        };

        let tmp = tempfile::tempdir().unwrap();
        let bucket = "0123456789abcdef";
        let sid = "placeholder-session-1";
        let manager = SessionManager::with_root(tmp.path().join(bucket));
        let lease = manager.acquire_lease(sid).unwrap();
        let snapshot = jeikcode_kernel::message::SessionSnapshot::new(vec![
            jeikcode_kernel::message::Message::user("修复登录态刷新异常"),
        ]);
        let mut meta = SessionMeta::new(sid, "/repair/proj", 1_762_400_000_000);
        meta.name = "default".into();
        meta.user_renamed = false;
        meta.owner = StorageOwner::Native;
        meta.origin = SessionOrigin::Manual;
        meta.message_count = 1;
        manager
            .commit_native_import(
                &lease,
                Some(&snapshot),
                Some(&PresentationFile::default()),
                &meta,
            )
            .unwrap();
        let records = vec![DisplayRecord {
            turn_id: 1,
            index: 0,
            seq: 1,
            role: "user".into(),
            id: Some("u-1".into()),
            content: "修复登录态刷新异常".into(),
            created_at: Some(1_762_400_500_000),
            ..Default::default()
        }];
        manager.write_display_backfill(sid, &records, 1).unwrap();
        drop(lease);

        // 搜索占位名 "default" 不应误命中已可从首条提问修复标题的会话
        let default_hits = search_sessions_deep_in_root(
            tmp.path(),
            "default",
            SessionSearchFilters::default(),
            &std::collections::HashSet::new(),
        )
        .unwrap();
        assert!(default_hits.is_empty());

        // 搜索真实内容关键词时，延迟补全标题并同步标记 title_match = true
        let real_hits = search_sessions_deep_in_root(
            tmp.path(),
            "登录态",
            SessionSearchFilters::default(),
            &std::collections::HashSet::new(),
        )
        .unwrap();
        assert_eq!(real_hits.len(), 1);
        assert_eq!(real_hits[0].base.meta.name, "修复登录态刷新异常");
        assert!(real_hits[0].title_match);
        assert_eq!(real_hits[0].match_count, 1);
    }

    #[test]
    fn search_routes_system_event_to_notice_strips_back_process_and_skips_synthetic_first_ts() {
        use jeikcode_capabilities::session::DisplayRecord;
        use jeikcode_kernel::task_coordinator::{
            SystemEventKind, SystemEventMeta, SystemEventTaskRef,
        };
        use jeikcode_kernel::tool::TaskKind;

        let records = vec![
            DisplayRecord {
                turn_id: 1,
                index: 0,
                seq: 1,
                role: "user".into(),
                id: Some("ev-1".into()),
                content: "<system-event type=\"task_completed\">cargo test finished</system-event>"
                    .into(),
                synthetic: true,
                system_event: Some(SystemEventMeta {
                    kind: SystemEventKind::TaskCompleted,
                    tasks: vec![SystemEventTaskRef {
                        task_id: "job_01".into(),
                        kind: TaskKind::PromotedForeground,
                        pty: false,
                        command: "cargo test".into(),
                        exit_code: Some(0),
                        duration_secs: 25,
                        log_path: None,
                        error_snippet: None,
                        progress_summary: None,
                        owner: Some("agent".into()),
                        reason_code: None,
                        reason_detail: None,
                    }],
                }),
                created_at: Some(1_000_000_000_000),
                ..Default::default()
            },
            DisplayRecord {
                turn_id: 1,
                index: 1,
                seq: 2,
                role: "user".into(),
                id: Some("u-1".into()),
                content: "check release status\n\n<system-reminder>\nCurrent date: 2026-12-15\n</system-reminder>\n\n<back_process>\n- command 1: sleep 30\n</back_process>".into(),
                created_at: Some(1_762_500_000_000),
                ..Default::default()
            },
        ];
        assert_eq!(
            first_request_ms_from_display_records(&records),
            Some(1_762_500_000_000)
        );

        let token = SearchCancelToken::default();
        let notice_pre = NeedlePreScreen::new("cargo test");
        let mut notice_collector = SessionMatchCollector::new("cargo test", &notice_pre, 20);
        assert!(notice_collector.scan_display_records(&records, &token));
        assert_eq!(notice_collector.matches.len(), 1);
        assert_eq!(notice_collector.matches[0].part_kind, "notice");

        let stripped_pre = NeedlePreScreen::new("sleep 30");
        let mut stripped_collector = SessionMatchCollector::new("sleep 30", &stripped_pre, 20);
        assert!(stripped_collector.scan_display_records(&records, &token));
        assert!(
            stripped_collector.matches.is_empty(),
            "trailing <back_process> block must not match user search"
        );

        let info_msg = crate::MessageInfo {
            role: "user".into(),
            id: Some("ev-msg-2".into()),
            content: "task failed with exit 1".into(),
            synthetic: true,
            internal: Some(false),
            system_event: records[0].system_event.clone(),
            ..Default::default()
        };
        let info_pre = NeedlePreScreen::new("exit 1");
        let mut info_collector = SessionMatchCollector::new("exit 1", &info_pre, 20);
        assert!(info_collector.scan_message_infos(&[info_msg], &token));
        assert_eq!(info_collector.matches.len(), 1);
        assert_eq!(info_collector.matches[0].part_kind, "notice");
    }
}
