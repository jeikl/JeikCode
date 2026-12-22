//! Persistent PTY sessions for Bash `run_mode=service|handoff` tasks.
//!
//! Reuses the same `portable-pty` backend as the daemon terminal (ConPTY on
//! Windows, POSIX pty on Unix). A session keeps the master/reader/writer alive
//! after the initial Bash tool call returns so `task_ctl` can incrementally
//! read output and send input (`write_stdin`).

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};

const OUTPUT_MAX_BYTES: usize = 512 * 1024;
const OUTPUT_KEEP_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PtyExitState {
    Running,
    Exited { code: Option<i32> },
}

#[derive(Clone, Debug)]
pub struct PtyOutputSlice {
    pub data: String,
    pub cursor: u64,
    pub start_offset: u64,
    pub reset: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PtyInputSource {
    Agent,
    User,
}

#[derive(Clone, Debug)]
pub struct PtyInputEvent {
    pub seq: u64,
    pub source: PtyInputSource,
    pub bytes: u64,
    /// Escaped short preview; `None` when redacted as sensitive.
    pub preview: Option<String>,
    /// Output byte offset right before this input was written, used to slice
    /// per-step incremental output when the user returns control.
    pub output_offset_before: u64,
}

const INPUT_EVENTS_MAX: usize = 128;
const INPUT_PREVIEW_MAX_CHARS: usize = 200;
const SENSITIVE_OUTPUT_TAIL_BYTES: usize = 512;

#[derive(Debug, Default)]
struct OutputBuffer {
    text: String,
    end_offset: u64,
}

impl OutputBuffer {
    fn push(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.text.push_str(text);
        self.end_offset = self.end_offset.saturating_add(text.len() as u64);
        self.trim_if_needed();
    }

    fn trim_if_needed(&mut self) {
        if self.text.len() > OUTPUT_MAX_BYTES {
            let mut cut = self.text.len() - OUTPUT_KEEP_BYTES;
            while cut < self.text.len() && !self.text.is_char_boundary(cut) {
                cut += 1;
            }
            self.text.drain(..cut);
        }
    }

    fn start_offset(&self) -> u64 {
        self.end_offset.saturating_sub(self.text.len() as u64)
    }

    fn tail(&self, max_bytes: usize) -> String {
        if max_bytes == 0 || self.text.is_empty() {
            return String::new();
        }
        let mut cut = self.text.len().saturating_sub(max_bytes);
        while cut < self.text.len() && !self.text.is_char_boundary(cut) {
            cut += 1;
        }
        self.text[cut..].to_string()
    }

    fn slice_since(&self, since: Option<u64>, max_bytes: usize) -> PtyOutputSlice {
        let start_offset = self.start_offset();
        let requested = since.unwrap_or(start_offset);
        let reset = requested < start_offset;
        let mut rel = if reset {
            0usize
        } else {
            (requested - start_offset) as usize
        };
        if rel > self.text.len() {
            rel = self.text.len();
        }
        while rel < self.text.len() && !self.text.is_char_boundary(rel) {
            rel += 1;
        }
        let max_bytes = max_bytes.max(1);
        let mut end = (rel + max_bytes).min(self.text.len());
        while end < self.text.len() && !self.text.is_char_boundary(end) {
            end += 1;
        }
        let data = self.text[rel..end].to_string();
        PtyOutputSlice {
            data,
            cursor: start_offset + end as u64,
            start_offset,
            reset,
        }
    }

    fn slice_range(&self, from: u64, to: u64, max_bytes: usize) -> String {
        let start_offset = self.start_offset();
        let clamped_from = from.max(start_offset);
        let clamped_to = to.min(self.end_offset);
        if clamped_to <= clamped_from {
            return String::new();
        }
        let mut rel_start = (clamped_from - start_offset) as usize;
        let mut rel_end = (clamped_to - start_offset) as usize;
        if rel_end.saturating_sub(rel_start) > max_bytes.max(1) {
            rel_start = rel_end - max_bytes.max(1);
        }
        while rel_start < rel_end && !self.text.is_char_boundary(rel_start) {
            rel_start += 1;
        }
        while rel_end > rel_start && !self.text.is_char_boundary(rel_end) {
            rel_end -= 1;
        }
        self.text[rel_start..rel_end].to_string()
    }
}

struct AnsiCleaner {
    state: u8,
    last_cr: bool,
    csi: String,
    /// 1-based row tracked from emitted newlines / CUP so ConPTY cursor jumps
    /// over blank rows can be translated back into plain-text newlines.
    row: usize,
    screen_rows: usize,
}

impl Default for AnsiCleaner {
    fn default() -> Self {
        Self::with_rows(24)
    }
}

impl AnsiCleaner {
    fn with_rows(rows: u16) -> Self {
        Self {
            state: 0,
            last_cr: false,
            csi: String::new(),
            row: 1,
            screen_rows: rows.clamp(1, 200) as usize,
        }
    }

    fn emit_newline(&mut self, out: &mut String) {
        out.push('\n');
        self.last_cr = false;
        if self.row < self.screen_rows {
            self.row += 1;
        }
    }

    fn csi_arg(params: &str, index: usize, default: usize) -> usize {
        params
            .split(';')
            .nth(index)
            .and_then(|v| {
                if v.is_empty() {
                    None
                } else {
                    v.parse::<usize>().ok()
                }
            })
            .filter(|&n| n > 0)
            .unwrap_or(default)
    }

    /// ConPTY 用光标移动序列编码空行（CUP 跳行）与尾随空格（CUF），
    /// 直接丢弃会让日志相邻行粘连；把这几类序列还原为换行/空格，其余仍剥离。
    fn apply_csi(&mut self, params: &str, final_byte: char, out: &mut String) {
        if params.starts_with('?')
            || params.starts_with('>')
            || params.starts_with('!')
            || params.starts_with('=')
        {
            return;
        }
        match final_byte {
            'H' | 'f' => {
                let row = Self::csi_arg(params, 0, 1).clamp(1, self.screen_rows);
                let col = Self::csi_arg(params, 1, 1).min(1024);
                self.last_cr = false;
                if row > self.row {
                    let gap = row - self.row;
                    for _ in 0..gap {
                        self.emit_newline(out);
                    }
                    for _ in 1..col {
                        out.push(' ');
                    }
                } else {
                    self.row = row;
                }
            }
            'A' | 'F' => {
                let count = Self::csi_arg(params, 0, 1).min(1024);
                self.last_cr = false;
                self.row = self.row.saturating_sub(count).max(1);
            }
            'B' | 'E' => {
                let count = Self::csi_arg(params, 0, 1).min(1024);
                self.last_cr = false;
                for _ in 0..count {
                    self.emit_newline(out);
                }
            }
            'C' => {
                let count = Self::csi_arg(params, 0, 1).min(1024);
                self.last_cr = false;
                for _ in 0..count {
                    out.push(' ');
                }
            }
            'J' => {
                // 清屏序列（如 CSI 2J / 3J）会把 ConPTY 逻辑光标重置回顶部。
                if matches!(params, "2" | "3") {
                    self.last_cr = false;
                    self.row = 1;
                }
            }
            _ => {}
        }
    }

    fn clean(&mut self, input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        for ch in input.chars() {
            match self.state {
                0 => match ch {
                    '\x1b' => self.state = 1,
                    '\r' => self.last_cr = true,
                    '\n' => {
                        self.last_cr = false;
                        self.emit_newline(&mut out);
                    }
                    '\t' => {
                        if self.last_cr {
                            self.emit_newline(&mut out);
                            self.last_cr = false;
                        }
                        out.push('\t');
                    }
                    c if !c.is_control() => {
                        if self.last_cr {
                            self.emit_newline(&mut out);
                            self.last_cr = false;
                        }
                        out.push(c);
                    }
                    _ => {}
                },
                1 => {
                    self.state = match ch {
                        '[' => {
                            self.csi.clear();
                            2
                        }
                        ']' => 3,
                        '(' | ')' => 4,
                        _ => 0,
                    }
                }
                2 => {
                    if ('@'..='~').contains(&ch) {
                        self.state = 0;
                        let params = std::mem::take(&mut self.csi);
                        self.apply_csi(&params, ch, &mut out);
                    } else if self.csi.len() < 32 {
                        self.csi.push(ch);
                    }
                }
                3 => {
                    if ch == '\x07' {
                        self.state = 0;
                    } else if ch == '\x1b' {
                        self.state = 5;
                    }
                }
                4 => self.state = 0,
                5 => {
                    self.state = if ch == '\\' { 0 } else { 3 };
                }
                _ => self.state = 0,
            }
        }
        out
    }
}

fn utf8_prefix_len(bytes: &[u8]) -> usize {
    match std::str::from_utf8(bytes) {
        Ok(_) => bytes.len(),
        Err(err) => match err.error_len() {
            Some(len) => err.valid_up_to() + len,
            None => err.valid_up_to(),
        },
    }
}

fn escape_input_preview(input: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut chars = 0usize;
    for ch in input.chars() {
        if chars >= max_chars.saturating_sub(1) {
            out.push('…');
            break;
        }
        match ch {
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
        chars += 1;
    }
    out
}

fn has_inline_secret_prefix(text: &str) -> bool {
    const SECRET_PREFIXES: &[&str] = &[
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "glptt-",
        "gldt-",
        "glrt-",
        "glsoat-",
        "ATBB",
        "npm_",
        "pypi-",
        "hf_",
        "dckr_pat_",
        "snyk_",
        "sk-",
        "sk_live_",
        "sk_test_",
        "rk_live_",
        "rk_test_",
        "whsec_",
        "gsk_",
        "AIza",
        "ya29.",
        "xai-",
        "pplx-",
        "r8_",
        "tvly-",
        "cfut_",
        "vcp_",
        "sbp_",
        "sb_secret_",
        "dop_v1_",
        "doo_v1_",
        "dor_v1_",
        "ntn_",
        "lin_api_",
        "figd_",
        "shpat_",
        "shpca_",
        "shppa_",
        "SG.",
        "xkeysib-",
        "LTAI",
        "AKID",
        "AKIA",
        "ASIA",
        "xox",
        "xapp-",
        "hvs.",
        "hvb.",
        "tskey-",
        "FlyV1",
        "age-secret-key-",
        "eyJ",
    ];
    let bytes = text.as_bytes();
    for (idx, _) in text.char_indices() {
        let at_boundary = idx == 0
            || matches!(
                bytes[idx - 1],
                b' ' | b'\t' | b'\r' | b'\n' | b'=' | b':' | b'"' | b'\'' | b','
            );
        if !at_boundary {
            continue;
        }
        let rest = &text[idx..];
        if SECRET_PREFIXES.iter().any(|p| rest.starts_with(p)) {
            return true;
        }
    }
    false
}

fn has_url_credentials(text: &str) -> bool {
    let mut rest = text;
    while let Some(pos) = rest.find("://") {
        let after = &rest[pos + 3..];
        let auth_end = after
            .find(|c: char| c == '/' || c == '?' || c == '#' || c.is_whitespace())
            .unwrap_or(after.len());
        let authority = &after[..auth_end];
        if let Some(at) = authority.rfind('@') {
            let userinfo = &authority[..at];
            if let Some(colon) = userinfo.find(':') {
                if colon + 1 < userinfo.len() {
                    return true;
                }
            }
        }
        rest = after;
    }
    false
}

pub fn looks_sensitive_input(input: &str, output_tail: &str) -> bool {
    let out_lower = output_tail.to_ascii_lowercase();
    const PROMPT_HINTS: &[&str] = &[
        "password",
        "passwd",
        "passphrase",
        "pass phrase",
        "pass code",
        "passphrase for",
        "enter passphrase for key",
        "pem pass phrase",
        "ssh passphrase",
        "gpg passphrase",
        "ssh key",
        "ssh-key",
        "private key",
        "unlock keychain",
        "unlock keyring",
        "keychain password",
        "secret",
        "token",
        "api key",
        "api_key",
        "api-key",
        "x-api-key",
        "apikey",
        "access key",
        "access_key",
        "secret key",
        "secret_key",
        "client secret",
        "client_secret",
        "access token",
        "refresh token",
        "bearer token",
        "auth token",
        "auth_token",
        "auth-token",
        "personal access token",
        "pat:",
        "session token",
        "signing key",
        "encryption key",
        "master key",
        "vault token",
        "license key",
        "service key",
        "bot token",
        "webhook secret",
        "private token",
        "app secret",
        "app_secret",
        "authorization:",
        "enter your key",
        "paste your key",
        "paste key",
        "paste token",
        "enter token",
        "enter secret",
        "enter api key",
        "enter license",
        "credential",
        "enter pin",
        "pin:",
        "verification code",
        "one-time code",
        "one time code",
        "pairing code",
        "recovery code",
        "backup code",
        "totp",
        "2fa",
        "mfa",
        "otp",
        "auth code",
        "sudo password",
        "密码",
        "口令",
        "验证码",
        "令牌",
        "私钥",
        "密钥",
        "秘钥",
        "访问密钥",
        "认证码",
        "动态码",
        "安全码",
        "授权码",
        "二次验证",
        "解锁密码",
        "登录密码",
        "管理密码",
        "通行短语",
        "输入key",
        "粘贴key",
        "粘贴密钥",
        "密碼",
        "金鑰",
        "私鑰",
        "密鑰",
        "驗證碼",
        "權杖",
        "パスワード",
        "暗証番号",
        "トークン",
        "秘密鍵",
        "認証コード",
        "パスフレーズ",
        "アクセスキー",
        "シークレット",
        "二段階認証",
        "비밀번호",
        "토큰",
        "개인 키",
        "인증 코드",
        "패스프레이즈",
        "액세스 키",
        "시크릿",
        "보안 코드",
    ];
    if PROMPT_HINTS.iter().any(|hint| out_lower.contains(hint)) {
        return true;
    }
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    const SENSITIVE_KEYS: &[&str] = &[
        "password",
        "passwd",
        "passphrase",
        "token",
        "secret",
        "api_key",
        "api-key",
        "x-api-key",
        "apikey",
        "access_key",
        "secret_key",
        "auth_token",
        "access_token",
        "refresh_token",
        "bearer_token",
        "id_token",
        "session_token",
        "bot_token",
        "private_token",
        "vault_token",
        "webhook_secret",
        "app_secret",
        "signing_secret",
        "encryption_key",
        "master_key",
        "ssh_key",
        "private-key",
        "db_password",
        "pgpassword",
        "mysql_pwd",
        "redis_password",
        "authorization",
        "bearer ",
        "client_secret",
        "private_key",
    ];
    if SENSITIVE_KEYS.iter().any(|key| lower.contains(key)) {
        return true;
    }
    if (lower.contains("-----begin ")
        && (lower.contains("private key") || lower.contains("pgp private")))
        || lower.contains("putty-user-key-file")
        || lower.contains("age-secret-key-")
    {
        return true;
    }
    if lower.starts_with("bearer ")
        || has_inline_secret_prefix(trimmed)
        || has_url_credentials(trimmed)
    {
        return true;
    }
    let looks_like_path = trimmed.starts_with('/')
        || trimmed.starts_with("./")
        || trimmed.starts_with("../")
        || trimmed.starts_with("~/");
    if !looks_like_path
        && !trimmed.contains(char::is_whitespace)
        && trimmed.len() >= 24
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-' | '.'))
    {
        return true;
    }
    false
}

struct SessionInner {
    task_id: String,
    pid: Option<u32>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    killer: Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>,
    output: Mutex<OutputBuffer>,
    output_notify: tokio::sync::Notify,
    exit_tx: tokio::sync::watch::Sender<PtyExitState>,
    exit_rx: tokio::sync::watch::Receiver<PtyExitState>,
    closed: AtomicBool,
    /// True after the user explicitly takes input control of an agent-owned PTY.
    user_input_takeover: AtomicBool,
    /// Monotonic epoch incremented every time effective input ownership flips.
    owner_epoch: AtomicU64,
    pulse_baseline_ready: AtomicBool,
    agent_input_bytes: AtomicU64,
    user_input_bytes: AtomicU64,
    input_seq: AtomicU64,
    user_report_baseline_seq: AtomicU64,
    user_report_baseline_output_offset: AtomicU64,
    input_events: Mutex<VecDeque<PtyInputEvent>>,
}

pub struct PtySession {
    inner: Arc<SessionInner>,
}

pub struct PtySpawnSpec {
    pub task_id: String,
    pub program: String,
    pub args: Vec<String>,
    pub envs: Vec<(String, String)>,
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
}

impl PtySession {
    pub fn task_id(&self) -> &str {
        &self.inner.task_id
    }

    pub fn pid(&self) -> Option<u32> {
        self.inner.pid
    }

    pub fn exit_state(&self) -> PtyExitState {
        *self.inner.exit_rx.borrow()
    }

    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
            || !matches!(self.exit_state(), PtyExitState::Running)
    }

    pub fn output_end_offset(&self) -> u64 {
        self.inner
            .output
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .end_offset
    }

    pub fn output_since(&self, since: Option<u64>, max_bytes: usize) -> PtyOutputSlice {
        self.inner
            .output
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .slice_since(since, max_bytes)
    }

    pub fn user_input_takeover(&self) -> bool {
        self.inner.user_input_takeover.load(Ordering::SeqCst)
    }

    pub fn owner_epoch(&self) -> u64 {
        self.inner.owner_epoch.load(Ordering::SeqCst)
    }

    pub fn output_range(&self, from: u64, to: u64, max_bytes: usize) -> String {
        self.inner
            .output
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .slice_range(from, to, max_bytes)
    }

    pub fn user_report_baseline(&self) -> (u64, u64) {
        (
            self.inner.user_report_baseline_seq.load(Ordering::SeqCst),
            self.inner
                .user_report_baseline_output_offset
                .load(Ordering::SeqCst),
        )
    }

    pub fn advance_user_report_baseline(&self, input_seq: u64, output_offset: u64) {
        self.inner
            .user_report_baseline_seq
            .store(input_seq, Ordering::SeqCst);
        self.inner
            .user_report_baseline_output_offset
            .store(output_offset, Ordering::SeqCst);
    }

    /// Flip takeover flag and bump `owner_epoch` iff it actually changed.
    /// Returns `(changed, current_epoch)`.
    pub fn set_user_input_takeover(&self, taken: bool) -> (bool, u64) {
        let prev = self.inner.user_input_takeover.swap(taken, Ordering::SeqCst);
        if prev != taken {
            if taken {
                self.advance_user_report_baseline(self.input_seq(), self.output_end_offset());
            }
            let next = self.inner.owner_epoch.fetch_add(1, Ordering::SeqCst) + 1;
            (true, next)
        } else {
            (false, self.owner_epoch())
        }
    }

    pub fn mark_pulse_baseline_ready(&self) {
        self.advance_user_report_baseline(self.input_seq(), self.output_end_offset());
        self.inner
            .pulse_baseline_ready
            .store(true, Ordering::SeqCst);
    }

    pub fn pulse_baseline_ready(&self) -> bool {
        self.inner.pulse_baseline_ready.load(Ordering::SeqCst)
    }

    pub fn input_totals(&self) -> (u64, u64) {
        (
            self.inner.agent_input_bytes.load(Ordering::SeqCst),
            self.inner.user_input_bytes.load(Ordering::SeqCst),
        )
    }

    pub fn input_seq(&self) -> u64 {
        self.inner.input_seq.load(Ordering::SeqCst)
    }

    pub fn input_events_since(&self, seq: u64) -> Vec<PtyInputEvent> {
        self.inner
            .input_events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|event| event.seq > seq)
            .cloned()
            .collect()
    }

    /// Agent-side PTY input; paused while the user holds explicit input takeover.
    pub fn write_stdin_agent(&self, data: &str) -> Result<(), String> {
        if self.user_input_takeover() {
            return Err(
                "write_stdin: user has taken over input for this PTY; agent input is paused"
                    .to_string(),
            );
        }
        self.write_stdin_with_source(data, PtyInputSource::Agent)
    }

    /// User-side PTY input from WebUI/TUI/client surfaces.
    pub fn write_stdin_user(&self, data: &str) -> Result<(), String> {
        self.write_stdin_with_source(data, PtyInputSource::User)
    }

    pub fn write_stdin(&self, data: &str) -> Result<(), String> {
        self.write_stdin_with_source(data, PtyInputSource::Agent)
    }

    fn write_stdin_with_source(&self, data: &str, source: PtyInputSource) -> Result<(), String> {
        if data.is_empty() {
            return Err("write_stdin: `data` must not be empty".to_string());
        }
        if !matches!(self.exit_state(), PtyExitState::Running) {
            return Err("write_stdin: PTY process has already exited".to_string());
        }
        let formatted = data.replace("\r\n", "\r").replace('\n', "\r");
        let context_tail = self
            .inner
            .output
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tail(SENSITIVE_OUTPUT_TAIL_BYTES);
        let sensitive = looks_sensitive_input(&formatted, &context_tail);
        let output_offset_before = self.output_end_offset();
        let mut writer = self.inner.writer.lock().unwrap_or_else(|e| e.into_inner());
        let Some(writer) = writer.as_mut() else {
            return Err("write_stdin: PTY writer is closed".to_string());
        };
        writer
            .write_all(formatted.as_bytes())
            .and_then(|_| writer.flush())
            .map_err(|e| format!("write_stdin: write failed: {e}"))?;
        let bytes = formatted.len() as u64;
        match source {
            PtyInputSource::Agent => {
                self.inner
                    .agent_input_bytes
                    .fetch_add(bytes, Ordering::SeqCst);
            }
            PtyInputSource::User => {
                self.inner
                    .user_input_bytes
                    .fetch_add(bytes, Ordering::SeqCst);
            }
        }
        let seq = self.inner.input_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let preview = if sensitive {
            None
        } else {
            Some(escape_input_preview(&formatted, INPUT_PREVIEW_MAX_CHARS))
        };
        let mut events = self
            .inner
            .input_events
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        events.push_back(PtyInputEvent {
            seq,
            source,
            bytes,
            preview,
            output_offset_before,
        });
        while events.len() > INPUT_EVENTS_MAX {
            events.pop_front();
        }
        Ok(())
    }

    /// Wait until output grows beyond `from_end` or the process exits (bounded).
    pub async fn wait_for_update(&self, from_end: u64, timeout_ms: u64) -> bool {
        if timeout_ms == 0 {
            return self.output_end_offset() > from_end
                || !matches!(self.exit_state(), PtyExitState::Running);
        }
        let _ = tokio::time::timeout(Duration::from_millis(timeout_ms), async {
            loop {
                let notified = self.inner.output_notify.notified();
                if self.output_end_offset() > from_end
                    || !matches!(self.exit_state(), PtyExitState::Running)
                {
                    break;
                }
                notified.await;
            }
        })
        .await;
        self.output_end_offset() > from_end || !matches!(self.exit_state(), PtyExitState::Running)
    }

    pub async fn wait_for_exit(&self, timeout_ms: u64) -> PtyExitState {
        if !matches!(self.exit_state(), PtyExitState::Running) || timeout_ms == 0 {
            return self.exit_state();
        }
        let _ = tokio::time::timeout(Duration::from_millis(timeout_ms), async {
            loop {
                let notified = self.inner.output_notify.notified();
                if !matches!(self.exit_state(), PtyExitState::Running) {
                    break;
                }
                notified.await;
            }
        })
        .await;
        self.exit_state()
    }

    pub fn kill(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        if let Some(killer) = self
            .inner
            .killer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            let _ = killer.kill();
        }
        if let Some(pid) = self.inner.pid {
            kill_pty_process_tree(pid);
        }
        self.inner
            .writer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        self.inner
            .master
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
}

fn kill_pty_process_tree(pid: u32) {
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("taskkill");
        cmd.args(["/F", "/T", "/PID", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        crate::process_utils::suppress_console_window_sync(&mut cmd);
        let _ = cmd.status();
    }
    #[cfg(unix)]
    {
        extern "C" {
            fn killpg(pgid: i32, sig: i32) -> i32;
            fn kill(pid: i32, sig: i32) -> i32;
        }
        unsafe {
            if killpg(pid as i32, 9) != 0 {
                let _ = kill(pid as i32, 9);
            }
        }
    }
}

fn sessions() -> &'static Mutex<HashMap<String, Arc<PtySession>>> {
    static SESSIONS: OnceLock<Mutex<HashMap<String, Arc<PtySession>>>> = OnceLock::new();
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn lookup(task_id: &str) -> Option<Arc<PtySession>> {
    sessions()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(task_id)
        .cloned()
}

pub fn remove(task_id: &str) {
    sessions()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(task_id);
}

pub fn kill_task(task_id: &str) -> bool {
    if let Some(session) = lookup(task_id) {
        session.kill();
        true
    } else {
        false
    }
}

pub fn builder_from_tokio_command(
    cmd: &tokio::process::Command,
    fallback_cwd: &Path,
) -> CommandBuilder {
    let std_cmd = cmd.as_std();
    let mut builder = CommandBuilder::new(std_cmd.get_program());
    for arg in std_cmd.get_args() {
        builder.arg(arg);
    }
    if let Some(cwd) = std_cmd.get_current_dir() {
        builder.cwd(cwd);
    } else {
        builder.cwd(fallback_cwd);
    }
    for (key, value) in std_cmd.get_envs() {
        if let Some(value) = value {
            builder.env(key, value);
        } else {
            builder.env_remove(key);
        }
    }
    builder.env("TERM", "xterm-256color");
    builder.env("COLORTERM", "truecolor");
    builder
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols: cols.clamp(2, 500),
        rows: rows.clamp(1, 200),
        pixel_width: 0,
        pixel_height: 0,
    }
}

pub fn spawn_pty(spec: PtySpawnSpec) -> Result<Arc<PtySession>, String> {
    let mut cmd = CommandBuilder::new(&spec.program);
    for arg in &spec.args {
        cmd.arg(arg);
    }
    if !spec.cwd.as_os_str().is_empty() {
        cmd.cwd(&spec.cwd);
    }
    for (key, value) in &spec.envs {
        cmd.env(key, value);
    }
    spawn_pty_builder(spec.task_id, cmd, &spec.cwd, spec.cols, spec.rows)
}

pub fn spawn_pty_builder(
    task_id: String,
    mut cmd: CommandBuilder,
    cwd: &Path,
    cols: u16,
    rows: u16,
) -> Result<Arc<PtySession>, String> {
    if !cwd.as_os_str().is_empty() {
        cmd.cwd(cwd);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(pty_size(
            if cols == 0 { 120 } else { cols },
            if rows == 0 { 30 } else { rows },
        ))
        .map_err(|e| format!("pty open failed: {e}"))?;

    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| format!("pty reader failed: {e}"))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|e| format!("pty writer failed: {e}"))?;
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("pty spawn failed: {e}"))?;
    let master = pair.master;
    let pid = child.process_id();
    let killer = child.clone_killer();
    let (exit_tx, exit_rx) = tokio::sync::watch::channel(PtyExitState::Running);
    let inner = Arc::new(SessionInner {
        task_id: task_id.clone(),
        pid,
        writer: Mutex::new(Some(writer)),
        master: Mutex::new(Some(master)),
        killer: Mutex::new(Some(killer)),
        output: Mutex::new(OutputBuffer::default()),
        output_notify: tokio::sync::Notify::new(),
        exit_tx,
        exit_rx,
        closed: AtomicBool::new(false),
        user_input_takeover: AtomicBool::new(false),
        owner_epoch: AtomicU64::new(0),
        pulse_baseline_ready: AtomicBool::new(false),
        agent_input_bytes: AtomicU64::new(0),
        user_input_bytes: AtomicU64::new(0),
        input_seq: AtomicU64::new(0),
        user_report_baseline_seq: AtomicU64::new(0),
        user_report_baseline_output_offset: AtomicU64::new(0),
        input_events: Mutex::new(VecDeque::new()),
    });
    let session = Arc::new(PtySession {
        inner: Arc::clone(&inner),
    });

    // Reader thread: decode UTF-8 chunks, strip ANSI, append to ring buffer.
    let reader_inner = Arc::clone(&inner);
    let _ = std::thread::Builder::new()
        .name(format!("jeik-pty-{}", task_id))
        .spawn(move || {
            let mut reader = reader;
            let mut buf = [0u8; 8192];
            let mut pending: Vec<u8> = Vec::new();
            let mut cleaner = AnsiCleaner::with_rows(rows);
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        pending.extend_from_slice(&buf[..n]);
                        let split = utf8_prefix_len(&pending);
                        if split == 0 {
                            continue;
                        }
                        let text = String::from_utf8_lossy(&pending[..split]).into_owned();
                        pending.drain(..split);
                        // ConPTY asks for cursor position; answer directly on the PTY.
                        #[cfg(windows)]
                        if text.contains("\x1b[6n") || text.contains("\x1b[?6n") {
                            if let Some(w) = reader_inner
                                .writer
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .as_mut()
                            {
                                let _ = w.write_all(b"\x1b[1;1R");
                                let _ = w.flush();
                            }
                        }
                        let text = text.replace("\x1b[6n", "").replace("\x1b[?6n", "");
                        let cleaned = cleaner.clean(&text);
                        if !cleaned.is_empty() {
                            reader_inner
                                .output
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(&cleaned);
                            reader_inner.output_notify.notify_waiters();
                        }
                    }
                }
            }
            reader_inner.closed.store(true, Ordering::SeqCst);
            reader_inner.output_notify.notify_waiters();
        });

    // Waiter thread: publish exit state when the child terminates.
    let waiter_inner = Arc::clone(&inner);
    let _ = std::thread::Builder::new()
        .name(format!("jeik-pty-wait-{}", task_id))
        .spawn(move || {
            let code = match child.wait() {
                Ok(status) => Some(status.exit_code() as i32),
                Err(_) => None,
            };
            waiter_inner.closed.store(true, Ordering::SeqCst);
            let _ = waiter_inner.exit_tx.send(PtyExitState::Exited { code });
            waiter_inner.output_notify.notify_waiters();
        });

    sessions()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(task_id, Arc::clone(&session));
    Ok(session)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn echo_spec(task_id: &str) -> PtySpawnSpec {
        #[cfg(windows)]
        let (program, args) = (
            "cmd.exe".to_string(),
            vec![
                "/D".to_string(),
                "/C".to_string(),
                "echo hello-pty".to_string(),
            ],
        );
        #[cfg(not(windows))]
        let (program, args) = (
            "sh".to_string(),
            vec!["-c".to_string(), "printf hello-pty".to_string()],
        );
        PtySpawnSpec {
            task_id: task_id.to_string(),
            program,
            args,
            envs: Vec::new(),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            cols: 80,
            rows: 24,
        }
    }

    async fn wait_for_pty_output(
        session: &PtySession,
        needle: &str,
        timeout_ms: u64,
    ) -> PtyOutputSlice {
        let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let slice = session.output_since(None, 65536);
            if slice.data.contains(needle) || std::time::Instant::now() >= deadline {
                return slice;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    #[tokio::test]
    async fn pty_output_cursor_and_exit_are_observable() {
        let id = format!("pty_test_{}", uuid::Uuid::new_v4().simple());
        let session = spawn_pty(echo_spec(&id)).expect("spawn pty");
        let state = session.wait_for_exit(5000).await;
        assert!(matches!(state, PtyExitState::Exited { .. }), "{state:?}");
        let out = wait_for_pty_output(&session, "hello-pty", 2000).await;
        assert!(out.data.contains("hello-pty"), "output={:?}", out.data);
        let again = session.output_since(Some(out.cursor), 8192);
        assert!(again.data.is_empty());
        // Output remains queryable after exit until retention cleanup removes it.
        assert!(lookup(&id).is_some());
        remove(&id);
        assert!(lookup(&id).is_none());
    }

    #[tokio::test]
    async fn pty_write_stdin_roundtrips_interactive_input() {
        let id = format!("pty_io_{}", uuid::Uuid::new_v4().simple());
        #[cfg(windows)]
        let spec = PtySpawnSpec {
            task_id: id.clone(),
            program: "cmd.exe".to_string(),
            args: vec!["/Q".to_string()],
            envs: Vec::new(),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            cols: 80,
            rows: 24,
        };
        #[cfg(not(windows))]
        let spec = PtySpawnSpec {
            task_id: id.clone(),
            program: "sh".to_string(),
            args: Vec::new(),
            envs: Vec::new(),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            cols: 80,
            rows: 24,
        };
        let session = spawn_pty(spec).expect("spawn pty");
        tokio::time::sleep(Duration::from_millis(150)).await;
        session
            .write_stdin_agent("echo pty-input-ok\nexit\n")
            .expect("write stdin");
        let state = session.wait_for_exit(5000).await;
        assert!(matches!(state, PtyExitState::Exited { .. }), "{state:?}");
        let out = wait_for_pty_output(&session, "pty-input-ok", 2000).await;
        assert!(out.data.contains("pty-input-ok"), "output={:?}", out.data);
        let (agent_input, user_input) = session.input_totals();
        assert!(agent_input > 0);
        assert_eq!(user_input, 0);
        assert!(session
            .input_events_since(0)
            .iter()
            .all(|event| event.source == PtyInputSource::Agent));
        remove(&id);
    }

    #[test]
    fn output_buffer_marks_reset_after_ring_trim_and_respects_max_bytes() {
        let mut buffer = OutputBuffer::default();
        let chunk = "x".repeat(OUTPUT_MAX_BYTES + 1024);
        buffer.push(&chunk);
        // Cursor 0 is now behind the retained window -> reset=true.
        let stale = buffer.slice_since(Some(0), 16);
        assert!(stale.reset);
        assert_eq!(stale.data.len(), 16);
        let fresh = buffer.slice_since(Some(stale.cursor), 1000);
        assert!(!fresh.reset);
        assert_eq!(fresh.data.len(), 1000);
    }

    #[tokio::test]
    async fn ansi_cleaner_strips_csi_and_handles_osc() {
        let mut c = AnsiCleaner::default();
        let cleaned = c.clean("\x1b[31mred\x1b[0m \x1b]0;title\x07ok");
        assert_eq!(cleaned, "red ok");
    }

    #[tokio::test]
    async fn ansi_cleaner_restores_conpty_blank_lines_and_trailing_spaces() {
        let mut c = AnsiCleaner::default();
        let cleaned = c.clean("\x1b[?25lline1\x1b[?25l\x1b[3;1Hline2\r\nprompt >\x1b[1C\x1b[?25h");
        assert_eq!(cleaned, "line1\n\nline2\nprompt > ");
    }

    #[tokio::test]
    async fn ansi_cleaner_translates_cursor_down_and_split_csi() {
        let mut c = AnsiCleaner::default();
        assert_eq!(c.clean("A\x1b[2B"), "A\n\n");
        assert_eq!(c.clean("B"), "B");
        assert_eq!(c.clean("\x1b[2"), "");
        assert_eq!(c.clean("E\x1b[5;1HC"), "\n\nC");
    }

    #[test]
    fn ansi_cleaner_clamps_row_after_scroll_and_resets_on_clear_screen() {
        let mut c = AnsiCleaner::with_rows(24);
        let scrolled = c.clean(&"x\n".repeat(30));
        assert_eq!(scrolled.matches('\n').count(), 30);
        // 超过一屏后，回到第 22 行再跳到第 24 行仍需还原 2 个换行。
        assert_eq!(c.clean("\x1b[22;1Htop\x1b[24;1Hbot"), "top\n\nbot");
        // 清屏后光标行回到 1，再跳到第 3 行应补 2 个换行。
        assert_eq!(c.clean("\x1b[2J\x1b[3;1Hfresh"), "\n\nfresh");
    }

    #[test]
    fn ansi_cleaner_clears_last_cr_on_cursor_position() {
        let mut c = AnsiCleaner::default();
        assert_eq!(c.clean("a\r\x1b[3;1Hb"), "a\n\nb");
    }

    #[test]
    fn input_preview_escapes_enter_and_redacts_secrets() {
        assert_eq!(escape_input_preview("y\r", 200), "y\\r");
        assert!(!looks_sensitive_input("y\r", "Continue? [y/N]"));
        assert!(!looks_sensitive_input("print(\"hi\")\r", ">>> "));
        assert!(looks_sensitive_input("hunter2\r", "Password: "));
        assert!(looks_sensitive_input("hunter2\r", "Password: \r\n"));
        assert!(looks_sensitive_input(
            "ghp_1234567890abcdefghijklmnopqrstuvwxyz",
            ""
        ));
        assert!(looks_sensitive_input("export TOKEN=abc123", ""));
        assert!(looks_sensitive_input("sk-1234567890abcdefghijklmnop", ""));
        assert!(looks_sensitive_input("y\r", "Enter verification code:"));
        assert!(looks_sensitive_input(
            "abc",
            "Enter passphrase for key '/c/Users/admin/.ssh/id_ed25519':"
        ));
        assert!(looks_sensitive_input("abc", "Enter PEM pass phrase:"));
        assert!(looks_sensitive_input("abc", "请输入你的中转站密钥："));
        assert!(looks_sensitive_input("export GW=sk-or-v1-1234567890", "$ "));
        assert!(looks_sensitive_input("AIzaSyFakeKeyExample123", "$ "));
        assert!(looks_sensitive_input("glpat-1234567890", "$ "));
        assert!(looks_sensitive_input("LTAI5t1234567890", "$ "));
        assert!(looks_sensitive_input(
            "postgres://admin:hunter2@127.0.0.1:5432/app",
            "$ "
        ));
        assert!(looks_sensitive_input(
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            "$ "
        ));
        assert!(!looks_sensitive_input("yes\r", "Proceed? [y/N]"));
        assert!(!looks_sensitive_input(
            "/home/user/.ssh/id_ed25519",
            "Enter file in which to save the key:"
        ));
        assert!(!looks_sensitive_input(
            "yes",
            "Are you sure you want to continue connecting (yes/no/[fingerprint])?"
        ));
        assert!(!looks_sensitive_input("git@github.com:org/repo.git", "$ "));
        assert!(!looks_sensitive_input("fc-list", "$ "));
    }

    #[test]
    fn output_buffer_slice_range_respects_offsets() {
        let mut buf = OutputBuffer::default();
        buf.push("intro\n");
        let off1 = buf.end_offset;
        buf.push("= 2\n>>> ");
        let off2 = buf.end_offset;
        buf.push("= 4\n>>> ");
        let off3 = buf.end_offset;
        assert_eq!(buf.slice_range(off1, off2, 1024), "= 2\n>>> ");
        assert_eq!(buf.slice_range(off2, off3, 1024), "= 4\n>>> ");
        assert_eq!(buf.slice_range(off2, off2, 1024), "");
    }
}
