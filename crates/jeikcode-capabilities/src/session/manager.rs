//! `SessionManager` — the two-tier on-disk session store + its fast-listing metadata.
//!
//! Pure storage: no kernel coupling beyond serializing the kernel's `SessionSnapshot`.
//! The hooks (snapshot / transcript) and the recall tool call into this; the manager
//! itself does only file IO, so it is fully unit-testable with a temp root.

#[cfg(test)]
use std::collections::VecDeque;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(test)]
use std::sync::Barrier;
use std::sync::{Arc, Mutex, OnceLock};

use jeikcode_kernel::message::{Conversation, Message, Role, SessionSnapshot, SNAPSHOT_VERSION};
use serde::{de::IgnoredAny, Deserialize, Serialize};

use super::presentation::{
    DisplayAnchor, PresentationEntry, PresentationFile, PresentationRole, MAX_PRESENTATION_BYTES,
};
#[cfg(feature = "provider")]
use super::request_params::{SessionRequestOverride, SESSION_REQUEST_VERSION};

/// Fast-listing metadata for ONE session — read to populate a `/resume` picker WITHOUT
/// parsing the (large) snapshot / transcript files. Persisted as `<id>.meta`.
pub const META_VERSION: u32 = 1;

// These are persistence safety ceilings, not product quotas. They are deliberately
// above normal context-window payloads, but finite so a corrupted/untrusted session file
// cannot force an unbounded allocation before serde gets a chance to reject it.
pub const MAX_SESSION_ID_BYTES: usize = 128;
pub const MAX_META_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;
const MAX_REWIND_TRANSACTION_BYTES: usize = MAX_SNAPSHOT_BYTES + MAX_META_BYTES;
const MAX_TELEMETRY_BYTES: usize = 256 * 1024;
const INFLIGHT_SNAPSHOT_VERSION: u32 = 1;
#[cfg(feature = "codeintel")]
const INFLIGHT_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(15);
#[cfg(feature = "codeintel")]
const INFLIGHT_CACHE_MAX_ENTRIES: usize = 1024;
#[cfg(feature = "codeintel")]
const INFLIGHT_SNAPSHOT_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(10);
#[cfg(feature = "codeintel")]
const INFLIGHT_SNAPSHOT_CACHE_MAX_ENTRIES: usize = 2;
#[cfg(feature = "codeintel")]
const INFLIGHT_SNAPSHOT_CACHE_MAX_BYTES: usize = 8 * 1024 * 1024;

#[cfg(feature = "codeintel")]
struct CachedInflightSnapshot {
    stamp: (u64, u64),
    checkpoint: InflightSnapshot,
    cached_at: std::time::Instant,
}

#[cfg(feature = "codeintel")]
fn inflight_cache_epoch() -> &'static AtomicU64 {
    static EPOCH: OnceLock<AtomicU64> = OnceLock::new();
    EPOCH.get_or_init(|| AtomicU64::new(0))
}

#[cfg(feature = "codeintel")]
fn inflight_validity_cache(
) -> &'static Mutex<HashMap<(PathBuf, String), (bool, std::time::Instant)>> {
    static CACHE: OnceLock<Mutex<HashMap<(PathBuf, String), (bool, std::time::Instant)>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(feature = "codeintel")]
fn inflight_snapshot_cache() -> &'static Mutex<HashMap<(PathBuf, String), CachedInflightSnapshot>> {
    static CACHE: OnceLock<Mutex<HashMap<(PathBuf, String), CachedInflightSnapshot>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(feature = "codeintel")]
pub(crate) fn invalidate_inflight_cache_for_session(session_id: &str) {
    inflight_cache_epoch().fetch_add(1, Ordering::Release);
    let mut cache = inflight_validity_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.retain(|(_, sid), _| sid != session_id);
    drop(cache);
    let mut snap_cache = inflight_snapshot_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = std::time::Instant::now();
    snap_cache.retain(|(_, sid), v| {
        sid != session_id && now.duration_since(v.cached_at) < INFLIGHT_SNAPSHOT_CACHE_TTL
    });
}

#[cfg(feature = "codeintel")]
fn set_inflight_cache_entry(root: &Path, session_id: &str, valid: bool) {
    inflight_cache_epoch().fetch_add(1, Ordering::Release);
    let mut cache = inflight_validity_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if cache.len() >= INFLIGHT_CACHE_MAX_ENTRIES {
        cache.clear();
    }
    cache.insert(
        (root.to_path_buf(), session_id.to_string()),
        (valid, std::time::Instant::now()),
    );
    drop(cache);
    let mut snap_cache = inflight_snapshot_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = std::time::Instant::now();
    snap_cache.retain(|(r, sid), v| {
        !(r == root && sid == session_id)
            && now.duration_since(v.cached_at) < INFLIGHT_SNAPSHOT_CACHE_TTL
    });
}

#[cfg(feature = "codeintel")]
fn invalidate_inflight_cache_entry(root: &Path, session_id: &str) {
    inflight_cache_epoch().fetch_add(1, Ordering::Release);
    let mut cache = inflight_validity_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.remove(&(root.to_path_buf(), session_id.to_string()));
    drop(cache);
    let mut snap_cache = inflight_snapshot_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = std::time::Instant::now();
    snap_cache.retain(|(r, sid), v| {
        !(r == root && sid == session_id)
            && now.duration_since(v.cached_at) < INFLIGHT_SNAPSHOT_CACHE_TTL
    });
}
pub const MAX_LEGACY_SESSION_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_JSONL_LINE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_JSONL_BYTES: usize = 512 * 1024 * 1024;
pub const MAX_JSONL_LINES: usize = 1_000_000;
pub const MAX_SNAPSHOT_MESSAGES: usize = 100_000;
pub const MAX_META_TURN_STATS: usize = 100_000;
pub const MAX_STORED_STRING_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_IMAGE_BASE64_BYTES: usize = 32 * 1024 * 1024;

pub type SessionResult<T> = Result<T, SessionStoreError>;

#[derive(Debug)]
pub enum SessionStoreError {
    InvalidId {
        id: String,
        reason: &'static str,
    },
    NotFound {
        path: PathBuf,
    },
    SessionInUse {
        id: String,
        path: PathBuf,
    },
    AmbiguousId {
        query: String,
        matches: Vec<CatalogLocation>,
    },
    LeaseMismatch {
        id: String,
        expected: PathBuf,
        actual: PathBuf,
    },
    OwnershipConflict {
        id: String,
        owner: StorageOwner,
        operation: &'static str,
    },
    TooLarge {
        kind: &'static str,
        limit: usize,
        actual: usize,
    },
    FutureSchema {
        kind: &'static str,
        found: u32,
        supported: u32,
    },
    Corrupt {
        kind: &'static str,
        message: String,
    },
    UnsafeFile {
        path: PathBuf,
        reason: &'static str,
    },
    Io {
        path: PathBuf,
        source: io::Error,
    },
    UncertainCommit {
        id: String,
        commit_error: String,
        rollback_errors: Vec<String>,
    },
}

impl SessionStoreError {
    pub fn is_uncertain_commit(&self) -> bool {
        matches!(self, Self::UncertainCommit { .. })
    }

    pub fn kind(&self) -> io::ErrorKind {
        match self {
            Self::InvalidId { .. } => io::ErrorKind::InvalidInput,
            Self::NotFound { .. } => io::ErrorKind::NotFound,
            Self::SessionInUse { .. } => io::ErrorKind::WouldBlock,
            Self::AmbiguousId { .. } | Self::LeaseMismatch { .. } => io::ErrorKind::InvalidInput,
            Self::OwnershipConflict { .. } => io::ErrorKind::PermissionDenied,
            Self::TooLarge { .. }
            | Self::FutureSchema { .. }
            | Self::Corrupt { .. }
            | Self::UnsafeFile { .. } => io::ErrorKind::InvalidData,
            Self::Io { source, .. } => source.kind(),
            Self::UncertainCommit { .. } => io::ErrorKind::Other,
        }
    }
}

impl fmt::Display for SessionStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId { id, reason } => write!(f, "invalid session id {id:?}: {reason}"),
            Self::NotFound { path } => write!(f, "session file not found: {}", path.display()),
            Self::SessionInUse { id, .. } => {
                write!(f, "session {id:?} is already in use by another runtime")
            }
            Self::AmbiguousId { query, matches } => write!(
                f,
                "session query {query:?} is ambiguous across {} locations",
                matches.len()
            ),
            Self::LeaseMismatch {
                id,
                expected,
                actual,
            } => write!(
                f,
                "session lease for {id:?} belongs to {}, expected {}",
                actual.display(),
                expected.display()
            ),
            Self::OwnershipConflict {
                id,
                owner,
                operation,
            } => write!(
                f,
                "session {id:?} is owned by {owner:?}; {operation} is not allowed"
            ),
            Self::TooLarge {
                kind,
                limit,
                actual,
            } => {
                write!(f, "{kind} exceeds {limit} bytes/items (actual {actual})")
            }
            Self::FutureSchema {
                kind,
                found,
                supported,
            } => {
                write!(f, "{kind} schema v{found} > supported v{supported}")
            }
            Self::Corrupt { kind, message } => write!(f, "corrupt {kind}: {message}"),
            Self::UnsafeFile { path, reason } => {
                write!(f, "unsafe session file {}: {reason}", path.display())
            }
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::UncertainCommit {
                id,
                commit_error,
                rollback_errors,
            } => write!(
                f,
                "session {id:?} commit failed ({commit_error}) and rollback was incomplete: {}",
                rollback_errors.join("; ")
            ),
        }
    }
}

impl std::error::Error for SessionStoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<SessionStoreError> for io::Error {
    fn from(error: SessionStoreError) -> Self {
        io::Error::new(error.kind(), error)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogLocation {
    pub id: String,
    pub project_bucket: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CatalogPresence {
    LegacyOnly,
    NativeOnly,
    Both,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    /// Root identity for an automatic busy-continue fork.
    pub fork_root_id: Option<String>,
    pub project_bucket: String,
    pub working_dir: PathBuf,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub message_count: usize,
    pub turn_count: usize,
    /// Session-scoped model / approval / effort, copied from the native meta so
    /// the list endpoint does not re-open every `<id>.meta` file per row.
    pub preferred_model: Option<String>,
    pub approval_mode: Option<String>,
    pub reasoning_effort: Option<String>,
    pub thinking_budget: Option<u32>,
    #[serde(default)]
    pub origin: SessionOrigin,
    pub presence: CatalogPresence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CatalogDiagnosticKind {
    Io,
    InvalidId,
    UnsafeFile,
    TooLarge,
    FutureSchema,
    Corrupt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogDiagnostic {
    pub project_bucket: Option<String>,
    pub path: PathBuf,
    pub kind: CatalogDiagnosticKind,
    pub message: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct CatalogScan {
    pub entries: Vec<CatalogEntry>,
    pub diagnostics: Vec<CatalogDiagnostic>,
}

impl CatalogScan {
    pub fn latest(&self) -> Option<&CatalogEntry> {
        self.entries.first()
    }

    pub fn search_name(&self, query: &str) -> Vec<&CatalogEntry> {
        let query = query.to_lowercase();
        self.entries
            .iter()
            .filter(|entry| entry.name.to_lowercase().contains(&query))
            .collect()
    }

    /// Resolve an exact id first, then a safe prefix. Directory order and timestamps
    /// never break ties: every multi-location match is explicitly ambiguous.
    pub fn find(&self, query: &str) -> SessionResult<Option<CatalogEntry>> {
        validate_session_query(query)?;
        let exact: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| entry.id == query)
            .collect();
        if !exact.is_empty() {
            return unique_catalog_match(query, exact);
        }
        unique_catalog_match(
            query,
            self.entries
                .iter()
                .filter(|entry| entry.id.starts_with(query))
                .collect(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageOwner {
    Unconfirmed,
    Legacy,
    Native,
}

impl Default for StorageOwner {
    fn default() -> Self {
        Self::Unconfirmed
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportKind {
    Full,
    MetadataOnly,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportInfo {
    pub legacy_schema: String,
    pub source_sha256: String,
    pub importer_version: u32,
    pub kind: ImportKind,
}

/// Durable lineage for an automatic fork created because `--continue` found
/// its source session leased by another runtime.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ForkInfo {
    pub root_id: String,
    pub parent_id: String,
    pub forked_at_ms: i64,
    pub base_message_count: u32,
    pub base_turn_count: u32,
    /// 用户主动分叉创建的独立会话分支，绝不在侧栏/项目列表中按血缘折叠或当作空闲自动分叉回收。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub independent: bool,
}

/// Child branch/fork descriptor in a conversation lineage tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionForkChild {
    pub session_id: String,
    pub name: String,
    pub forked_at_ms: i64,
    pub turn_count: u32,
    pub message_count: u32,
    pub updated_at: i64,
}

/// Complete conversation lineage graph for a given session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionLineage {
    pub session_id: String,
    pub root_id: String,
    pub parent_id: Option<String>,
    pub fork_info: Option<ForkInfo>,
    pub children: Vec<SessionForkChild>,
    pub lineage_size: usize,
}

/// How a session was created. Stored in [`SessionMeta`] so that automated
/// scheduled-task sessions can be excluded from user-facing history pickers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionOrigin {
    /// Started by the user (TUI, webui, CLI). The default for all legacy
    /// sessions that predate this field (`#[serde(default)]`).
    #[default]
    Manual,
    /// Started by the scheduled-tasks runner. Hidden from normal `/resume`
    /// and sidebar pickers; visible in a dedicated scheduled-tasks view.
    Scheduled,
    /// Started (or continued) by the OpenAI / Anthropic / Responses HTTP API.
    /// WebUI observes these in Auto; the API turn itself never opens modals.
    Protocol,
    /// `task` 工具派生的隔离子 Agent 会话；默认从用户会话历史侧栏与 `/resume` 列表隐藏，通过父会话级联评测联查。
    Subagent,
}

/// Persisted pending interactive permission checkpoint.
/// Saved when a turn is waiting for user approval so it survives refresh or process restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingPermission {
    pub session_id: String,
    pub call_id: String,
    pub tool_name: String,
    pub reason: String,
    pub arguments: serde_json::Value,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionMeta {
    /// `.meta` SCHEMA VERSION — the forward-compat seam (`.snapshot` has
    /// `SNAPSHOT_VERSION`; this file format was missing one). New files write 1; a
    /// pre-version file reads as 0 (`serde(default)`). Evolution rule: additive
    /// fields stay at the same `v` (with their own `serde(default)`); a breaking
    /// change bumps it and the reader branches.
    #[serde(default)]
    pub v: u32,
    pub id: String,
    /// Display title — auto by default, set by a user `/rename` (then `user_renamed`).
    pub name: String,
    #[serde(default)]
    pub user_renamed: bool,
    /// True once the AI session namer has assigned `name`. Kept separate from
    /// `user_renamed` so a resumed session does not run the one-shot namer again.
    #[serde(default)]
    pub ai_named: bool,
    /// Stable protocol session key (OpenAI/Anthropic `user`). The display
    /// `name` may be renamed by the user; this key must never change, so a
    /// compat request can still resume the same session by name-key lookup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_key: Option<String>,
    /// Durable storage authority. Missing on pre-S2 metadata, which must be
    /// resolved under the session lease instead of guessed by readers.
    #[serde(default)]
    pub owner: StorageOwner,
    /// Provenance of a committed legacy cutover. Fresh native sessions leave it
    /// empty; it is deliberately independent from `owner`.
    #[serde(default)]
    pub import_info: Option<ImportInfo>,
    /// Automatic busy-continue fork provenance. This is deliberately separate
    /// from `import_info`, which only describes legacy-format cutover.
    #[serde(default)]
    pub fork_info: Option<ForkInfo>,
    pub working_dir: String,
    /// epoch MILLISECONDS, UTC.
    pub created_at: i64,
    /// 侧栏“最近活跃”时间（epoch MILLISECONDS, UTC）。
    ///
    /// 语义 = 最后一次用户可感知的会话活动，是 `/sessions` 排序与 WebUI 侧栏
    /// 相对时间的唯一来源。合法写点只有三处：会话创建、`user_prompt_submit`
    /// （非 steer 提问）、`turn_complete`（`StopReason::Cancelled` 除外）。
    /// AI 自动命名、流式输出、工具调用与 display 账本都不得写它。
    pub updated_at: i64,
    #[serde(default)]
    pub turn_count: u32,
    #[serde(default)]
    pub message_count: u32,
    /// Per-turn stats so a resume can re-render the `✓ … tokens` dividers without
    /// replaying the model. (Kernel A4 could fold these into `SessionSnapshot`; until
    /// then they live here, where wall-clock `duration_ms` belongs anyway.)
    #[serde(default)]
    pub turn_stats: Vec<TurnStat>,
    /// Provider usage without a live turn position: calls outside the primary
    /// loop (subagents, review, LLM compaction) plus usage archived when
    /// undo/compaction removes the corresponding turn divider.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detached_model_usage: Vec<ModelUsageStat>,
    /// Legacy usage moved out of turn stats when undo/compaction removes the
    /// corresponding presentation turn. It remains billable but cannot be
    /// attributed to a provider/model written by older metadata.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub detached_unattributed_tokens: u64,
    /// 最近一次成功压缩后的上下文占用（估算 prompt tokens）。
    ///
    /// 压缩保留最近窗口 + 摘要，但快照里最后一条助手消息的 usage 仍然是压缩前
    /// 的数值；冷启动、刷新、异地端必须先看到压缩后的值，直到下一次真实 usage
    /// 写入。新回合的 turn stat 或 undo 会清空它。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacted_context_tokens: Option<u64>,
    /// How this session was created. Defaults to [`SessionOrigin::Manual`] so
    /// that sessions written before this field existed deserialize correctly.
    #[serde(default)]
    pub origin: SessionOrigin,
    /// Model/selection id last chosen for this session. Independent of the
    /// process-wide `config.toml` default so concurrent sessions can keep
    /// different models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_model: Option<String>,
    /// Reasoning effort last chosen for this session ("off" / "low" / ... / "max").
    /// Overrides the provider-wide `config.toml` value for this session only, so
    /// changing the intensity in one session never rewrites a sibling's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    /// Custom thinking budget paired with [`Self::reasoning_effort`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget: Option<u32>,
    /// Mode last chosen for this session (e.g. "build", "accept_edits", "bypass", "plan").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_mode: Option<String>,
    /// 若本会话为 `task` 子 agent 会话，记录其父会话 ID（主对话溯源与级联评测用）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    /// 若本会话为 `task` 子 agent 会话，记录触发它的父工具调用 `call_id`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_call_id: Option<String>,
    /// 显示历史破坏性变更版本（编辑 / 删除 / 回溯 / 修复）。
    /// 与内核 `cache_epoch`（含无损压缩/折叠）严格隔离，避免无损压缩触发前端整页覆盖。
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub mutation_revision: u64,
}

impl SessionMeta {
    /// Fresh metadata for a new session — auto-named `session-<id>`, both timestamps
    /// `now_ms`, empty stats.
    pub fn new(id: impl Into<String>, working_dir: impl Into<String>, now_ms: i64) -> Self {
        let id = id.into();
        // 剥离 Windows 扩展路径前缀（如 `\\?\` / `//?/` / `/?/`），避免持久化与提示词被污染。
        let clean_working_dir = crate::pathnorm::strip_verbatim(&working_dir.into()).into_owned();
        Self {
            v: META_VERSION,
            name: format!("session-{id}"),
            id,
            user_renamed: false,
            ai_named: false,
            protocol_key: None,
            owner: StorageOwner::Unconfirmed,
            import_info: None,
            fork_info: None,
            working_dir: clean_working_dir,
            created_at: now_ms,
            updated_at: now_ms,
            turn_count: 0,
            message_count: 0,
            turn_stats: Vec::new(),
            detached_model_usage: Vec::new(),
            detached_unattributed_tokens: 0,
            compacted_context_tokens: None,
            origin: SessionOrigin::Manual,
            preferred_model: None,
            reasoning_effort: None,
            thinking_budget: None,
            approval_mode: None,
            parent_session_id: None,
            parent_call_id: None,
            mutation_revision: 0,
        }
    }

    /// Remove turn stats selected by `predicate` while preserving their usage
    /// in the position-independent cost ledger.
    pub fn archive_turn_stats_where(
        &mut self,
        mut predicate: impl FnMut(&TurnStat) -> bool,
    ) -> Vec<TurnStat> {
        let mut retained = Vec::with_capacity(self.turn_stats.len());
        let mut archived = Vec::new();
        for turn in std::mem::take(&mut self.turn_stats) {
            if !predicate(&turn) {
                retained.push(turn);
                continue;
            }
            if turn.model_usage.is_empty() {
                self.detached_unattributed_tokens = self
                    .detached_unattributed_tokens
                    .saturating_add(u64::from(turn.total_tokens));
            } else {
                for usage in &turn.model_usage {
                    merge_model_usage(&mut self.detached_model_usage, usage.clone());
                }
            }
            archived.push(turn);
        }
        self.turn_stats = retained;
        archived
    }

    /// Reverse only the cost-ledger contribution made by
    /// [`archive_turn_stats_where`]. Concurrent detached usage remains intact.
    pub fn remove_archived_turn_usage(&mut self, archived: &[TurnStat]) {
        for turn in archived {
            if turn.model_usage.is_empty() {
                self.detached_unattributed_tokens = self
                    .detached_unattributed_tokens
                    .saturating_sub(u64::from(turn.total_tokens));
            } else {
                for usage in &turn.model_usage {
                    subtract_model_usage(&mut self.detached_model_usage, usage);
                }
            }
        }
    }

    /// Whether a stored title is an untouched/generated placeholder that may be
    /// replaced by a deterministic first-prompt fallback.
    pub fn name_needs_fallback(name: &str, session_id: &str) -> bool {
        let name = name.trim_start();
        let generated_session_name = name.strip_prefix("session-").is_some_and(|suffix| {
            suffix == session_id
                || (suffix.len() >= 10 && suffix.bytes().all(|byte| byte.is_ascii_digit()))
        });
        name == "default" || generated_session_name || strip_leading_image_markers(name) != name
    }

    /// Replace an untouched placeholder with the first real user prompt.
    /// This is the durable fallback when optional AI title generation is
    /// disabled or fails; it deliberately leaves `ai_named` false so a later
    /// generated title may still refine the name.
    pub fn auto_name_from_messages(&mut self, messages: &[Message]) {
        if self.user_renamed || self.ai_named || !Self::name_needs_fallback(&self.name, &self.id) {
            return;
        }
        let Some(text) = messages
            .iter()
            .filter(|message| {
                message.role == Role::User
                    && !message.synthetic
                    && !crate::reminder::is_system_reminder(&message.text)
            })
            .map(|message| {
                let unwrapped = if let Some(raw) = message.display_text.as_deref() {
                    raw.to_string()
                } else {
                    crate::session::user_text_for_display(
                        std::path::Path::new(&self.working_dir),
                        &message.text,
                    )
                };
                strip_leading_image_markers(unwrapped.trim()).to_string()
            })
            .find(|text| !text.is_empty())
        else {
            return;
        };
        let name: String = text
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .map(|character| {
                if character.is_control() {
                    ' '
                } else {
                    character
                }
            })
            .take(40)
            .collect();
        let name = name.trim();
        if !name.is_empty() {
            self.name = name.to_string();
        }
    }
}

/// Remove only TUI-generated image attachment markers from the beginning of a
/// prompt. Other bracketed user text (`[workspace]`, Markdown, tags) is content.
fn strip_leading_image_markers(mut text: &str) -> &str {
    loop {
        let trimmed = text.trim_start();
        let Some(marker) = trimmed.strip_prefix("[Image #") else {
            return trimmed;
        };
        let Some(close) = marker.find(']') else {
            return trimmed;
        };
        let number = &marker[..close];
        if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            return trimmed;
        }
        text = &marker[close + 1..];
    }
}

/// Complete native session state for driver/API readers. Keeping the three
/// persisted artifacts together prevents consumers from inventing different
/// missing-file or ownership fallback rules.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedSession {
    pub meta: SessionMeta,
    pub snapshot: SessionSnapshot,
    pub presentation: PresentationFile,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NativeSessionRepairOutcome {
    Healthy(LoadedSession),
    RepairableMissingPresentation {
        meta: SessionMeta,
        snapshot: SessionSnapshot,
    },
    Repaired(LoadedSession),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct InflightSnapshot {
    version: u32,
    pub(crate) replay_safe: bool,
    pub(super) snapshot: SessionSnapshot,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NativeImportCommitOutcome {
    Committed(SessionMeta),
    Conflict {
        meta: SessionMeta,
        snapshot: Option<SessionSnapshot>,
        presentation: Option<PresentationFile>,
    },
}

/// Minimal, core-free view of a historical `<id>.json`. Unknown fields, including
/// the full conversation, are streamed past by serde instead of entering catalog memory.
#[derive(Deserialize)]
struct LegacyCatalogMeta {
    id: String,
    name: String,
    working_dir: PathBuf,
    created_at: u64,
    updated_at: u64,
    messages: Vec<IgnoredAny>,
    #[serde(default)]
    turn_stats: Vec<IgnoredAny>,
}

#[derive(Default)]
struct CatalogAggregate {
    native: Option<SessionMeta>,
    legacy: Option<LegacyCatalogMeta>,
}

/// One completed turn's stats — drives a resume-time `✓ … tokens` divider.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnStat {
    /// Legacy mutable message-position anchor. Kept during the transition for old
    /// metadata/readers; native ownership and pruning decisions use `turn_id`.
    #[serde(default)]
    pub after_message: usize,
    /// Whether `after_message` belongs to the authoritative native snapshot's
    /// coordinate space. Metadata-only legacy imports retain accounting data but
    /// set this false because their offsets came from a different message history.
    #[serde(default = "default_true")]
    pub position_valid: bool,
    /// Stable kernel turn identity. `0` means an old meta that predates S1d and must
    /// be converted by the compatibility importer before native cutover.
    #[serde(default)]
    pub turn_id: u64,
    /// LLM round-trips within this completed user turn. Named `round_count` to avoid
    /// confusing it with [`SessionMeta::turn_count`] (completed user turns).
    #[serde(default)]
    pub round_count: u32,
    pub tool_call_count: u32,
    pub duration_ms: u64,
    /// Prompt + completion tokens from the final model request in this turn — the
    /// same value the live turn divider displays.
    pub total_tokens: u32,
    #[serde(default)]
    pub errored: bool,
    /// Prompt/context occupancy reported by the final model request.
    #[serde(default)]
    pub used_tokens: u32,
    /// Model context-window size paired with `used_tokens`.
    #[serde(default)]
    pub ctx_window: u32,
    /// Per-model usage produced during this turn. Empty for metadata written
    /// before model attribution was introduced; readers must keep that legacy
    /// total under "unattributed" rather than assigning it to the active model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_usage: Vec<ModelUsageStat>,
    /// Terminal stop reason slug (`"stopped"`, `"max_rounds"`, `"tool_loop_detected"`, etc.).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
}

/// Persisted per-request input composition, aligned to the authoritative prompt
/// token count. Mirrors `jeikcode_coding::context::ContextBreakdown` so TUI,
/// WebUI and cold starts read the same snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBreakdownStats {
    #[serde(default)]
    pub prompt: usize,
    #[serde(default)]
    pub system_prompt: usize,
    #[serde(default)]
    pub user_prompt: usize,
    #[serde(default)]
    pub skills_prompt: usize,
    #[serde(default)]
    pub mcp_prompt: usize,
    #[serde(default)]
    pub tool_defs: usize,
    #[serde(default)]
    pub user_request: usize,
    #[serde(default)]
    pub model_output: usize,
    #[serde(default)]
    pub tool_result: usize,
    #[serde(default)]
    pub cold_summary: usize,
    #[serde(default)]
    pub other: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<u64>,
    #[serde(default)]
    pub turn_id: u64,
}

/// Persisted per-turn output bucket estimates (authoritative completion scaled),
/// shared across TUI/WebUI instances and cold starts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnOutputBreakdown {
    #[serde(default)]
    pub turn_id: u64,
    #[serde(default)]
    pub turn_output: usize,
    #[serde(default)]
    pub turn_billable: usize,
    #[serde(default)]
    pub tool: usize,
    #[serde(default)]
    pub body: usize,
    #[serde(default)]
    pub reasoning: usize,
}

/// Session-level durable telemetry sidecar (`<id>.telemetry.json`) shared by all
/// instances. Only the active `SessionLease` owner writes it; readers overlay it
/// over persisted turn/snapshot usage for refresh and cold start.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionTelemetry {
    #[serde(default)]
    pub rev: u64,
    #[serde(default)]
    pub updated_at_ms: u64,
    #[serde(default)]
    pub prompt: usize,
    #[serde(default)]
    pub completion: usize,
    #[serde(default)]
    pub cached: usize,
    #[serde(default)]
    pub ctx_window: usize,
    #[serde(default)]
    pub turn_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tps: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_breakdown: Option<ContextBreakdownStats>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_output: Option<TurnOutputBreakdown>,
    /// Mirrors a committed compaction occupancy until the next real usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacted_context_tokens: Option<u64>,
}

impl SessionTelemetry {
    /// Canonical `usage` section patch broadcast to TUI/WebUI session-view
    /// subscribers. Field names match `SessionTokenUsage` so both cold-load and
    /// live-delta paths feed one client parser.
    pub fn view_usage_patch(&self) -> serde_json::Value {
        let mut patch = serde_json::Map::new();
        if let Some(compacted) = self.compacted_context_tokens {
            let prompt = compacted as usize;
            patch.insert("prompt".into(), serde_json::json!(prompt));
            patch.insert("completion".into(), serde_json::json!(0));
            patch.insert("total".into(), serde_json::json!(prompt));
            patch.insert("cached".into(), serde_json::json!(0));
            patch.insert("cached_estimated".into(), serde_json::json!(false));
            patch.insert("context_breakdown".into(), serde_json::Value::Null);
        } else if self.prompt > 0 || self.completion > 0 {
            let total = self.prompt.saturating_add(self.completion);
            patch.insert("prompt".into(), serde_json::json!(self.prompt));
            patch.insert("completion".into(), serde_json::json!(self.completion));
            patch.insert("total".into(), serde_json::json!(total));
            patch.insert("cached".into(), serde_json::json!(self.cached));
            patch.insert("cached_estimated".into(), serde_json::json!(false));
            if self.ctx_window > 0 {
                patch.insert("ctx_window".into(), serde_json::json!(self.ctx_window));
            }
            if let Some(breakdown) = self.context_breakdown.as_ref() {
                patch.insert("context_breakdown".into(), serde_json::json!(breakdown));
            }
        }
        if let Some(turn_output) = self.turn_output.as_ref() {
            patch.insert(
                "turn_output".into(),
                serde_json::json!(turn_output.turn_output),
            );
            patch.insert(
                "turn_billable".into(),
                serde_json::json!(turn_output.turn_billable),
            );
            patch.insert("turn_id".into(), serde_json::json!(turn_output.turn_id));
            patch.insert(
                "turn_reasoning".into(),
                serde_json::json!(turn_output.reasoning),
            );
            patch.insert("turn_tool".into(), serde_json::json!(turn_output.tool));
            patch.insert("turn_body".into(), serde_json::json!(turn_output.body));
        }
        if let Some(ttft) = self.ttft_ms {
            patch.insert("ttft_ms".into(), serde_json::json!(ttft));
        }
        if let Some(tps) = self.output_tps {
            patch.insert("output_tps".into(), serde_json::json!(tps));
        }
        serde_json::Value::Object(patch)
    }
}

fn default_true() -> bool {
    true
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenBreakdown {
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub output: u64,
    #[serde(default)]
    pub cached_input: u64,
}

impl TokenBreakdown {
    pub fn total(self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cached_input)
    }

    fn add_assign(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cached_input = self.cached_input.saturating_add(other.cached_input);
    }

    fn sub_assign(&mut self, other: Self) {
        self.input = self.input.saturating_sub(other.input);
        self.output = self.output.saturating_sub(other.output);
        self.cached_input = self.cached_input.saturating_sub(other.cached_input);
    }
}

/// Price snapshot in USD per million tokens. `None` on [`ModelUsageStat`]
/// means unknown pricing; an all-zero snapshot means explicitly free.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ModelPricing {
    pub input_per_million: f64,
    pub output_per_million: f64,
    #[serde(default)]
    pub cached_input_per_million: f64,
}

impl ModelPricing {
    pub fn estimate(self, tokens: TokenBreakdown) -> f64 {
        (tokens.input as f64 * self.input_per_million
            + tokens.output as f64 * self.output_per_million
            + tokens.cached_input as f64 * self.cached_input_per_million)
            / 1_000_000.0
    }

    pub fn is_free(self) -> bool {
        self.input_per_million == 0.0
            && self.output_per_million == 0.0
            && self.cached_input_per_million == 0.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelUsageStat {
    pub provider_id: String,
    pub model_id: String,
    pub tokens: TokenBreakdown,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<ModelPricing>,
}

/// Session-scoped writer for model calls that run outside the primary agent
/// lifecycle hooks. It uses the metadata lock for cross-task/process safety and
/// deliberately does not mutate turn/message counters.
#[derive(Clone)]
pub struct DetachedUsageRecorder {
    manager: Arc<SessionManager>,
    session_id: String,
    provider_id: String,
    model_id: String,
    pricing: Option<ModelPricing>,
    persistence_status: Option<super::snapshot::SnapshotPersistenceStatus>,
}

impl DetachedUsageRecorder {
    pub fn new(
        manager: Arc<SessionManager>,
        session_id: impl Into<String>,
        provider_id: impl Into<String>,
        model_id: impl Into<String>,
        pricing: Option<ModelPricing>,
    ) -> Self {
        Self {
            manager,
            session_id: session_id.into(),
            provider_id: provider_id.into(),
            model_id: model_id.into(),
            pricing,
            persistence_status: None,
        }
    }

    pub fn with_persistence_status(
        mut self,
        status: super::snapshot::SnapshotPersistenceStatus,
    ) -> Self {
        self.persistence_status = Some(status);
        self
    }

    /// 克隆一份替换了模型与计费归属的新记账句柄（供热切换模型后同步更新 `UsageRecordingProvider`）。
    pub fn with_model_attribution(
        &self,
        provider_id: impl Into<String>,
        model_id: impl Into<String>,
        pricing: Option<ModelPricing>,
    ) -> Self {
        Self {
            manager: Arc::clone(&self.manager),
            session_id: self.session_id.clone(),
            provider_id: provider_id.into(),
            model_id: model_id.into(),
            pricing,
            persistence_status: self.persistence_status.clone(),
        }
    }

    pub fn record(&self, tokens: TokenBreakdown) -> SessionResult<()> {
        if tokens.total() == 0 {
            return Ok(());
        }
        let result = self.manager.update_meta(&self.session_id, |meta| {
            merge_model_usage(
                &mut meta.detached_model_usage,
                ModelUsageStat {
                    provider_id: self.provider_id.clone(),
                    model_id: self.model_id.clone(),
                    tokens,
                    pricing: self.pricing,
                },
            );
        });
        if let Err(error) = &result {
            if let Some(status) = &self.persistence_status {
                status.report_cost_warning(format!(
                    "model usage could not be persisted; /cost may be incomplete: {error}"
                ));
            }
        }
        result
    }
}

fn merge_model_usage(records: &mut Vec<ModelUsageStat>, usage: ModelUsageStat) {
    if let Some(existing) = records.iter_mut().find(|existing| {
        existing.provider_id == usage.provider_id
            && existing.model_id == usage.model_id
            && existing.pricing == usage.pricing
    }) {
        existing.tokens.add_assign(usage.tokens);
    } else {
        records.push(usage);
    }
}

fn subtract_model_usage(records: &mut Vec<ModelUsageStat>, usage: &ModelUsageStat) {
    if let Some(existing) = records.iter_mut().find(|existing| {
        existing.provider_id == usage.provider_id
            && existing.model_id == usage.model_id
            && existing.pricing == usage.pricing
    }) {
        existing.tokens.sub_assign(usage.tokens);
    }
    records.retain(|record| record.tokens.total() > 0);
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelCostSummary {
    pub provider_id: String,
    pub model_id: String,
    pub tokens: TokenBreakdown,
    /// `None` when any grouped record had unknown pricing.
    pub estimated_cost_usd: Option<f64>,
    pub explicitly_free: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionCostReport {
    pub models: Vec<ModelCostSummary>,
    pub unattributed_tokens: u64,
    pub total_tokens: u64,
    /// Sum of model estimates only when every attributed group has known
    /// pricing and there is no unattributed legacy usage.
    pub estimated_cost_usd: Option<f64>,
}

pub fn aggregate_session_cost(meta: &SessionMeta) -> SessionCostReport {
    use std::collections::BTreeMap;

    let mut grouped: BTreeMap<(String, String), (TokenBreakdown, Option<f64>, bool)> =
        BTreeMap::new();
    let mut unattributed_tokens = meta.detached_unattributed_tokens;

    let mut add_usage = |usage: &ModelUsageStat| {
        let entry = grouped
            .entry((usage.provider_id.clone(), usage.model_id.clone()))
            .or_insert((TokenBreakdown::default(), Some(0.0), true));
        entry.0.add_assign(usage.tokens);
        match (entry.1.as_mut(), usage.pricing) {
            (Some(cost), Some(pricing)) => *cost += pricing.estimate(usage.tokens),
            _ => entry.1 = None,
        }
        entry.2 &= usage.pricing.is_some_and(ModelPricing::is_free);
    };

    for turn in &meta.turn_stats {
        if turn.model_usage.is_empty() {
            unattributed_tokens = unattributed_tokens.saturating_add(u64::from(turn.total_tokens));
            continue;
        }
        for usage in &turn.model_usage {
            add_usage(usage);
        }
    }
    for usage in &meta.detached_model_usage {
        add_usage(usage);
    }

    let models: Vec<_> = grouped
        .into_iter()
        .map(
            |((provider_id, model_id), (tokens, estimated_cost_usd, explicitly_free))| {
                ModelCostSummary {
                    provider_id,
                    model_id,
                    tokens,
                    estimated_cost_usd,
                    explicitly_free,
                }
            },
        )
        .collect();
    let attributed_total = models.iter().fold(0_u64, |total, model| {
        total.saturating_add(model.tokens.total())
    });
    let total_tokens = attributed_total.saturating_add(unattributed_tokens);
    let estimated_cost_usd = if unattributed_tokens == 0
        && models
            .iter()
            .all(|model| model.estimated_cost_usd.is_some())
    {
        Some(
            models
                .iter()
                .filter_map(|model| model.estimated_cost_usd)
                .sum(),
        )
    } else {
        None
    };
    SessionCostReport {
        models,
        unattributed_tokens,
        total_tokens,
        estimated_cost_usd,
    }
}

/// The per-project session store at `$JEIKCODE_HOME/sessions/<project_hash>/`.
pub struct SessionManager {
    root: PathBuf,
    #[cfg(test)]
    meta_read_pause: Mutex<Option<Arc<MetaReadPause>>>,
    #[cfg(test)]
    commit_write_faults: Mutex<VecDeque<CommitWriteFault>>,
    #[cfg(test)]
    commit_write_log: Mutex<Vec<CommitArtifact>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommitArtifact {
    Snapshot,
    Presentation,
    Meta,
}

struct CommitReplacement {
    artifact: CommitArtifact,
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommitFaultTiming {
    BeforeReplace,
    AfterReplace,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CommitWriteFault {
    artifact: CommitArtifact,
    timing: CommitFaultTiming,
}

/// A cloneable RAII claim on one active session. The OS releases the advisory
/// lock when the last clone closes, including after process termination.
#[derive(Clone)]
pub struct SessionLease {
    inner: Arc<SessionLeaseInner>,
}

impl SessionLease {
    pub fn id(&self) -> &str {
        &self.inner.id
    }
}

impl fmt::Debug for SessionLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionLease")
            .field("id", &self.inner.id)
            .field("path", &self.inner.path)
            .finish_non_exhaustive()
    }
}

struct SessionLeaseInner {
    id: String,
    path: PathBuf,
    file: File,
}

impl Drop for SessionLeaseInner {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.file);
    }
}

#[cfg(test)]
pub(crate) struct MetaReadPause {
    entered: Barrier,
    resume: Barrier,
}

#[cfg(test)]
impl MetaReadPause {
    pub(crate) fn wait_until_read(&self) {
        self.entered.wait();
    }

    pub(crate) fn resume(&self) {
        self.resume.wait();
    }
}

#[cfg(feature = "codeintel")]
fn sqlite_summary_from_meta(
    meta: &SessionMeta,
    project_bucket: &str,
    shard_id: usize,
) -> super::sqlite_repo::SqliteSessionSummary {
    let created = meta.created_at.max(0) as u64;
    let updated = meta.updated_at.max(0) as u64;
    super::sqlite_repo::SqliteSessionSummary {
        id: meta.id.clone(),
        shard_id,
        project_bucket: project_bucket.to_string(),
        working_dir: meta.working_dir.clone(),
        name: meta.name.clone(),
        origin: format!("{:?}", meta.origin).to_ascii_lowercase(),
        parent_id: meta.parent_session_id.clone(),
        turn_count: u64::from(meta.turn_count).max(meta.turn_stats.len() as u64),
        message_count: u64::from(meta.message_count),
        has_error: false,
        generation: 1,
        created_at_ms: created,
        last_sent_at_ms: updated.max(created),
        updated_at_ms: updated.max(created),
    }
}

impl SessionManager {
    pub fn sessions_root() -> PathBuf {
        super::config_dir().join("sessions")
    }

    /// Copy the pre-v4.16 macOS session tree into the canonical sessions root.
    /// An initialized canonical root is never modified.
    pub fn migrate_from_legacy() -> SessionResult<usize> {
        #[cfg(target_os = "macos")]
        {
            let Some(legacy_root) =
                dirs::data_local_dir().map(|path| path.join("jeikcode").join("sessions"))
            else {
                return Ok(0);
            };
            migrate_sessions_from(&legacy_root, &Self::sessions_root())
        }
        #[cfg(not(target_os = "macos"))]
        {
            Ok(0)
        }
    }

    /// The store for `working_dir`'s project — `$JEIKCODE_HOME/sessions/<project_hash>`,
    /// the SAME bucket production uses (so old `<id>.json` and new `<id>.snapshot`
    /// sessions of the same project land together).
    pub fn for_project(working_dir: &Path) -> Self {
        let root = Self::sessions_root().join(Self::project_hash(working_dir));
        Self {
            root,
            #[cfg(test)]
            meta_read_pause: Mutex::new(None),
            #[cfg(test)]
            commit_write_faults: Mutex::new(VecDeque::new()),
            #[cfg(test)]
            commit_write_log: Mutex::new(Vec::new()),
        }
    }

    /// Point the store at an explicit directory (tests / custom layouts).
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            #[cfg(test)]
            meta_read_pause: Mutex::new(None),
            #[cfg(test)]
            commit_write_faults: Mutex::new(VecDeque::new()),
            #[cfg(test)]
            commit_write_log: Mutex::new(Vec::new()),
        }
    }

    /// The store's root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Stable per-project bucket id shared with project-scoped trust storage.
    pub fn project_hash(working_dir: &Path) -> String {
        jeikcode_config::util::stable_project_hash(working_dir)
    }

    pub fn snapshot_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "snapshot")
    }

    /// 预压缩暂存侧文件路径：`<root>/<id>.precompact.json`（与 `<id>.snapshot` 平级）。
    pub fn precompact_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "precompact.json")
    }

    /// `<root>/<id>.telemetry.json` — durable usage/breakdown/output telemetry
    /// shared by every TUI/WebUI instance and restored on refresh/cold start.
    pub fn telemetry_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "telemetry.json")
    }

    pub fn read_telemetry(&self, id: &str) -> SessionResult<Option<SessionTelemetry>> {
        validate_session_id(id)?;
        #[cfg(feature = "codeintel")]
        if let Ok(db) = super::telemetry_db::TelemetryDb::for_sessions_root(&self.root) {
            if let Some(telemetry) = db.read_session_telemetry(id) {
                return Ok(Some(telemetry));
            }
            if super::sqlite_engine::sqlite_context_for_bucket(&self.root).is_some() {
                return Ok(None);
            }
        }
        let path = self.telemetry_path(id)?;
        read_json_optional_bounded(&path, "session telemetry", MAX_TELEMETRY_BYTES)
    }

    /// Atomically read-modify-write the telemetry sidecar under the meta lock.
    /// Returns the saved snapshot (including the incremented monotonic `rev`).
    pub fn update_telemetry(
        &self,
        id: &str,
        update: impl FnOnce(&mut SessionTelemetry),
    ) -> SessionResult<SessionTelemetry> {
        self.with_meta_lock(id, || {
            let mut telemetry = self.read_telemetry(id)?.unwrap_or_default();
            update(&mut telemetry);
            telemetry.rev = telemetry.rev.saturating_add(1);
            telemetry.updated_at_ms = u64::try_from(crate::session::now_ms().max(0)).unwrap_or(0);
            let bytes =
                serialize_pretty_bounded(&telemetry, "session telemetry", MAX_TELEMETRY_BYTES)?;
            #[cfg(feature = "codeintel")]
            {
                if let Ok(db) = super::telemetry_db::TelemetryDb::for_sessions_root(&self.root) {
                    if let Ok(payload_json) = String::from_utf8(bytes.clone()) {
                        db.upsert_session_telemetry(
                            id,
                            payload_json,
                            telemetry.rev,
                            telemetry.updated_at_ms,
                        );
                        db.flush();
                        return Ok(telemetry);
                    }
                } else if super::sqlite_engine::sqlite_context_for_bucket(&self.root).is_some() {
                    tracing::warn!(
                        session_id = id,
                        "failed to open telemetry.db in sqlite mode; skipping legacy telemetry sidecar write"
                    );
                    return Ok(telemetry);
                }
            }
            atomic_write(&self.telemetry_path(id)?, &bytes)?;
            Ok(telemetry)
        })
    }

    pub fn trace_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "trace.jsonl")
    }

    fn todo_board_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "todo")
    }

    /// 会话唯一待办。完成并 stop 之后文件删掉，下次读取为空。
    pub fn persist_todo_board(&self, id: &str) -> SessionResult<()> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            if crate::tools::todo_session_is_closed(id) {
                return store
                    .delete_session_doc(id, "todo")
                    .map_err(|e| io_at(&data_dir, e));
            }
            return match crate::tools::read_todo_board(id) {
                Some(board)
                    if !board.items.is_empty()
                        && !crate::tools::list_fully_completed(&board.items) =>
                {
                    let bytes =
                        serde_json::to_vec(&board).map_err(|error| SessionStoreError::Corrupt {
                            kind: "todo board",
                            message: error.to_string(),
                        })?;
                    store
                        .save_session_doc(id, "todo", &bytes)
                        .map_err(|e| io_at(&data_dir, e))
                }
                _ => store
                    .delete_session_doc(id, "todo")
                    .map_err(|e| io_at(&data_dir, e)),
            };
        }
        let path = self.todo_board_path(id)?;
        if crate::tools::todo_session_is_closed(id) {
            if path.exists() {
                fs::remove_file(&path).map_err(|error| io_at(&path, error))?;
            }
            return Ok(());
        }
        match crate::tools::read_todo_board(id) {
            Some(board)
                if !board.items.is_empty() && !crate::tools::list_fully_completed(&board.items) =>
            {
                let bytes =
                    serde_json::to_vec(&board).map_err(|error| SessionStoreError::Corrupt {
                        kind: "todo board",
                        message: format!("{}: {error}", path.display()),
                    })?;
                atomic_write(&path, &bytes)
            }
            _ => {
                if path.exists() {
                    fs::remove_file(&path).map_err(|error| io_at(&path, error))?;
                }
                Ok(())
            }
        }
    }

    fn restore_todo_board(&self, id: &str) {
        self.restore_todo_board_with_messages(id, None);
    }

    fn restore_todo_board_with_messages(
        &self,
        id: &str,
        messages: Option<&[jeikcode_kernel::message::Message]>,
    ) {
        if crate::tools::todo_session_is_closed(id) || crate::tools::read_todo_board(id).is_some() {
            return;
        }
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) else {
                return;
            };
            let Ok(Some(bytes)) = store.load_session_doc(id, "todo") else {
                return;
            };
            if let Ok(board) = serde_json::from_slice::<crate::tools::TodoBoard>(&bytes) {
                if board.items.is_empty() || crate::tools::list_fully_completed(&board.items) {
                    let _ = store.delete_session_doc(id, "todo");
                    crate::tools::clear_todo_board(id);
                    return;
                }
                if let Some(msgs) = messages {
                    let had_todo_calls = msgs.iter().any(|m| {
                        m.tool_calls
                            .iter()
                            .any(|c| crate::tools::is_todo_tool_name(&c.name))
                    });
                    if had_todo_calls && crate::tools::derive_current_todos(msgs).is_empty() {
                        let _ = store.delete_session_doc(id, "todo");
                        crate::tools::clear_todo_board(id);
                        return;
                    }
                }
                crate::tools::restore_todo_board(id, board);
            }
            return;
        }
        let Ok(path) = self.todo_board_path(id) else {
            return;
        };
        let Ok(bytes) = fs::read(&path) else {
            return;
        };
        if let Ok(board) = serde_json::from_slice::<crate::tools::TodoBoard>(&bytes) {
            // 防线 1：如果磁盘上的 board 本身为空或全部项已是 Completed，说明是完成态，绝不能复活
            if board.items.is_empty() || crate::tools::list_fully_completed(&board.items) {
                let _ = fs::remove_file(&path);
                crate::tools::clear_todo_board(id);
                return;
            }
            // 防线 2：若传入了转录消息历史，校验历史中的最新 todo 状态。
            // 若转录历史中曾经有 todo 调用，但最终 derive_current_todos 为空（说明在历史中已全部完成关闭），
            // 则磁盘上的 .todo 文件是过期的历史幽灵数据，必须删除并拒绝复活。
            if let Some(msgs) = messages {
                let had_todo_calls = msgs.iter().any(|m| {
                    m.tool_calls
                        .iter()
                        .any(|c| crate::tools::is_todo_tool_name(&c.name))
                });
                if had_todo_calls && crate::tools::derive_current_todos(msgs).is_empty() {
                    let _ = fs::remove_file(&path);
                    crate::tools::clear_todo_board(id);
                    return;
                }
            }
            crate::tools::restore_todo_board(id, board);
        }
    }
    /// Directory under which per-session tool-output artifacts are stored.
    /// Sibling of the snapshot: `<root>/<id>.artifacts/`.
    pub fn artifacts_dir(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "artifacts")
    }
}

fn dir_file_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    total = total.saturating_add(meta.len());
                }
            }
        }
    }
    total
}

impl SessionManager {
    pub fn meta_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "meta")
    }
    fn meta_lock_path(&self, id: &str) -> SessionResult<PathBuf> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, bucket)) =
            super::sqlite_engine::sqlite_context_for_bucket(&self.root)
        {
            validate_session_id(id)?;
            return Ok(super::sqlite_engine::sqlite_lock_path(
                &data_dir,
                &bucket,
                id,
                "meta.lock",
            ));
        }
        self.path_for(id, "meta.lock")
    }
    fn lease_path(&self, id: &str) -> SessionResult<PathBuf> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, bucket)) =
            super::sqlite_engine::sqlite_context_for_bucket(&self.root)
        {
            validate_session_id(id)?;
            return Ok(super::sqlite_engine::sqlite_lock_path(
                &data_dir, &bucket, id, "lease",
            ));
        }
        self.path_for(id, "lease")
    }
    /// The append-only transcript path the [`TranscriptHook`](super::TranscriptHook)
    /// writes (and the recall tool reads).
    pub fn jsonl_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "jsonl")
    }

    /// UI-only replay data. This file is intentionally separate from the runtime
    /// snapshot so display-only entries can never enter provider context.
    pub fn presentation_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "ui.json")
    }

    #[cfg(feature = "provider")]
    /// Session-local request parameters, persisted separately from `.meta` so a
    /// draft can remember them without becoming a catalog-visible session.
    pub fn session_request_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "request.json")
    }

    #[cfg(feature = "provider")]
    /// Read the sparse session request table. A missing file means no overrides.
    pub fn read_session_request_params(
        &self,
        id: &str,
    ) -> SessionResult<BTreeMap<String, SessionRequestOverride>> {
        let path = self.session_request_path(id)?;
        #[cfg(feature = "codeintel")]
        let bytes = if let Some((data_dir, _)) =
            super::sqlite_engine::sqlite_context_for_bucket(&self.root)
        {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            match store
                .load_session_doc(id, "request")
                .map_err(|e| io_at(&data_dir, e))?
            {
                Some(bytes) => {
                    ensure_size(
                        "session request params",
                        bytes.len(),
                        super::request_params::MAX_SESSION_REQUEST_BYTES,
                    )?;
                    bytes
                }
                None => return Ok(BTreeMap::new()),
            }
        } else {
            match read_regular_file_bounded(
                &path,
                "session request params",
                super::request_params::MAX_SESSION_REQUEST_BYTES,
            ) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Ok(BTreeMap::new());
                }
                Err(error) => return Err(error),
            }
        };
        #[cfg(not(feature = "codeintel"))]
        let bytes = match read_regular_file_bounded(
            &path,
            "session request params",
            super::request_params::MAX_SESSION_REQUEST_BYTES,
        ) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(BTreeMap::new());
            }
            Err(error) => return Err(error),
        };
        #[derive(serde::Serialize, serde::Deserialize)]
        struct RequestFile {
            #[serde(default)]
            v: u32,
            #[serde(default)]
            working_dir: String,
            #[serde(default)]
            params: BTreeMap<String, SessionRequestOverride>,
        }
        let file: RequestFile =
            serde_json::from_slice(&bytes).map_err(|source| SessionStoreError::Corrupt {
                kind: "session request params",
                message: format!("{}: {source}", path.display()),
            })?;
        if file.v > SESSION_REQUEST_VERSION {
            return Err(SessionStoreError::FutureSchema {
                kind: "session request params",
                found: file.v,
                supported: SESSION_REQUEST_VERSION,
            });
        }
        if file.params.len() > super::request_params::MAX_SESSION_REQUEST_PARAMS {
            return Err(SessionStoreError::TooLarge {
                kind: "session request params",
                limit: super::request_params::MAX_SESSION_REQUEST_PARAMS,
                actual: file.params.len(),
            });
        }
        for (provider, params) in &file.params {
            validate_string(
                "session request provider",
                provider,
                MAX_STORED_STRING_BYTES,
            )?;
            validate_string(
                "session request model",
                &params.model,
                MAX_STORED_STRING_BYTES,
            )?;
            params
                .validate()
                .map_err(|message| SessionStoreError::Corrupt {
                    kind: "session request params",
                    message,
                })?;
        }
        Ok(file.params)
    }

    #[cfg(feature = "provider")]
    /// Update the sparse session request table under the meta lock. The working
    /// directory is stored in the sidecar so an unsubmitted draft can still be
    /// resolved after a daemon restart, when the in-memory draft registry is gone.
    pub fn update_session_request_params<T>(
        &self,
        id: &str,
        working_dir: &Path,
        update: impl FnOnce(&mut BTreeMap<String, SessionRequestOverride>) -> T,
    ) -> SessionResult<T> {
        #[derive(serde::Serialize)]
        struct RequestFile<'a> {
            v: u32,
            working_dir: &'a str,
            params: &'a BTreeMap<String, SessionRequestOverride>,
        }
        self.with_meta_lock(id, || {
            let mut params = self.read_session_request_params(id)?;
            let result = update(&mut params);
            if params.len() > super::request_params::MAX_SESSION_REQUEST_PARAMS {
                return Err(SessionStoreError::TooLarge {
                    kind: "session request params",
                    limit: super::request_params::MAX_SESSION_REQUEST_PARAMS,
                    actual: params.len(),
                });
            }
            for (provider, entry) in &params {
                validate_string(
                    "session request provider",
                    provider,
                    MAX_STORED_STRING_BYTES,
                )?;
                validate_string(
                    "session request model",
                    &entry.model,
                    MAX_STORED_STRING_BYTES,
                )?;
                entry
                    .validate()
                    .map_err(|message| SessionStoreError::Corrupt {
                        kind: "session request params",
                        message,
                    })?;
            }
            let path = self.session_request_path(id)?;
            if params.is_empty() {
                #[cfg(feature = "codeintel")]
                if let Some((data_dir, _)) =
                    super::sqlite_engine::sqlite_context_for_bucket(&self.root)
                {
                    let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                        .map_err(|e| io_at(&data_dir, e))?;
                    store
                        .delete_session_doc(id, "request")
                        .map_err(|e| io_at(&data_dir, e))?;
                    return Ok(result);
                }
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(io_at(&path, error)),
                }
                return Ok(result);
            }
            let file = RequestFile {
                v: SESSION_REQUEST_VERSION,
                working_dir: &working_dir.to_string_lossy(),
                params: &params,
            };
            let bytes = serialize_pretty_bounded(
                &file,
                "session request params",
                super::request_params::MAX_SESSION_REQUEST_BYTES,
            )?;
            #[cfg(feature = "codeintel")]
            if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root)
            {
                let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                    .map_err(|e| io_at(&data_dir, e))?;
                store
                    .save_session_doc(id, "request", &bytes)
                    .map_err(|e| io_at(&data_dir, e))?;
                return Ok(result);
            }
            atomic_write(&path, &bytes)?;
            Ok(result)
        })
    }

    #[cfg(feature = "provider")]
    /// Resolve a request sidecar's original working directory after the
    /// in-memory draft registry has been lost. Only the sessions root is scanned,
    /// and only the exact `<id>.request.json` filename is inspected per bucket.
    pub fn find_session_request_dir(sessions_root: &Path, id: &str) -> Option<PathBuf> {
        validate_session_id(id).ok()?;
        #[cfg(feature = "codeintel")]
        if let Some(data_dir) =
            super::sqlite_engine::sqlite_data_dir_for_sessions_root(sessions_root)
        {
            #[derive(serde::Deserialize)]
            struct RequestLocation {
                #[serde(default)]
                working_dir: String,
            }
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir).ok()?;
            if let Ok(Some(bytes)) = store.load_session_doc(id, "request") {
                if let Ok(location) = serde_json::from_slice::<RequestLocation>(&bytes) {
                    if !location.working_dir.trim().is_empty() {
                        return Some(PathBuf::from(location.working_dir));
                    }
                }
            }
            if let Ok(Some(meta_json)) = store.load_raw_meta_json(id) {
                if let Ok(location) = serde_json::from_str::<RequestLocation>(&meta_json) {
                    if !location.working_dir.trim().is_empty() {
                        return Some(PathBuf::from(location.working_dir));
                    }
                }
            }
            return None;
        }
        let buckets = fs::read_dir(sessions_root).ok()?;
        for bucket in buckets.flatten() {
            let Ok(file_type) = bucket.file_type() else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            let bucket_name = bucket.file_name();
            let Some(bucket_name) = bucket_name.to_str() else {
                continue;
            };
            if !valid_project_bucket(bucket_name) {
                continue;
            }
            let path = bucket.path().join(format!("{id}.request.json"));
            let Ok(bytes) = read_regular_file_bounded(
                &path,
                "session request params",
                super::request_params::MAX_SESSION_REQUEST_BYTES,
            ) else {
                continue;
            };
            #[derive(serde::Deserialize)]
            struct RequestLocation {
                #[serde(default)]
                working_dir: String,
            }
            let Ok(location) = serde_json::from_slice::<RequestLocation>(&bytes) else {
                continue;
            };
            if !location.working_dir.trim().is_empty() {
                return Some(PathBuf::from(location.working_dir));
            }
        }
        None
    }

    fn rewind_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "rewind.json")
    }

    fn rewind_transaction_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "rewind.txn.json")
    }

    pub(crate) fn load_rewind_ledger(
        &self,
        id: &str,
    ) -> SessionResult<super::rewind::RewindLedger> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            let Some(bytes) = store
                .load_session_doc(id, "rewind")
                .map_err(|e| io_at(&data_dir, e))?
            else {
                return Ok(super::rewind::RewindLedger {
                    version: super::rewind::LEDGER_VERSION,
                    points: Vec::new(),
                });
            };
            ensure_size("rewind ledger", bytes.len(), MAX_META_BYTES)?;
            let ledger: super::rewind::RewindLedger =
                serde_json::from_slice(&bytes).map_err(|source| SessionStoreError::Corrupt {
                    kind: "rewind ledger",
                    message: source.to_string(),
                })?;
            ledger
                .validate()
                .map_err(|message| SessionStoreError::Corrupt {
                    kind: "rewind ledger",
                    message,
                })?;
            return Ok(ledger);
        }
        let path = self.rewind_path(id)?;
        match read_regular_file_bounded(&path, "rewind ledger", MAX_META_BYTES) {
            Ok(bytes) => {
                let ledger: super::rewind::RewindLedger =
                    serde_json::from_slice(&bytes).map_err(|source| {
                        SessionStoreError::Corrupt {
                            kind: "rewind ledger",
                            message: format!("{}: {source}", path.display()),
                        }
                    })?;
                ledger
                    .validate()
                    .map_err(|message| SessionStoreError::Corrupt {
                        kind: "rewind ledger",
                        message: format!("{}: {message}", path.display()),
                    })?;
                Ok(ledger)
            }
            Err(SessionStoreError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                Ok(super::rewind::RewindLedger {
                    version: super::rewind::LEDGER_VERSION,
                    points: Vec::new(),
                })
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn save_rewind_ledger(
        &self,
        id: &str,
        ledger: &super::rewind::RewindLedger,
    ) -> SessionResult<()> {
        let bytes = serialize_bounded(ledger, "rewind ledger", MAX_META_BYTES)?;
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            return store
                .save_session_doc(id, "rewind", &bytes)
                .map_err(|e| io_at(&data_dir, e));
        }
        atomic_write(&self.rewind_path(id)?, &bytes)
    }

    pub(crate) fn save_rewind_ledger_with_lease(
        &self,
        lease: &SessionLease,
        ledger: &super::rewind::RewindLedger,
    ) -> SessionResult<()> {
        self.validate_active_lease(lease)?;
        self.save_rewind_ledger(lease.id(), ledger)
    }

    pub(crate) fn load_rewind_transaction(
        &self,
        id: &str,
    ) -> SessionResult<Option<super::rewind::RewindTransactionJournal>> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            let Some(bytes) = store
                .load_session_doc(id, "rewind_txn")
                .map_err(|e| io_at(&data_dir, e))?
            else {
                return Ok(None);
            };
            ensure_size(
                "rewind transaction",
                bytes.len(),
                MAX_REWIND_TRANSACTION_BYTES,
            )?;
            let journal: super::rewind::RewindTransactionJournal =
                serde_json::from_slice(&bytes).map_err(|source| SessionStoreError::Corrupt {
                    kind: "rewind transaction",
                    message: source.to_string(),
                })?;
            journal
                .validate()
                .map_err(|message| SessionStoreError::Corrupt {
                    kind: "rewind transaction",
                    message,
                })?;
            return Ok(Some(journal));
        }
        let path = self.rewind_transaction_path(id)?;
        match read_regular_file_bounded(&path, "rewind transaction", MAX_REWIND_TRANSACTION_BYTES) {
            Ok(bytes) => {
                let journal: super::rewind::RewindTransactionJournal =
                    serde_json::from_slice(&bytes).map_err(|source| {
                        SessionStoreError::Corrupt {
                            kind: "rewind transaction",
                            message: format!("{}: {source}", path.display()),
                        }
                    })?;
                journal
                    .validate()
                    .map_err(|message| SessionStoreError::Corrupt {
                        kind: "rewind transaction",
                        message: format!("{}: {message}", path.display()),
                    })?;
                Ok(Some(journal))
            }
            Err(SessionStoreError::NotFound { .. }) => Ok(None),
            Err(SessionStoreError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn save_rewind_transaction_with_lease(
        &self,
        lease: &SessionLease,
        journal: &super::rewind::RewindTransactionJournal,
    ) -> SessionResult<()> {
        self.validate_active_lease(lease)?;
        journal
            .validate()
            .map_err(|message| SessionStoreError::Corrupt {
                kind: "rewind transaction",
                message,
            })?;
        let bytes = serialize_bounded(journal, "rewind transaction", MAX_REWIND_TRANSACTION_BYTES)?;
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            return store
                .save_session_doc(lease.id(), "rewind_txn", &bytes)
                .map_err(|e| io_at(&data_dir, e));
        }
        atomic_write(&self.rewind_transaction_path(lease.id())?, &bytes)
    }

    pub(crate) fn clear_rewind_transaction_with_lease(
        &self,
        lease: &SessionLease,
    ) -> SessionResult<()> {
        self.validate_active_lease(lease)?;
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            return store
                .delete_session_doc(lease.id(), "rewind_txn")
                .map_err(|e| io_at(&data_dir, e));
        }
        let path = self.rewind_transaction_path(lease.id())?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_at(&path, error)),
        }
    }

    pub fn legacy_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "json")
    }

    /// Separate recovery checkpoint written after a user prompt is accepted.
    /// It is never part of the authoritative native aggregate.
    fn inflight_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "snapshot.inflight")
    }

    /// Save an inflight checkpoint. The independent file does not take the meta
    /// lock; callers must only write states that are safe to replay.
    pub(crate) fn save_inflight_snapshot(
        &self,
        id: &str,
        snap: &SessionSnapshot,
        replay_safe: bool,
    ) -> SessionResult<()> {
        validate_snapshot(snap)?;
        let mut stored_snap = snap.clone();
        #[cfg(feature = "codeintel")]
        if let Ok(blobs) = super::blob_store::GlobalBlobStore::for_sessions_root(&self.root) {
            let dehydrated = blobs.dehydrate_messages_images(&stored_snap.messages);
            if let std::borrow::Cow::Owned(msgs) = dehydrated {
                stored_snap.messages = msgs;
            }
            blobs.record_image_refs_from_messages("session", id, &stored_snap.messages);
        }
        let checkpoint = InflightSnapshot {
            version: INFLIGHT_SNAPSHOT_VERSION,
            replay_safe,
            snapshot: stored_snap,
        };
        let bytes = serialize_bounded(&checkpoint, "inflight snapshot", MAX_SNAPSHOT_BYTES)?;
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            let res = store
                .save_session_doc(id, "snapshot_inflight", &bytes)
                .map_err(|e| io_at(&data_dir, e));
            if res.is_ok() {
                set_inflight_cache_entry(&self.root, id, true);
            } else {
                invalidate_inflight_cache_entry(&self.root, id);
            }
            return res;
        }
        // No meta lock — the inflight file is independent of the canonical
        // snapshot/meta/presentation aggregate. Catalog readers may use only its
        // validated existence as a visibility signal; its contents never replace
        // canonical metadata in a list projection.
        atomic_write(&self.inflight_path(id)?, &bytes)
    }

    pub(crate) fn save_inflight_snapshot_with_lease(
        &self,
        lease: &SessionLease,
        snap: &SessionSnapshot,
        replay_safe: bool,
    ) -> SessionResult<()> {
        self.validate_active_lease(lease)?;
        self.save_inflight_snapshot(lease.id(), snap, replay_safe)
    }

    /// Load the auxiliary checkpoint without changing canonical load semantics.
    pub(crate) fn load_inflight_snapshot(
        &self,
        id: &str,
    ) -> SessionResult<Option<InflightSnapshot>> {
        #[cfg(feature = "codeintel")]
        let (sqlite_stamp, sqlite_epoch, bytes_opt) = if let Some((data_dir, _)) =
            super::sqlite_engine::sqlite_context_for_bucket(&self.root)
        {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            let Some(stamp) = store
                .stat_session_doc(id, "snapshot_inflight")
                .map_err(|e| io_at(&data_dir, e))?
            else {
                return Ok(None);
            };
            let key = (self.root.clone(), id.to_string());
            {
                let now = std::time::Instant::now();
                let mut cache = inflight_snapshot_cache()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                cache.retain(|_, v| now.duration_since(v.cached_at) < INFLIGHT_SNAPSHOT_CACHE_TTL);
                if let Some(entry) = cache.get(&key) {
                    if entry.stamp == stamp {
                        let cloned = entry.checkpoint.clone();
                        drop(cache);
                        super::perf_trace::record_op("inflight_cache:hit", Some(id), 0, 0.0);
                        return Ok(Some(cloned));
                    }
                }
            }
            let epoch = inflight_cache_epoch().load(Ordering::Acquire);
            let bytes = store
                .load_session_doc(id, "snapshot_inflight")
                .map_err(|e| io_at(&data_dir, e))?;
            (Some(stamp), epoch, bytes)
        } else {
            let path = self.inflight_path(id)?;
            let bytes =
                match read_regular_file_bounded(&path, "inflight snapshot", MAX_SNAPSHOT_BYTES) {
                    Ok(bytes) => Some(bytes),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                    Err(error) => return Err(error),
                };
            (None, 0, bytes)
        };
        #[cfg(not(feature = "codeintel"))]
        let bytes_opt = {
            let path = self.inflight_path(id)?;
            match read_regular_file_bounded(&path, "inflight snapshot", MAX_SNAPSHOT_BYTES) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            }
        };
        let Some(bytes) = bytes_opt else {
            return Ok(None);
        };
        ensure_size("inflight snapshot", bytes.len(), MAX_SNAPSHOT_BYTES)?;
        let mut checkpoint: InflightSnapshot = deserialize(&bytes, "inflight snapshot")?;
        if checkpoint.version != INFLIGHT_SNAPSHOT_VERSION {
            return Err(SessionStoreError::Corrupt {
                kind: "inflight snapshot",
                message: format!(
                    "unsupported version {} (expected {})",
                    checkpoint.version, INFLIGHT_SNAPSHOT_VERSION
                ),
            });
        }
        #[cfg(feature = "codeintel")]
        if let Ok(blobs) = super::blob_store::GlobalBlobStore::for_sessions_root(&self.root) {
            blobs.hydrate_messages_images(&mut checkpoint.snapshot.messages);
        }
        validate_snapshot(&checkpoint.snapshot)?;
        #[cfg(feature = "codeintel")]
        if let Some(stamp) = sqlite_stamp {
            if bytes.len() <= INFLIGHT_SNAPSHOT_CACHE_MAX_BYTES
                && inflight_cache_epoch().load(Ordering::Acquire) == sqlite_epoch
            {
                let key = (self.root.clone(), id.to_string());
                let now = std::time::Instant::now();
                let mut cache = inflight_snapshot_cache()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                cache.retain(|_, v| now.duration_since(v.cached_at) < INFLIGHT_SNAPSHOT_CACHE_TTL);
                if cache.len() >= INFLIGHT_SNAPSHOT_CACHE_MAX_ENTRIES && !cache.contains_key(&key) {
                    if let Some(oldest_key) = cache
                        .iter()
                        .min_by_key(|(_, v)| v.cached_at)
                        .map(|(k, _)| k.clone())
                    {
                        cache.remove(&oldest_key);
                    }
                }
                cache.insert(
                    key,
                    CachedInflightSnapshot {
                        stamp,
                        checkpoint: checkpoint.clone(),
                        cached_at: now,
                    },
                );
            }
        }
        Ok(Some(checkpoint))
    }

    /// Remove the inflight snapshot file. Called on a clean `turn_complete` so
    /// the next resume doesn't see a stale inflight from a turn that finished
    /// normally. Best-effort: a missing file is not an error.
    pub fn clear_inflight_snapshot(&self, id: &str) {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
                let _ = store.delete_session_doc(id, "snapshot_inflight");
            }
            invalidate_inflight_cache_entry(&self.root, id);
            return;
        }
        if let Ok(path) = self.inflight_path(id) {
            let _ = fs::remove_file(path);
        }
    }

    pub fn pending_permission_path(&self, id: &str) -> SessionResult<PathBuf> {
        self.path_for(id, "pending_permission.json")
    }

    pub fn save_session_doc_json(
        &self,
        id: &str,
        doc_kind: &'static str,
        value: &serde_json::Value,
    ) -> SessionResult<()> {
        let bytes = serialize_bounded(value, doc_kind, MAX_META_BYTES)?;
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            return store
                .save_session_doc(id, doc_kind, &bytes)
                .map_err(|e| io_at(&data_dir, e));
        }
        atomic_write(&self.path_for(id, &format!("{doc_kind}.json"))?, &bytes)
    }

    pub fn load_session_doc_json(
        &self,
        id: &str,
        doc_kind: &'static str,
    ) -> SessionResult<Option<serde_json::Value>> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            let Some(bytes) = store
                .load_session_doc(id, doc_kind)
                .map_err(|e| io_at(&data_dir, e))?
            else {
                return Ok(None);
            };
            ensure_size(doc_kind, bytes.len(), MAX_META_BYTES)?;
            return Ok(Some(deserialize(&bytes, doc_kind)?));
        }
        let path = self.path_for(id, &format!("{doc_kind}.json"))?;
        match read_regular_file_bounded(&path, doc_kind, MAX_META_BYTES) {
            Ok(bytes) => Ok(Some(deserialize(&bytes, doc_kind)?)),
            Err(SessionStoreError::Io { source, .. })
                if source.kind() == io::ErrorKind::NotFound =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub fn clear_session_doc_json(&self, id: &str, doc_kind: &str) {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
                let _ = store.delete_session_doc(id, doc_kind);
            }
            return;
        }
        if let Ok(path) = self.path_for(id, &format!("{doc_kind}.json")) {
            let _ = fs::remove_file(path);
        }
    }

    pub fn save_pending_permission(
        &self,
        id: &str,
        pending: &PendingPermission,
    ) -> SessionResult<()> {
        let bytes = serialize_bounded(pending, "pending permission", MAX_META_BYTES)?;
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            return store
                .save_session_doc(id, "pending_permission", &bytes)
                .map_err(|e| io_at(&data_dir, e));
        }
        atomic_write(&self.pending_permission_path(id)?, &bytes)
    }

    pub fn load_pending_permission(&self, id: &str) -> SessionResult<Option<PendingPermission>> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            let Some(bytes) = store
                .load_session_doc(id, "pending_permission")
                .map_err(|e| io_at(&data_dir, e))?
            else {
                return Ok(None);
            };
            ensure_size("pending permission", bytes.len(), MAX_META_BYTES)?;
            let pending: PendingPermission = deserialize(&bytes, "pending permission")?;
            return Ok(Some(pending));
        }
        let path = self.pending_permission_path(id)?;
        match read_regular_file_bounded(&path, "pending permission", MAX_META_BYTES) {
            Ok(bytes) => {
                let pending: PendingPermission = deserialize(&bytes, "pending permission")?;
                Ok(Some(pending))
            }
            Err(SessionStoreError::Io { source, .. })
                if source.kind() == io::ErrorKind::NotFound =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub fn clear_pending_permission(&self, id: &str) {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
                let _ = store.delete_session_doc(id, "pending_permission");
            }
            return;
        }
        if let Ok(path) = self.pending_permission_path(id) {
            let _ = fs::remove_file(path);
        }
    }

    pub fn find_manager_for_session(id: &str) -> Option<Self> {
        let scan = Self::scan_all();
        let entry = scan.entries.iter().find(|e| e.id == id)?;
        Some(Self::for_project(&entry.working_dir))
    }

    pub fn load_pending_permission_any_project(id: &str) -> Option<PendingPermission> {
        let manager = Self::find_manager_for_session(id)?;
        manager.load_pending_permission(id).ok().flatten()
    }

    pub fn clear_pending_permission_any_project(id: &str) {
        if let Some(manager) = Self::find_manager_for_session(id) {
            manager.clear_pending_permission(id);
        }
    }

    pub(crate) fn mark_inflight_not_replayable(&self, id: &str) -> SessionResult<()> {
        let Some(mut checkpoint) = self.load_inflight_snapshot(id)? else {
            return Ok(());
        };
        if checkpoint.replay_safe {
            checkpoint.replay_safe = false;
            #[cfg(feature = "codeintel")]
            if let Ok(blobs) = super::blob_store::GlobalBlobStore::for_sessions_root(&self.root) {
                let dehydrated = blobs.dehydrate_messages_images(&checkpoint.snapshot.messages);
                if let std::borrow::Cow::Owned(msgs) = dehydrated {
                    checkpoint.snapshot.messages = msgs;
                }
                blobs.record_image_refs_from_messages("session", id, &checkpoint.snapshot.messages);
            }
            let bytes = serialize_bounded(&checkpoint, "inflight snapshot", MAX_SNAPSHOT_BYTES)?;
            #[cfg(feature = "codeintel")]
            if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root)
            {
                let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                    .map_err(|e| io_at(&data_dir, e))?;
                return store
                    .save_session_doc(id, "snapshot_inflight", &bytes)
                    .map_err(|e| io_at(&data_dir, e));
            }
            atomic_write(&self.inflight_path(id)?, &bytes)?;
        }
        Ok(())
    }

    /// Whether `id` has a well-formed inflight checkpoint.
    ///
    /// This is a read-only driver/catalog projection seam. It does not imply the
    /// checkpoint is replay-safe: once model processing starts, the checkpoint
    /// remains useful evidence that a zero-count session has accepted work even
    /// though automatic replay may be disabled.
    pub fn has_valid_inflight_snapshot(&self, id: &str) -> bool {
        #[cfg(feature = "codeintel")]
        if super::sqlite_engine::sqlite_context_for_bucket(&self.root).is_some() {
            let key = (self.root.clone(), id.to_string());
            let now = std::time::Instant::now();
            if let Some(&(valid, cached_at)) = inflight_validity_cache()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&key)
            {
                if now.duration_since(cached_at) < INFLIGHT_CACHE_TTL {
                    return valid;
                }
            }
            let epoch = inflight_cache_epoch().load(std::sync::atomic::Ordering::Acquire);
            let indexed = super::sqlite_engine::sqlite_context_for_bucket(&self.root).and_then(
                |(data_dir, _)| {
                    super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                        .ok()
                        .and_then(|store| {
                            store
                                .has_inflight_snapshot_indexed(id)
                                .ok()
                                .map(|present| (store, present))
                        })
                },
            );
            let valid = match indexed {
                Some((_, false)) => false,
                Some((store, true)) => match self.load_inflight_snapshot(id) {
                    Ok(Some(_)) => true,
                    Ok(None) => {
                        // Self-heal stale index entries left by rare concurrent backfill/delete races.
                        let _ = store.set_inflight_snapshot_marker(id, false);
                        false
                    }
                    Err(_) => false,
                },
                None => matches!(self.load_inflight_snapshot(id), Ok(Some(_))),
            };
            if inflight_cache_epoch().load(std::sync::atomic::Ordering::Acquire) == epoch {
                let mut cache = inflight_validity_cache()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if cache.len() >= INFLIGHT_CACHE_MAX_ENTRIES {
                    cache.clear();
                }
                cache.insert(key, (valid, std::time::Instant::now()));
            }
            return valid;
        }
        matches!(self.load_inflight_snapshot(id), Ok(Some(_)))
    }

    /// Overlay an inflight checkpoint that extends the canonical conversation
    /// onto a catalog/display load.
    ///
    /// The display view may carry extra leading sacred-floor context (system /
    /// synthetic instruction blocks) that the staged first-user canonical snapshot
    /// does not; [`snapshot_extends_display_prefix`] accepts that shape. Canonical
    /// on-disk aggregate is unchanged. Used when a turn is parked (approval card)
    /// or has not yet reached `turn_complete` (error diagnostic is committed
    /// through that path; this covers the in-progress round).
    pub fn overlay_inflight_for_display(&self, id: &str, loaded: &mut LoadedSession) {
        let Ok(Some(checkpoint)) = self.load_inflight_snapshot(id) else {
            return;
        };
        // 回合内触发压缩后，inflight 快照消息数会短于 canonical 且不再是前缀扩展，
        // 若不按单调 cache_epoch/计数器 + 压缩锚点放行，停止或崩溃重进后会退回旧快照并丢失压缩后尾巴。
        let post_compaction = checkpoint.snapshot.cache_epoch > loaded.snapshot.cache_epoch
            && checkpoint.snapshot.turn_counter >= loaded.snapshot.turn_counter
            && checkpoint.snapshot.request_counter >= loaded.snapshot.request_counter
            && checkpoint.snapshot.messages.iter().any(|m| {
                m.role == Role::User
                    && m.synthetic
                    && crate::compaction::is_compaction_anchor_text(&m.text)
            });
        if !post_compaction
            && !snapshot_extends_display_prefix(&loaded.snapshot, &checkpoint.snapshot)
        {
            return;
        }
        if post_compaction || checkpoint.snapshot.messages.len() > loaded.snapshot.messages.len() {
            loaded.snapshot = checkpoint.snapshot;
        }
    }

    /// Test-only raw existence check used by cleanup/failure-path assertions.
    #[cfg(test)]
    pub(crate) fn has_inflight_snapshot(&self, id: &str) -> bool {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
                return store
                    .stat_session_doc(id, "snapshot_inflight")
                    .ok()
                    .flatten()
                    .is_some();
            }
        }
        self.inflight_path(id).map(|p| p.exists()).unwrap_or(false)
    }

    /// Load a native session for runtime resume and recover an in-progress round
    /// when a prior process died before reaching `turn_complete`.
    ///
    /// Recovery requires the active runtime lease and only accepts an inflight
    /// snapshot that is a prefix extension of the canonical messages:
    /// - replay-safe + exactly one extra real user message → return that prompt
    ///   to replay (canonical history unchanged);
    /// - any other prefix extension (assistant text, dangling tool calls from an
    ///   approval card, diagnostics) → overlay inflight, backfill unpaired tools,
    ///   and do not replay.
    /// Stale / diverging checkpoints are discarded. General readers continue to
    /// use [`Self::load_native_session`] for the committed aggregate, and
    /// [`Self::overlay_inflight_for_display`] for catalog/history views.
    pub fn load_native_session_for_resume(
        &self,
        lease: &SessionLease,
    ) -> SessionResult<(LoadedSession, Option<Message>)> {
        self.validate_active_lease(lease)?;
        let mut loaded = self.load_native_session(lease.id())?;
        let inflight = match self.load_inflight_snapshot(lease.id()) {
            Ok(Some(checkpoint)) => checkpoint,
            Ok(None) => return Ok((loaded, None)),
            Err(error) => {
                eprintln!(
                    "[SessionManager] ignoring unreadable inflight snapshot for {}: {error}",
                    lease.id()
                );
                self.clear_inflight_snapshot(lease.id());
                return Ok((loaded, None));
            }
        };
        if !snapshot_extends_prefix(&loaded.snapshot, &inflight.snapshot) {
            self.clear_inflight_snapshot(lease.id());
            return Ok((loaded, None));
        }
        let extra = inflight
            .snapshot
            .messages
            .len()
            .saturating_sub(loaded.snapshot.messages.len());
        if extra == 0 {
            return Ok((loaded, None));
        }
        let replay_user = inflight.replay_safe
            && extra == 1
            && inflight.snapshot.messages.last().is_some_and(|message| {
                message.role == jeikcode_kernel::message::Role::User
                    && !message.synthetic
                    && message.internal_origin.is_none()
                    && message.tool_calls.is_empty()
            });
        if replay_user {
            return Ok((loaded, inflight.snapshot.messages.last().cloned()));
        }
        let mut convo = Conversation {
            messages: inflight.snapshot.messages,
            cache_epoch: inflight.snapshot.cache_epoch,
            compaction_baseline_tokens: inflight.snapshot.compaction_baseline_tokens,
        };
        let has_pending = self
            .load_pending_permission(lease.id())
            .map(|p| p.is_some())
            .unwrap_or(false);
        if !has_pending {
            convo.backfill_interrupted_tool_results();
        }
        loaded.snapshot.messages = convo.messages;
        loaded.snapshot.cache_epoch = convo.cache_epoch;
        loaded.snapshot.compaction_baseline_tokens = convo.compaction_baseline_tokens;
        loaded.snapshot.turn_counter = inflight.snapshot.turn_counter;
        loaded.snapshot.request_counter = inflight.snapshot.request_counter;
        Ok((loaded, None))
    }

    /// Read a historical core session under the same no-follow and size bounds as
    /// catalog discovery. Parsing stays in the daemon compatibility layer.
    pub fn read_legacy_bytes(&self, id: &str) -> SessionResult<Vec<u8>> {
        read_regular_file_bounded(
            &self.legacy_path(id)?,
            "legacy session",
            MAX_LEGACY_SESSION_BYTES,
        )
    }

    pub(crate) fn path_for(&self, id: &str, extension: &str) -> SessionResult<PathBuf> {
        validate_session_id(id)?;
        Ok(self.root.join(format!("{id}.{extension}")))
    }

    /// Try to become the sole active runtime for `id`. Contention is reported
    /// immediately as [`SessionStoreError::SessionInUse`]; this never waits.
    pub fn acquire_lease(&self, id: &str) -> SessionResult<SessionLease> {
        validate_session_id(id)?;
        let path = self.lease_path(id)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| io_at(parent, error))?;
        }
        reject_existing_non_regular(&path)?;
        let file = open_lock_file(&path)?;
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(SessionLease {
                inner: Arc::new(SessionLeaseInner {
                    id: id.to_string(),
                    path,
                    file,
                }),
            }),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                Err(SessionStoreError::SessionInUse {
                    id: id.to_string(),
                    path,
                })
            }
            // Windows reports lock contention as ERROR_LOCK_VIOLATION (33) rather than
            // WouldBlock (LockFileEx fails with ERROR_LOCK_VIOLATION while another handle
            // holds the byte range). Map it to the SAME SessionInUse so a second runtime
            // binding a session fails with the intended error on every platform — raw
            // os error 33 was leaking through as `Io` and broke the runtime/parts lease
            // tests (unexpected lease error / kind() != WouldBlock / ReconfigureFailed).
            #[cfg(windows)]
            Err(error) if error.raw_os_error() == Some(33) => {
                Err(SessionStoreError::SessionInUse {
                    id: id.to_string(),
                    path,
                })
            }
            Err(error) => Err(io_at(&path, error)),
        }
    }

    /// Persist the working-set snapshot (atomic). Overwrites every turn.
    pub fn save_snapshot(&self, id: &str, snap: &SessionSnapshot) -> SessionResult<()> {
        validate_snapshot(snap)?;
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            return self.with_meta_lock(id, || {
                self.ensure_native_writable(id, "save snapshot")?;
                let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                    .map_err(|e| io_at(&data_dir, e))?;
                store
                    .save_context_snapshot(id, snap)
                    .map_err(|e| io_at(&data_dir, e))?;
                self.persist_todo_board(id)
            });
        }
        #[cfg(feature = "codeintel")]
        let bytes = {
            let mut owned_snap = None;
            if let Ok(blobs) = super::blob_store::GlobalBlobStore::for_sessions_root(&self.root) {
                if let std::borrow::Cow::Owned(msgs) =
                    blobs.dehydrate_messages_images(&snap.messages)
                {
                    let mut cloned = snap.clone();
                    cloned.messages = msgs;
                    owned_snap = Some(cloned);
                }
                let slice = owned_snap
                    .as_ref()
                    .map(|s| s.messages.as_slice())
                    .unwrap_or(&snap.messages);
                blobs.record_image_refs_from_messages("session", id, slice);
            }
            serialize_bounded(
                owned_snap.as_ref().unwrap_or(snap),
                "snapshot",
                MAX_SNAPSHOT_BYTES,
            )?
        };
        #[cfg(not(feature = "codeintel"))]
        let bytes = serialize_bounded(snap, "snapshot", MAX_SNAPSHOT_BYTES)?;
        self.with_meta_lock(id, || {
            self.ensure_native_writable(id, "save snapshot")?;
            atomic_write(&self.snapshot_path(id)?, &bytes)?;
            self.persist_todo_board(id)
        })
    }

    pub fn load_snapshot(&self, id: &str) -> SessionResult<SessionSnapshot> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            let snapshot = store
                .load_context_snapshot(id)
                .map_err(|e| io_at(&data_dir, e))?
                .ok_or_else(|| SessionStoreError::NotFound {
                    path: self.snapshot_path(id).unwrap_or_else(|_| data_dir.clone()),
                })?;
            validate_snapshot(&snapshot)?;
            self.restore_todo_board_with_messages(id, Some(&snapshot.messages));
            return Ok(snapshot);
        }
        let bytes =
            read_regular_file_bounded(&self.snapshot_path(id)?, "snapshot", MAX_SNAPSHOT_BYTES)?;
        let mut snapshot: SessionSnapshot = deserialize(&bytes, "snapshot")?;
        #[cfg(feature = "codeintel")]
        if let Ok(blobs) = super::blob_store::GlobalBlobStore::for_sessions_root(&self.root) {
            blobs.hydrate_messages_images(&mut snapshot.messages);
        }
        validate_snapshot(&snapshot)?;
        self.restore_todo_board_with_messages(id, Some(&snapshot.messages));
        Ok(snapshot)
    }

    pub fn write_meta(&self, meta: &SessionMeta) -> SessionResult<()> {
        self.with_meta_lock(&meta.id, || {
            match self.read_meta(&meta.id) {
                Ok(existing) if existing.owner != meta.owner => {
                    return Err(SessionStoreError::OwnershipConflict {
                        id: meta.id.clone(),
                        owner: existing.owner,
                        operation: "change storage owner outside importer commit",
                    });
                }
                Ok(existing) if existing.owner == StorageOwner::Legacy => {
                    return Err(SessionStoreError::OwnershipConflict {
                        id: meta.id.clone(),
                        owner: existing.owner,
                        operation: "write native metadata",
                    });
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            self.write_meta_unlocked(meta)
        })
    }

    fn write_meta_unlocked(&self, meta: &SessionMeta) -> SessionResult<()> {
        validate_meta(meta)?;
        let bytes = serialize_pretty_bounded(meta, "session meta", MAX_META_BYTES)?;
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, bucket)) =
            super::sqlite_engine::sqlite_context_for_bucket(&self.root)
        {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            let json = std::str::from_utf8(&bytes).map_err(|e| SessionStoreError::Corrupt {
                kind: "session meta",
                message: e.to_string(),
            })?;
            let shard_id = store.engine().shard_idx(&meta.id);
            let summary = sqlite_summary_from_meta(meta, &bucket, shard_id);
            store
                .upsert_raw_meta_json(
                    &summary,
                    json,
                    meta.protocol_key.as_deref(),
                    meta.parent_call_id.as_deref(),
                    meta.preferred_model.as_deref(),
                    meta.approval_mode.as_deref(),
                )
                .map_err(|e| io_at(&data_dir, e))?;
            invalidate_catalog_cache_for_bucket(&self.root);
            return Ok(());
        }
        atomic_write(&self.meta_path(&meta.id)?, &bytes)?;
        invalidate_catalog_cache_for_bucket(&self.root);
        Ok(())
    }

    /// Atomically mutate an existing meta across threads and processes. The advisory
    /// lock covers the whole read-modify-write sequence; `write_meta` alone only
    /// serializes complete replacements and must not be used with a stale prior read.
    pub fn update_meta<T>(
        &self,
        id: &str,
        update: impl FnOnce(&mut SessionMeta) -> T,
    ) -> SessionResult<T> {
        self.with_meta_lock(id, || {
            let mut meta = self.read_meta(id)?;
            if meta.owner == StorageOwner::Legacy {
                return Err(SessionStoreError::OwnershipConflict {
                    id: id.to_string(),
                    owner: StorageOwner::Legacy,
                    operation: "update native metadata",
                });
            }
            let original_owner = meta.owner.clone();
            let result = update(&mut meta);
            ensure_meta_id(id, &meta)?;
            if meta.owner != original_owner {
                return Err(SessionStoreError::OwnershipConflict {
                    id: id.to_string(),
                    owner: meta.owner,
                    operation: "change storage owner through metadata update",
                });
            }
            self.write_meta_unlocked(&meta)?;
            Ok(result)
        })
    }

    pub(crate) fn update_meta_or_insert(
        &self,
        id: &str,
        new_meta: SessionMeta,
        update: impl FnOnce(&mut SessionMeta),
    ) -> SessionResult<()> {
        self.with_meta_lock(id, || {
            let mut meta = match self.read_meta(id) {
                Ok(meta) => meta,
                Err(error) if error.kind() == io::ErrorKind::NotFound => new_meta,
                Err(error) => return Err(error),
            };
            if meta.owner == StorageOwner::Legacy {
                return Err(SessionStoreError::OwnershipConflict {
                    id: id.to_string(),
                    owner: StorageOwner::Legacy,
                    operation: "update native metadata",
                });
            }
            update(&mut meta);
            ensure_meta_id(id, &meta)?;
            self.write_meta_unlocked(&meta)
        })
    }

    fn display_lock_path(&self, id: &str) -> SessionResult<PathBuf> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, bucket)) =
            super::sqlite_engine::sqlite_context_for_bucket(&self.root)
        {
            validate_session_id(id)?;
            return Ok(super::sqlite_engine::sqlite_lock_path(
                &data_dir,
                &bucket,
                id,
                "display.lock",
            ));
        }
        self.path_for(id, "display.lock")
    }

    /// Serialize v4 display-log mutations. The display log has its own lock so a
    /// turn-complete append and a display-only insert cannot read-modify-write
    /// the same file concurrently. Lock order is always meta -> display.
    pub(crate) fn with_display_lock<T>(
        &self,
        id: &str,
        operation: impl FnOnce() -> SessionResult<T>,
    ) -> SessionResult<T> {
        validate_session_id(id)?;
        let lock_path = self.display_lock_path(id)?;
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent).map_err(|e| io_at(parent, e))?;
        }
        reject_existing_non_regular(&lock_path)?;
        let lock = open_lock_file(&lock_path)?;
        fs2::FileExt::lock_exclusive(&lock).map_err(|e| io_at(&lock_path, e))?;
        operation()
    }

    fn with_meta_lock<T>(
        &self,
        id: &str,
        operation: impl FnOnce() -> SessionResult<T>,
    ) -> SessionResult<T> {
        validate_session_id(id)?;
        let lock_path = self.meta_lock_path(id)?;
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent).map_err(|e| io_at(parent, e))?;
        }
        reject_existing_non_regular(&lock_path)?;
        let lock = open_lock_file(&lock_path)?;
        fs2::FileExt::lock_exclusive(&lock).map_err(|e| io_at(&lock_path, e))?;
        operation()
    }

    fn commit_atomic_write(
        &self,
        _artifact: CommitArtifact,
        path: &Path,
        bytes: &[u8],
    ) -> SessionResult<()> {
        #[cfg(test)]
        {
            self.commit_write_log.lock().unwrap().push(_artifact);
            if self.take_commit_write_fault(_artifact, CommitFaultTiming::BeforeReplace) {
                return Err(io_at(
                    path,
                    io::Error::other("injected commit failure before replacement"),
                ));
            }
        }
        atomic_write(path, bytes)?;
        #[cfg(test)]
        if self.take_commit_write_fault(_artifact, CommitFaultTiming::AfterReplace) {
            return Err(io_at(
                path,
                io::Error::other("injected commit failure after replacement"),
            ));
        }
        Ok(())
    }

    fn commit_replacements_with_rollback(
        &self,
        id: &str,
        replacements: &[CommitReplacement],
    ) -> SessionResult<()> {
        let mut attempted = Vec::with_capacity(replacements.len());
        for (index, replacement) in replacements.iter().enumerate() {
            attempted.push(index);
            if let Err(commit_error) = self.commit_atomic_write(
                replacement.artifact,
                &replacement.path,
                &replacement.after,
            ) {
                let mut rollback_errors = Vec::new();
                // Restore the catalog-visible metadata commit point first, then
                // unwind sidecars in reverse publication order.
                for attempted_index in attempted.into_iter().rev() {
                    let attempted_replacement = &replacements[attempted_index];
                    let rollback = match attempted_replacement.before.as_deref() {
                        Some(before) => self.commit_atomic_write(
                            attempted_replacement.artifact,
                            &attempted_replacement.path,
                            before,
                        ),
                        None => self.commit_atomic_remove(
                            attempted_replacement.artifact,
                            &attempted_replacement.path,
                        ),
                    };
                    if let Err(rollback_error) = rollback {
                        rollback_errors.push(format!(
                            "{}: {rollback_error}",
                            attempted_replacement.path.display()
                        ));
                    }
                }
                if rollback_errors.is_empty() {
                    return Err(commit_error);
                }
                return Err(SessionStoreError::UncertainCommit {
                    id: id.to_string(),
                    commit_error: commit_error.to_string(),
                    rollback_errors,
                });
            }
        }
        invalidate_catalog_cache_for_bucket(&self.root);
        Ok(())
    }

    fn commit_atomic_remove(&self, _artifact: CommitArtifact, path: &Path) -> SessionResult<()> {
        #[cfg(test)]
        {
            self.commit_write_log.lock().unwrap().push(_artifact);
            if self.take_commit_write_fault(_artifact, CommitFaultTiming::BeforeReplace) {
                return Err(io_at(
                    path,
                    io::Error::other("injected commit failure before removal"),
                ));
            }
        }
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(io_at(path, error)),
        }
        #[cfg(unix)]
        if let Some(parent) = path.parent() {
            File::open(parent)
                .and_then(|directory| directory.sync_all())
                .map_err(|error| io_at(parent, error))?;
        }
        #[cfg(test)]
        if self.take_commit_write_fault(_artifact, CommitFaultTiming::AfterReplace) {
            return Err(io_at(
                path,
                io::Error::other("injected commit failure after removal"),
            ));
        }
        Ok(())
    }

    #[cfg(feature = "codeintel")]
    fn commit_sqlite_aggregate(
        &self,
        data_dir: &Path,
        bucket: &str,
        meta: &SessionMeta,
        meta_bytes: &[u8],
        snapshot: Option<&SessionSnapshot>,
        presentation_bytes: Option<&[u8]>,
    ) -> SessionResult<()> {
        let store = super::sqlite_repo::SqliteSessionStore::open_shared(data_dir)
            .map_err(|e| io_at(data_dir, e))?;
        let json = std::str::from_utf8(meta_bytes).map_err(|e| SessionStoreError::Corrupt {
            kind: "session meta",
            message: e.to_string(),
        })?;
        let shard_id = store.engine().shard_idx(&meta.id);
        let summary = sqlite_summary_from_meta(meta, bucket, shard_id);
        store
            .commit_session_aggregate(
                &summary,
                json,
                meta.protocol_key.as_deref(),
                meta.parent_call_id.as_deref(),
                meta.preferred_model.as_deref(),
                meta.approval_mode.as_deref(),
                snapshot,
                presentation_bytes,
            )
            .map_err(|e| io_at(data_dir, e))?;
        invalidate_catalog_cache_for_bucket(&self.root);
        Ok(())
    }

    fn read_snapshot_artifact(&self, id: &str) -> SessionResult<(SessionSnapshot, Vec<u8>)> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            let snapshot = store
                .load_context_snapshot(id)
                .map_err(|e| io_at(&data_dir, e))?
                .ok_or_else(|| SessionStoreError::NotFound {
                    path: self.snapshot_path(id).unwrap_or_else(|_| data_dir.clone()),
                })?;
            validate_snapshot(&snapshot)?;
            let bytes = serialize_bounded(&snapshot, "snapshot", MAX_SNAPSHOT_BYTES)?;
            return Ok((snapshot, bytes));
        }
        let bytes =
            read_regular_file_bounded(&self.snapshot_path(id)?, "snapshot", MAX_SNAPSHOT_BYTES)?;
        let snapshot: SessionSnapshot = deserialize(&bytes, "snapshot")?;
        validate_snapshot(&snapshot)?;
        Ok((snapshot, bytes))
    }

    fn read_optional_snapshot_artifact(
        &self,
        id: &str,
    ) -> SessionResult<Option<(SessionSnapshot, Vec<u8>)>> {
        match self.read_snapshot_artifact(id) {
            Ok(artifact) => Ok(Some(artifact)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn read_presentation_artifact(&self, id: &str) -> SessionResult<(PresentationFile, Vec<u8>)> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            if let Some(bytes) = store
                .load_session_doc(id, "presentation")
                .map_err(|e| io_at(&data_dir, e))?
            {
                ensure_size("presentation", bytes.len(), MAX_PRESENTATION_BYTES)?;
                let presentation: PresentationFile = deserialize(&bytes, "presentation")?;
                presentation.validate()?;
                return Ok((presentation, bytes));
            }
            if store
                .stat_session_meta(id)
                .map_err(|e| io_at(&data_dir, e))?
                .is_some()
            {
                // Migrated sessions missing `.ui.json` resume cleanly with an empty presentation.
                let presentation = PresentationFile::default();
                let bytes = serialize_pretty_bounded(
                    &presentation,
                    "presentation",
                    MAX_PRESENTATION_BYTES,
                )?;
                return Ok((presentation, bytes));
            }
            return Err(SessionStoreError::NotFound {
                path: self
                    .presentation_path(id)
                    .unwrap_or_else(|_| data_dir.clone()),
            });
        }
        let bytes = read_regular_file_bounded(
            &self.presentation_path(id)?,
            "presentation",
            MAX_PRESENTATION_BYTES,
        )?;
        let presentation: PresentationFile = deserialize(&bytes, "presentation")?;
        presentation.validate()?;
        Ok((presentation, bytes))
    }

    fn read_optional_presentation_artifact(
        &self,
        id: &str,
    ) -> SessionResult<Option<(PresentationFile, Vec<u8>)>> {
        match self.read_presentation_artifact(id) {
            Ok(artifact) => Ok(Some(artifact)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn read_meta_artifact(&self, id: &str) -> SessionResult<(SessionMeta, Vec<u8>)> {
        #[cfg(feature = "codeintel")]
        let bytes = if let Some((data_dir, _)) =
            super::sqlite_engine::sqlite_context_for_bucket(&self.root)
        {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            let json = store
                .load_raw_meta_json(id)
                .map_err(|e| io_at(&data_dir, e))?
                .ok_or_else(|| SessionStoreError::NotFound {
                    path: self.meta_path(id).unwrap_or_else(|_| data_dir.clone()),
                })?;
            ensure_size("session meta", json.len(), MAX_META_BYTES)?;
            json.into_bytes()
        } else {
            read_regular_file_bounded(&self.meta_path(id)?, "session meta", MAX_META_BYTES)?
        };
        #[cfg(not(feature = "codeintel"))]
        let bytes =
            read_regular_file_bounded(&self.meta_path(id)?, "session meta", MAX_META_BYTES)?;
        let meta: SessionMeta = deserialize(&bytes, "session meta")?;
        if meta.v > META_VERSION {
            return Err(SessionStoreError::FutureSchema {
                kind: "session meta",
                found: meta.v,
                supported: META_VERSION,
            });
        }
        validate_meta(&meta)?;
        ensure_meta_id(id, &meta)?;
        #[cfg(test)]
        if let Some(pause) = self.meta_read_pause.lock().unwrap().take() {
            pause.entered.wait();
            pause.resume.wait();
        }
        Ok((meta, bytes))
    }

    fn read_optional_meta_artifact(
        &self,
        id: &str,
    ) -> SessionResult<Option<(SessionMeta, Vec<u8>)>> {
        match self.read_meta_artifact(id) {
            Ok(artifact) => Ok(Some(artifact)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    #[cfg(test)]
    fn take_commit_write_fault(&self, artifact: CommitArtifact, timing: CommitFaultTiming) -> bool {
        let mut faults = self.commit_write_faults.lock().unwrap();
        if faults
            .front()
            .is_some_and(|fault| fault.artifact == artifact && fault.timing == timing)
        {
            faults.pop_front();
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    fn fail_commit_write(&self, artifact: CommitArtifact, timing: CommitFaultTiming) {
        self.commit_write_faults
            .lock()
            .unwrap()
            .push_back(CommitWriteFault { artifact, timing });
    }

    #[cfg(test)]
    fn take_commit_write_log(&self) -> Vec<CommitArtifact> {
        std::mem::take(&mut *self.commit_write_log.lock().unwrap())
    }

    pub fn read_meta(&self, id: &str) -> SessionResult<SessionMeta> {
        #[cfg(feature = "codeintel")]
        let bytes = if let Some((data_dir, _)) =
            super::sqlite_engine::sqlite_context_for_bucket(&self.root)
        {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            let json = store
                .load_raw_meta_json(id)
                .map_err(|e| io_at(&data_dir, e))?
                .ok_or_else(|| SessionStoreError::NotFound {
                    path: self.meta_path(id).unwrap_or_else(|_| data_dir.clone()),
                })?;
            ensure_size("session meta", json.len(), MAX_META_BYTES)?;
            json.into_bytes()
        } else {
            read_regular_file_bounded(&self.meta_path(id)?, "session meta", MAX_META_BYTES)?
        };
        #[cfg(not(feature = "codeintel"))]
        let bytes =
            read_regular_file_bounded(&self.meta_path(id)?, "session meta", MAX_META_BYTES)?;
        let meta: SessionMeta = deserialize(&bytes, "session meta")?;
        // The forward-compat seam, READER-ENFORCED (same rule as the kernel's
        // SNAPSHOT_VERSION check): a file from a future breaking schema may still
        // deserialize under this layout — refuse rather than silently misinterpret.
        if meta.v > META_VERSION {
            return Err(SessionStoreError::FutureSchema {
                kind: "session meta",
                found: meta.v,
                supported: META_VERSION,
            });
        }
        validate_meta(&meta)?;
        if meta.id != id {
            return Err(SessionStoreError::Corrupt {
                kind: "session meta",
                message: format!("file id {id:?} does not match stored id {:?}", meta.id),
            });
        }
        #[cfg(test)]
        if let Some(pause) = self.meta_read_pause.lock().unwrap().take() {
            pause.entered.wait();
            pause.resume.wait();
        }
        Ok(meta)
    }

    pub fn write_presentation(
        &self,
        id: &str,
        presentation: &PresentationFile,
    ) -> SessionResult<()> {
        self.with_meta_lock(id, || {
            self.ensure_native_writable(id, "write presentation")?;
            self.write_presentation_unlocked(id, presentation)
        })
    }

    fn write_presentation_unlocked(
        &self,
        id: &str,
        presentation: &PresentationFile,
    ) -> SessionResult<()> {
        presentation.validate()?;
        let bytes = serialize_pretty_bounded(presentation, "presentation", MAX_PRESENTATION_BYTES)?;
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            return store
                .save_session_doc(id, "presentation", &bytes)
                .map_err(|e| io_at(&data_dir, e));
        }
        atomic_write(&self.presentation_path(id)?, &bytes)
    }

    pub fn read_presentation(&self, id: &str) -> SessionResult<PresentationFile> {
        #[cfg(feature = "codeintel")]
        let bytes = if let Some((data_dir, _)) =
            super::sqlite_engine::sqlite_context_for_bucket(&self.root)
        {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            if let Some(bytes) = store
                .load_session_doc(id, "presentation")
                .map_err(|e| io_at(&data_dir, e))?
            {
                ensure_size("presentation", bytes.len(), MAX_PRESENTATION_BYTES)?;
                bytes
            } else if store
                .stat_session_meta(id)
                .map_err(|e| io_at(&data_dir, e))?
                .is_some()
            {
                return Ok(PresentationFile::default());
            } else {
                return Err(SessionStoreError::NotFound {
                    path: self
                        .presentation_path(id)
                        .unwrap_or_else(|_| data_dir.clone()),
                });
            }
        } else {
            read_regular_file_bounded(
                &self.presentation_path(id)?,
                "presentation",
                MAX_PRESENTATION_BYTES,
            )?
        };
        #[cfg(not(feature = "codeintel"))]
        let bytes = read_regular_file_bounded(
            &self.presentation_path(id)?,
            "presentation",
            MAX_PRESENTATION_BYTES,
        )?;
        let presentation: PresentationFile = deserialize(&bytes, "presentation")?;
        presentation.validate()?;
        Ok(presentation)
    }

    /// Load the complete authoritative native state. A legacy/unconfirmed owner or
    /// any missing artifact is an explicit error; callers must cut over through the
    /// importer instead of manufacturing defaults.
    pub fn load_native_session(&self, id: &str) -> SessionResult<LoadedSession> {
        self.with_meta_lock(id, || self.load_native_session_unlocked(id))
    }

    fn load_native_session_unlocked(&self, id: &str) -> SessionResult<LoadedSession> {
        let meta = self.read_meta(id)?;
        if meta.owner != StorageOwner::Native {
            return Err(SessionStoreError::OwnershipConflict {
                id: id.to_string(),
                owner: meta.owner,
                operation: "load native session",
            });
        }
        let snapshot = self.load_snapshot(id)?;
        let presentation = self.read_presentation(id)?;
        Ok(LoadedSession {
            meta,
            snapshot,
            presentation,
        })
    }

    /// Inspect or explicitly repair the one safe incomplete-native state: valid
    /// native metadata and snapshot with an absent presentation sidecar.
    ///
    /// Existing presentation bytes are never replaced. The caller must hold the
    /// active session lease so a runtime cannot publish a concurrent aggregate.
    pub fn repair_missing_presentation(
        &self,
        lease: &SessionLease,
        apply: bool,
    ) -> SessionResult<NativeSessionRepairOutcome> {
        self.validate_active_lease(lease)?;
        self.with_meta_lock(lease.id(), || {
            let id = lease.id();
            let meta = self.read_meta(id)?;
            if meta.owner != StorageOwner::Native {
                return Err(SessionStoreError::OwnershipConflict {
                    id: id.to_string(),
                    owner: meta.owner,
                    operation: "repair missing presentation",
                });
            }
            let snapshot = self.load_snapshot(id)?;
            let presentation_path = self.presentation_path(id)?;
            match self.read_presentation(id) {
                Ok(presentation) => Ok(NativeSessionRepairOutcome::Healthy(LoadedSession {
                    meta,
                    snapshot,
                    presentation,
                })),
                Err(SessionStoreError::NotFound { path }) if path == presentation_path => {
                    if !apply {
                        return Ok(NativeSessionRepairOutcome::RepairableMissingPresentation {
                            meta,
                            snapshot,
                        });
                    }
                    let mut updated_meta = meta;
                    updated_meta.mutation_revision =
                        updated_meta.mutation_revision.saturating_add(1);
                    self.write_presentation_unlocked(id, &PresentationFile::default())?;
                    self.write_meta_unlocked(&updated_meta)?;
                    self.load_native_session_unlocked(id)
                        .map(NativeSessionRepairOutcome::Repaired)
                }
                Err(error) => Err(error),
            }
        })
    }

    /// Clone one complete committed native aggregate under a new identity.
    ///
    /// The source may be owned by another active runtime: readers take the
    /// short-lived metadata lock and observe one committed aggregate, while the
    /// source runtime keeps its independent lifetime lease. The destination is
    /// published under a new exclusive lease and returned to the caller for
    /// direct transfer into its runtime.
    pub fn fork_native_session(
        &self,
        source_id: &str,
        destination_id: &str,
        now_ms: i64,
    ) -> SessionResult<(LoadedSession, SessionLease)> {
        self.fork_native_session_at(source_id, destination_id, None, now_ms)
    }

    /// Clone a committed native aggregate under a new identity, optionally
    /// truncating the message history to the first `target_message_count`
    /// messages to support conversation branching.
    pub fn fork_native_session_at(
        &self,
        source_id: &str,
        destination_id: &str,
        target_message_count: Option<usize>,
        now_ms: i64,
    ) -> SessionResult<(LoadedSession, SessionLease)> {
        self.fork_native_session_into(
            self,
            source_id,
            destination_id,
            target_message_count,
            None,
            now_ms,
        )
    }

    /// 跨项目桶克隆原生会话（可截断到前 `target_message_count` 条并替换工作目录及首条提醒中的旧 session ID）。
    pub fn fork_native_session_into(
        &self,
        destination_manager: &SessionManager,
        source_id: &str,
        destination_id: &str,
        target_message_count: Option<usize>,
        target_working_dir: Option<&str>,
        now_ms: i64,
    ) -> SessionResult<(LoadedSession, SessionLease)> {
        self.fork_native_session_with_messages_into(
            destination_manager,
            source_id,
            destination_id,
            None,
            target_message_count,
            target_working_dir,
            now_ms,
        )
    }

    /// 跨项目桶克隆原生会话，支持传入已包含运行期未落盘尾部提问的自定义消息切片。
    #[allow(clippy::too_many_arguments)]
    pub fn fork_native_session_with_messages_into(
        &self,
        destination_manager: &SessionManager,
        source_id: &str,
        destination_id: &str,
        custom_messages: Option<Vec<jeikcode_kernel::message::Message>>,
        target_message_count: Option<usize>,
        target_working_dir: Option<&str>,
        now_ms: i64,
    ) -> SessionResult<(LoadedSession, SessionLease)> {
        self.fork_native_session_with_cut_into(
            destination_manager,
            source_id,
            destination_id,
            custom_messages,
            target_message_count,
            None,
            target_working_dir,
            now_ms,
        )
    }

    /// 跨项目桶克隆原生会话，并支持传入显式展示截断点 `(target_id, inclusive)` 与自定义重构快照消息。
    #[allow(clippy::too_many_arguments)]
    pub fn fork_native_session_with_cut_into(
        &self,
        destination_manager: &SessionManager,
        source_id: &str,
        destination_id: &str,
        custom_messages: Option<Vec<jeikcode_kernel::message::Message>>,
        target_message_count: Option<usize>,
        display_cut_target: Option<(&str, bool)>,
        target_working_dir: Option<&str>,
        now_ms: i64,
    ) -> SessionResult<(LoadedSession, SessionLease)> {
        let mut source = self.load_native_session(source_id)?;
        let source_snapshot_full = source.snapshot.clone();
        self.reap_abandoned_forks(&source);
        let destination_lease = destination_manager.acquire_lease(destination_id)?;
        let is_partial_or_custom = custom_messages.is_some() || target_message_count.is_some();
        let has_custom_messages = custom_messages.is_some();
        if let Some(messages) = custom_messages {
            source.snapshot.messages = messages;
            if let Some(count) = target_message_count {
                let keep = count.min(source.snapshot.messages.len());
                source.snapshot.messages.truncate(keep);
            }
            let (turn_c, req_c) = jeikcode_kernel::message::SessionSnapshot::derive_counters(
                &source.snapshot.messages,
            );
            source.snapshot.turn_counter = turn_c;
            source.snapshot.request_counter = req_c;
            source.snapshot.cache_epoch = source.snapshot.cache_epoch.saturating_add(1);
            source.meta.message_count = u32::try_from(source.snapshot.messages.len()).unwrap_or(0);
            source.meta.turn_count = u32::try_from(turn_c).unwrap_or(0);
        } else if let Some(count) = target_message_count {
            let keep = count.min(source.snapshot.messages.len());
            source.snapshot.messages.truncate(keep);
            let (turn_c, req_c) = jeikcode_kernel::message::SessionSnapshot::derive_counters(
                &source.snapshot.messages,
            );
            source.snapshot.turn_counter = turn_c;
            source.snapshot.request_counter = req_c;
            source.snapshot.cache_epoch = source.snapshot.cache_epoch.saturating_add(1);
            source.meta.message_count = u32::try_from(source.snapshot.messages.len()).unwrap_or(0);
            source.meta.turn_count = u32::try_from(turn_c).unwrap_or(0);
        }
        // 将首次用户请求注入的 `Current session ID: <old>` 替换为新的分叉会话 ID，
        // 同步剥离历史 `\\?\` 前缀并更新系统环境与基线提示词中的当前工作路径，避免沿用旧项目路径或乱码前缀。
        let requested_wd = target_working_dir.map(str::trim).filter(|s| !s.is_empty());
        let cleaned_wd = requested_wd
            .unwrap_or(source.meta.working_dir.as_str())
            .trim();
        let cleaned_wd = crate::pathnorm::strip_verbatim(cleaned_wd).into_owned();
        let effective_wd_display =
            (!cleaned_wd.is_empty()).then(|| crate::pathnorm::to_display(Path::new(&cleaned_wd)));
        let dir_changed = requested_wd.is_some_and(|wd| {
            crate::pathnorm::path_case_key(Path::new(&source.meta.working_dir))
                != crate::pathnorm::path_case_key(Path::new(wd))
        });
        rewrite_fork_context_in_messages(
            &mut source.snapshot.messages,
            source_id,
            destination_id,
            effective_wd_display.as_deref(),
            dir_changed,
        );
        let source_name_was_placeholder =
            SessionMeta::name_needs_fallback(&source.meta.name, source_id);
        let root_id = source
            .meta
            .fork_info
            .as_ref()
            .map(|fork| fork.root_id.clone())
            .unwrap_or_else(|| source_id.to_string());
        let mut meta = source.meta.clone();
        meta.id = destination_id.to_string();
        if !cleaned_wd.is_empty() {
            meta.working_dir = cleaned_wd;
        } else {
            meta.working_dir = crate::pathnorm::strip_verbatim(&meta.working_dir).into_owned();
        }
        meta.name = if source_name_was_placeholder {
            format!("session-{destination_id}")
        } else {
            source.meta.name.clone()
        };
        meta.created_at = now_ms;
        meta.updated_at = now_ms;
        meta.owner = StorageOwner::Native;
        meta.import_info = None;
        meta.fork_info = Some(ForkInfo {
            root_id,
            parent_id: source_id.to_string(),
            forked_at_ms: now_ms,
            base_message_count: source.meta.message_count,
            base_turn_count: source.meta.turn_count,
            independent: false,
        });
        let mut presentation = source.presentation;
        if is_partial_or_custom {
            // 分叉被裁剪过上下文时，必须作废旧估算占用，并按存活快照裁剪/重建 turn_stats，
            // 避免新分叉打开时被源会话后续轮次的 `turn_stats` 误判残缺并走回填抹历史。
            meta.compacted_context_tokens = None;
            if has_custom_messages {
                meta.turn_stats =
                    rebuild_forked_turn_stats(&source.snapshot.messages, &meta.turn_stats);
            } else {
                let keep_len = source.snapshot.messages.len();
                meta.turn_stats
                    .retain(|stat| stat.after_message <= keep_len);
            }
            meta.turn_count = u32::try_from(
                meta.turn_stats
                    .iter()
                    .filter(|s| s.turn_id != 0)
                    .map(|s| s.turn_id)
                    .max()
                    .unwrap_or(meta.turn_stats.len() as u64),
            )
            .unwrap_or(0);
        }
        let mut forked = LoadedSession {
            meta,
            snapshot: source.snapshot,
            presentation: presentation.clone(),
        };
        #[cfg(feature = "codeintel")]
        if super::sqlite_engine::sqlite_context_for_bucket(destination_manager.root()).is_none() {
            let _ = fs::create_dir_all(destination_manager.root());
        }
        #[cfg(not(feature = "codeintel"))]
        let _ = fs::create_dir_all(destination_manager.root());
        let display_cut = match display_cut_target {
            Some((target_id, inclusive)) => super::display::DisplayForkCut::ByMessageId {
                target_id,
                inclusive,
            },
            None => super::display::DisplayForkCut::BySnapshot {
                source_snapshot: &source_snapshot_full,
            },
        };
        let display_last_turn = self
            .copy_display_cut_into(
                destination_manager,
                source_id,
                destination_id,
                display_cut,
                &forked.snapshot,
            )
            .ok()
            .flatten();
        if let Some(d_last) = display_last_turn {
            // 从压缩后首条用户消息或 U1 分叉时 `derive_counters` 可能返 0；
            // 必须以展示日志已有最大 turn_id 保底 `turn_counter`，防止续聊回绕回 turn_id=1 撞车。
            if forked.snapshot.turn_counter < d_last {
                forked.snapshot.turn_counter = d_last;
            }
        }
        let effective_max_turn = display_last_turn
            .unwrap_or(0)
            .max(forked.snapshot.turn_counter);
        if is_partial_or_custom {
            let surviving_turns: BTreeSet<u64> = (1..=effective_max_turn).collect();
            let _ = presentation.retain_turns(&surviving_turns);
            forked.presentation = presentation;
            let stat_max = forked
                .meta
                .turn_stats
                .iter()
                .filter(|s| s.turn_id != 0)
                .map(|s| s.turn_id)
                .max()
                .unwrap_or(0);
            forked.meta.turn_count =
                u32::try_from(effective_max_turn.max(stat_max)).unwrap_or(forked.meta.turn_count);
        }
        destination_manager.commit_native_import(
            &destination_lease,
            Some(&forked.snapshot),
            Some(&forked.presentation),
            &forked.meta,
        )?;
        if let (Ok(src_art), Ok(dst_art)) = (
            self.artifacts_dir(source_id),
            destination_manager.artifacts_dir(destination_id),
        ) {
            if src_art.is_dir() {
                copy_dir_files_best_effort(&src_art, &dst_art);
            }
        }
        #[cfg(feature = "codeintel")]
        let copied_docs_via_sqlite = if let Some((src_data_dir, _)) =
            super::sqlite_engine::sqlite_context_for_bucket(&self.root)
        {
            if let Ok(src_store) =
                super::sqlite_repo::SqliteSessionStore::open_shared(&src_data_dir)
            {
                let dst_store =
                    super::sqlite_engine::sqlite_context_for_bucket(&destination_manager.root)
                        .and_then(|(dst_data_dir, _)| {
                            super::sqlite_repo::SqliteSessionStore::open_shared(&dst_data_dir).ok()
                        });
                if let Some(dst_store) = dst_store {
                    // `copy_display_cut_into` ran before `commit_native_import` created
                    // `session_heads`; rebuild `timeline_items`/`timeline_fts` now for the fork.
                    if let Ok(Some(display_bytes)) =
                        dst_store.load_session_doc(destination_id, "display_log")
                    {
                        let _ = dst_store.index_display_jsonl_into_timeline(
                            destination_id,
                            &display_bytes,
                            true,
                        );
                    }
                    if let Ok(Some(bytes)) = src_store.load_session_doc(source_id, "images") {
                        let _ = dst_store.save_session_doc(destination_id, "images", &bytes);
                    }
                    if let Ok(Some(bytes)) = src_store.load_session_doc(source_id, "transcript") {
                        let _ = dst_store.save_session_doc(destination_id, "transcript", &bytes);
                        if is_partial_or_custom {
                            let surviving_turns: BTreeSet<u64> = (1..=effective_max_turn).collect();
                            let _ = destination_manager
                                .retain_transcript_turns(destination_id, &surviving_turns);
                        }
                    }
                    if !is_partial_or_custom {
                        if let Ok(Some(bytes)) = src_store.load_session_doc(source_id, "todo") {
                            let _ = dst_store.save_session_doc(destination_id, "todo", &bytes);
                        }
                    }
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };
        #[cfg(not(feature = "codeintel"))]
        let copied_docs_via_sqlite = false;
        if !copied_docs_via_sqlite {
            if let (Ok(src_img), Ok(dst_img)) = (
                self.path_for(source_id, "images.json"),
                destination_manager.path_for(destination_id, "images.json"),
            ) {
                if src_img.is_file() {
                    let _ = fs::copy(&src_img, &dst_img);
                }
            }
            if let (Ok(src_jsonl), Ok(dst_jsonl)) = (
                self.jsonl_path(source_id),
                destination_manager.jsonl_path(destination_id),
            ) {
                if src_jsonl.is_file() {
                    let _ = fs::copy(&src_jsonl, &dst_jsonl);
                    if is_partial_or_custom {
                        let surviving_turns: BTreeSet<u64> = (1..=effective_max_turn).collect();
                        let _ = destination_manager
                            .retain_transcript_turns(destination_id, &surviving_turns);
                    }
                }
            }
        }
        if is_partial_or_custom {
            let derived = crate::tools::derive_current_todos(&forked.snapshot.messages);
            if derived.is_empty() {
                crate::tools::clear_todo_board(destination_id);
            } else {
                crate::tools::commit_todo_board(destination_id, &derived);
            }
            let _ = destination_manager.persist_todo_board(destination_id);
        } else {
            if !copied_docs_via_sqlite {
                if let (Ok(src), Ok(dst)) = (
                    self.todo_board_path(source_id),
                    destination_manager.todo_board_path(destination_id),
                ) {
                    if src.is_file() {
                        let _ = fs::copy(&src, &dst);
                    }
                }
            }
            if let Some(board) = crate::tools::read_todo_board(source_id) {
                crate::tools::restore_todo_board(destination_id, board);
            } else {
                destination_manager.restore_todo_board(destination_id);
            }
        }
        Ok((forked, destination_lease))
    }

    /// Best-effort GC for automatic forks that were created but never used.
    fn reap_abandoned_forks(&self, source: &LoadedSession) {
        let root_id = source
            .meta
            .fork_info
            .as_ref()
            .map(|fork| fork.root_id.as_str())
            .unwrap_or(source.meta.id.as_str());
        for candidate in self.list() {
            if candidate.id == source.meta.id || candidate.id == root_id {
                continue;
            }
            let Some(lineage) = candidate.fork_info.as_ref() else {
                continue;
            };
            if lineage.independent
                || lineage.root_id != root_id
                || candidate.message_count != lineage.base_message_count
                || candidate.turn_count != lineage.base_turn_count
                || candidate.updated_at != lineage.forked_at_ms
            {
                continue;
            }
            let Ok(lease) = self.acquire_lease(&candidate.id) else {
                continue;
            };
            let Ok(loaded) = self.load_native_session(&candidate.id) else {
                continue;
            };
            let Some(confirmed) = loaded.meta.fork_info.as_ref() else {
                continue;
            };
            if confirmed != lineage
                || loaded.meta.message_count != confirmed.base_message_count
                || loaded.meta.turn_count != confirmed.base_turn_count
                || loaded.meta.updated_at != confirmed.forked_at_ms
                || !self.transcript_is_empty(&candidate.id)
            {
                continue;
            }
            let _ = self.delete(&lease);
        }
    }

    fn transcript_is_empty(&self, id: &str) -> bool {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) else {
                return false;
            };
            return match store.stat_session_doc(id, "transcript") {
                Ok(Some((len, _))) => len == 0,
                Ok(None) => true,
                Err(_) => false,
            };
        }
        let Ok(path) = self.jsonl_path(id) else {
            return false;
        };
        match fs::symlink_metadata(path) {
            Ok(metadata) => metadata.file_type().is_file() && metadata.len() == 0,
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        }
    }

    /// Publish a prepared legacy import under the caller's active session lease.
    /// Every payload is validated/serialized before the first target changes and
    /// `meta(owner=native)` is always the final reader-visible commit point.
    /// `None` preserves an already-valid native artifact selected by the importer.
    pub fn commit_native_import(
        &self,
        lease: &SessionLease,
        snapshot: Option<&SessionSnapshot>,
        presentation: Option<&PresentationFile>,
        meta: &SessionMeta,
    ) -> SessionResult<()> {
        self.validate_lease(lease)?;
        if meta.id != lease.id() {
            return Err(SessionStoreError::Corrupt {
                kind: "session import",
                message: format!(
                    "lease id {:?} does not match imported meta id {:?}",
                    lease.id(),
                    meta.id
                ),
            });
        }
        if meta.owner != StorageOwner::Native {
            return Err(SessionStoreError::Corrupt {
                kind: "session import",
                message: "commit point requires owner=native".into(),
            });
        }

        let snapshot_bytes = snapshot
            .map(|snapshot| {
                validate_snapshot(snapshot)?;
                serialize_bounded(snapshot, "snapshot", MAX_SNAPSHOT_BYTES)
            })
            .transpose()?;
        let presentation_bytes = presentation
            .map(|presentation| {
                presentation.validate()?;
                serialize_pretty_bounded(presentation, "presentation", MAX_PRESENTATION_BYTES)
            })
            .transpose()?;
        validate_meta(meta)?;
        let meta_bytes = serialize_pretty_bounded(meta, "session meta", MAX_META_BYTES)?;

        self.with_meta_lock(lease.id(), || {
            self.cleanup_import_staging(lease.id())?;
            let current_meta = self.read_optional_meta_artifact(lease.id())?;
            match current_meta.as_ref().map(|(meta, _)| meta) {
                None => {
                    if snapshot.is_none() || presentation.is_none() {
                        return Err(SessionStoreError::Corrupt {
                            kind: "session import",
                            message: "a new native aggregate requires snapshot and presentation"
                                .into(),
                        });
                    }
                }
                Some(existing) if existing.owner == StorageOwner::Legacy => {}
                Some(existing) if existing.owner == StorageOwner::Native && existing == meta => {}
                Some(existing) => {
                    return Err(SessionStoreError::OwnershipConflict {
                        id: lease.id().to_string(),
                        owner: existing.owner.clone(),
                        operation: "replace import metadata without expected-state CAS",
                    });
                }
            }
            let replacing_legacy_sidecars = current_meta
                .as_ref()
                .is_some_and(|(meta, _)| meta.owner == StorageOwner::Legacy);
            let (current_snapshot, invalid_snapshot_preimage) =
                match self.read_optional_snapshot_artifact(lease.id()) {
                    Err(SessionStoreError::Corrupt { .. })
                        if replacing_legacy_sidecars && snapshot.is_some() =>
                    {
                        (
                            None,
                            Some(read_regular_file_bounded(
                                &self.snapshot_path(lease.id())?,
                                "snapshot",
                                MAX_SNAPSHOT_BYTES,
                            )?),
                        )
                    }
                    result => (result?, None),
                };
            let (current_presentation, invalid_presentation_preimage) =
                match self.read_optional_presentation_artifact(lease.id()) {
                    Err(SessionStoreError::Corrupt { .. })
                        if replacing_legacy_sidecars && presentation.is_some() =>
                    {
                        (
                            None,
                            Some(read_regular_file_bounded(
                                &self.presentation_path(lease.id())?,
                                "presentation",
                                MAX_PRESENTATION_BYTES,
                            )?),
                        )
                    }
                    result => (result?, None),
                };
            if current_meta
                .as_ref()
                .is_some_and(|(existing, _)| existing.owner == StorageOwner::Native)
                && (snapshot.is_some_and(|snapshot| {
                    current_snapshot.as_ref().map(|(current, _)| current) != Some(snapshot)
                }) || presentation.is_some_and(|presentation| {
                    current_presentation.as_ref().map(|(current, _)| current) != Some(presentation)
                }))
            {
                return Err(SessionStoreError::OwnershipConflict {
                    id: lease.id().to_string(),
                    owner: StorageOwner::Native,
                    operation: "replace native sidecars without expected-state CAS",
                });
            }
            self.publish_native_import_locked(
                lease.id(),
                current_meta,
                current_snapshot,
                current_presentation,
                invalid_snapshot_preimage,
                invalid_presentation_preimage,
                snapshot,
                snapshot_bytes.as_deref(),
                presentation,
                presentation_bytes.as_deref(),
                meta,
                &meta_bytes,
            )
        })
    }

    /// Publish an import only if all existing native artifacts still match the
    /// state observed by the importer. `None` in the expected sidecars means the
    /// file was absent, not "ignore this artifact". A conflict performs no writes
    /// and returns the complete fresh state so the caller can recompute safely.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_native_import_if_unchanged(
        &self,
        lease: &SessionLease,
        expected_meta: &SessionMeta,
        expected_snapshot: Option<&SessionSnapshot>,
        expected_presentation: Option<&PresentationFile>,
        snapshot: Option<&SessionSnapshot>,
        presentation: Option<&PresentationFile>,
        meta: &SessionMeta,
    ) -> SessionResult<NativeImportCommitOutcome> {
        self.validate_lease(lease)?;
        ensure_meta_id(lease.id(), expected_meta)?;
        ensure_meta_id(lease.id(), meta)?;
        if meta.owner != StorageOwner::Native {
            return Err(SessionStoreError::Corrupt {
                kind: "session import",
                message: "commit point requires owner=native".into(),
            });
        }
        if expected_meta.owner != StorageOwner::Unconfirmed {
            return Err(SessionStoreError::OwnershipConflict {
                id: lease.id().to_string(),
                owner: expected_meta.owner.clone(),
                operation: "commit native import through unconfirmed-state CAS",
            });
        }
        validate_meta(expected_meta)?;
        validate_meta(meta)?;
        if let Some(snapshot) = expected_snapshot {
            validate_snapshot(snapshot)?;
        }
        if let Some(presentation) = expected_presentation {
            presentation.validate()?;
        }
        let snapshot_bytes = snapshot
            .map(|snapshot| {
                validate_snapshot(snapshot)?;
                serialize_bounded(snapshot, "snapshot", MAX_SNAPSHOT_BYTES)
            })
            .transpose()?;
        let presentation_bytes = presentation
            .map(|presentation| {
                presentation.validate()?;
                serialize_pretty_bounded(presentation, "presentation", MAX_PRESENTATION_BYTES)
            })
            .transpose()?;
        let meta_bytes = serialize_pretty_bounded(meta, "session meta", MAX_META_BYTES)?;

        self.with_meta_lock(lease.id(), || {
            self.cleanup_import_staging(lease.id())?;
            let Some(current_meta) = self.read_optional_meta_artifact(lease.id())? else {
                return Err(SessionStoreError::NotFound {
                    path: self.meta_path(lease.id())?,
                });
            };
            let current_snapshot = self.read_optional_snapshot_artifact(lease.id())?;
            let current_presentation = self.read_optional_presentation_artifact(lease.id())?;
            if current_meta.0 != *expected_meta
                || current_snapshot.as_ref().map(|(snapshot, _)| snapshot) != expected_snapshot
                || current_presentation
                    .as_ref()
                    .map(|(presentation, _)| presentation)
                    != expected_presentation
            {
                return Ok(NativeImportCommitOutcome::Conflict {
                    meta: current_meta.0,
                    snapshot: current_snapshot.map(|(snapshot, _)| snapshot),
                    presentation: current_presentation.map(|(presentation, _)| presentation),
                });
            }
            self.publish_native_import_locked(
                lease.id(),
                Some(current_meta),
                current_snapshot,
                current_presentation,
                None,
                None,
                snapshot,
                snapshot_bytes.as_deref(),
                presentation,
                presentation_bytes.as_deref(),
                meta,
                &meta_bytes,
            )?;
            Ok(NativeImportCommitOutcome::Committed(meta.clone()))
        })
    }

    /// Replace a previously committed empty metadata-only import when every
    /// native artifact still exactly matches the state inspected by the
    /// compatibility importer. This is intentionally narrower than a general
    /// native overwrite: only an empty aggregate with metadata-only provenance
    /// may be replaced by a populated full import of the same legacy source.
    #[allow(clippy::too_many_arguments)]
    pub fn recover_empty_metadata_only_import_if_unchanged(
        &self,
        lease: &SessionLease,
        expected_meta: &SessionMeta,
        expected_snapshot: &SessionSnapshot,
        expected_presentation: &PresentationFile,
        snapshot: &SessionSnapshot,
        presentation: &PresentationFile,
        meta: &SessionMeta,
    ) -> SessionResult<NativeImportCommitOutcome> {
        self.validate_lease(lease)?;
        ensure_meta_id(lease.id(), expected_meta)?;
        ensure_meta_id(lease.id(), meta)?;
        let expected_import = expected_meta.import_info.as_ref();
        let replacement_import = meta.import_info.as_ref();
        let valid_recovery = expected_meta.owner == StorageOwner::Native
            && expected_meta.message_count == 0
            && expected_snapshot.messages.is_empty()
            && expected_presentation.entries.is_empty()
            && expected_import.is_some_and(|info| info.kind == ImportKind::MetadataOnly)
            && meta.owner == StorageOwner::Native
            && !snapshot.messages.is_empty()
            && replacement_import.is_some_and(|info| {
                info.kind == ImportKind::Full
                    && expected_import.is_some_and(|expected| {
                        expected.source_sha256 == info.source_sha256
                            && expected.legacy_schema == info.legacy_schema
                    })
            });
        if !valid_recovery {
            return Err(SessionStoreError::Corrupt {
                kind: "session import recovery",
                message: "recovery requires an empty metadata-only native aggregate and a \
                          populated full import of the same legacy source"
                    .into(),
            });
        }
        validate_meta(expected_meta)?;
        validate_snapshot(expected_snapshot)?;
        expected_presentation.validate()?;
        validate_meta(meta)?;
        validate_snapshot(snapshot)?;
        presentation.validate()?;
        let snapshot_bytes = serialize_bounded(snapshot, "snapshot", MAX_SNAPSHOT_BYTES)?;
        let presentation_bytes =
            serialize_pretty_bounded(presentation, "presentation", MAX_PRESENTATION_BYTES)?;
        let meta_bytes = serialize_pretty_bounded(meta, "session meta", MAX_META_BYTES)?;

        self.with_meta_lock(lease.id(), || {
            self.cleanup_import_staging(lease.id())?;
            let Some(current_meta) = self.read_optional_meta_artifact(lease.id())? else {
                return Err(SessionStoreError::NotFound {
                    path: self.meta_path(lease.id())?,
                });
            };
            let current_snapshot = self.read_optional_snapshot_artifact(lease.id())?;
            let current_presentation = self.read_optional_presentation_artifact(lease.id())?;
            if current_meta.0 != *expected_meta
                || current_snapshot.as_ref().map(|(value, _)| value) != Some(expected_snapshot)
                || current_presentation.as_ref().map(|(value, _)| value)
                    != Some(expected_presentation)
            {
                return Ok(NativeImportCommitOutcome::Conflict {
                    meta: current_meta.0,
                    snapshot: current_snapshot.map(|(value, _)| value),
                    presentation: current_presentation.map(|(value, _)| value),
                });
            }
            self.publish_native_import_locked(
                lease.id(),
                Some(current_meta),
                current_snapshot,
                current_presentation,
                None,
                None,
                Some(snapshot),
                Some(&snapshot_bytes),
                Some(presentation),
                Some(&presentation_bytes),
                meta,
                &meta_bytes,
            )?;
            Ok(NativeImportCommitOutcome::Committed(meta.clone()))
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn publish_native_import_locked(
        &self,
        id: &str,
        current_meta: Option<(SessionMeta, Vec<u8>)>,
        current_snapshot: Option<(SessionSnapshot, Vec<u8>)>,
        current_presentation: Option<(PresentationFile, Vec<u8>)>,
        invalid_snapshot_preimage: Option<Vec<u8>>,
        invalid_presentation_preimage: Option<Vec<u8>>,
        snapshot: Option<&SessionSnapshot>,
        snapshot_bytes: Option<&[u8]>,
        presentation: Option<&PresentationFile>,
        presentation_bytes: Option<&[u8]>,
        meta: &SessionMeta,
        meta_bytes: &[u8],
    ) -> SessionResult<()> {
        let final_snapshot = snapshot
            .or_else(|| current_snapshot.as_ref().map(|(snapshot, _)| snapshot))
            .ok_or_else(|| SessionStoreError::NotFound {
                path: self.snapshot_path(id).expect("validated session id"),
            })?;
        validate_snapshot(final_snapshot)?;
        let final_presentation = presentation
            .or_else(|| {
                current_presentation
                    .as_ref()
                    .map(|(presentation, _)| presentation)
            })
            .ok_or_else(|| SessionStoreError::NotFound {
                path: self.presentation_path(id).expect("validated session id"),
            })?;
        final_presentation.validate()?;

        #[cfg(feature = "codeintel")]
        if let Some((data_dir, bucket)) =
            super::sqlite_engine::sqlite_context_for_bucket(&self.root)
        {
            let snap_to_write = snapshot.filter(|snap| {
                current_snapshot.as_ref().map(|(current, _)| current) != Some(*snap)
            });
            let pres_to_write = presentation.and_then(|pres| {
                if current_presentation.as_ref().map(|(current, _)| current) != Some(pres) {
                    presentation_bytes
                } else {
                    None
                }
            });
            let meta_changed = current_meta.as_ref().map(|(current, _)| current) != Some(meta);
            if snap_to_write.is_some() || pres_to_write.is_some() || meta_changed {
                self.commit_sqlite_aggregate(
                    &data_dir,
                    &bucket,
                    meta,
                    meta_bytes,
                    snap_to_write,
                    pres_to_write,
                )?;
            } else {
                invalidate_catalog_cache_for_bucket(&self.root);
            }
            return Ok(());
        }

        let mut replacements = Vec::with_capacity(3);
        if let Some(snapshot) = snapshot {
            if current_snapshot.as_ref().map(|(current, _)| current) != Some(snapshot) {
                replacements.push(CommitReplacement {
                    artifact: CommitArtifact::Snapshot,
                    path: self.snapshot_path(id)?,
                    before: current_snapshot
                        .as_ref()
                        .map(|(_, bytes)| bytes.clone())
                        .or_else(|| invalid_snapshot_preimage.clone()),
                    after: snapshot_bytes
                        .expect("serialized supplied snapshot")
                        .to_vec(),
                });
            }
        }
        if let Some(presentation) = presentation {
            if current_presentation.as_ref().map(|(current, _)| current) != Some(presentation) {
                replacements.push(CommitReplacement {
                    artifact: CommitArtifact::Presentation,
                    path: self.presentation_path(id)?,
                    before: current_presentation
                        .as_ref()
                        .map(|(_, bytes)| bytes.clone())
                        .or_else(|| invalid_presentation_preimage.clone()),
                    after: presentation_bytes
                        .expect("serialized supplied presentation")
                        .to_vec(),
                });
            }
        }
        if current_meta.as_ref().map(|(current, _)| current) != Some(meta) {
            replacements.push(CommitReplacement {
                artifact: CommitArtifact::Meta,
                path: self.meta_path(id)?,
                before: current_meta.as_ref().map(|(_, bytes)| bytes.clone()),
                after: meta_bytes.to_vec(),
            });
        }
        self.commit_replacements_with_rollback(id, &replacements)
    }

    /// Publish the durable intent for a full legacy cutover before replacing any
    /// snapshot or presentation sidecar. A subsequent importer run can therefore
    /// distinguish an interrupted cutover from an owner-native session whose
    /// historical metadata is missing.
    pub fn begin_legacy_import(
        &self,
        lease: &SessionLease,
        intent_meta: &SessionMeta,
    ) -> SessionResult<()> {
        self.validate_lease(lease)?;
        ensure_meta_id(lease.id(), intent_meta)?;
        if intent_meta.owner != StorageOwner::Legacy {
            return Err(SessionStoreError::Corrupt {
                kind: "session import",
                message: "legacy import intent requires owner=legacy".into(),
            });
        }
        if intent_meta.import_info.is_some() {
            return Err(SessionStoreError::Corrupt {
                kind: "session import",
                message: "legacy import intent must not claim completed import provenance".into(),
            });
        }
        validate_meta(intent_meta)?;
        let meta_bytes = serialize_pretty_bounded(intent_meta, "session meta", MAX_META_BYTES)?;

        self.with_meta_lock(lease.id(), || {
            match self.read_meta(lease.id()) {
                Ok(existing) if existing.owner == StorageOwner::Native => {
                    return Err(SessionStoreError::OwnershipConflict {
                        id: lease.id().to_string(),
                        owner: StorageOwner::Native,
                        operation: "begin legacy import",
                    });
                }
                Ok(existing) if existing.owner == StorageOwner::Unconfirmed => {
                    return Err(SessionStoreError::OwnershipConflict {
                        id: lease.id().to_string(),
                        owner: StorageOwner::Unconfirmed,
                        operation: "begin legacy import without expected-state CAS",
                    });
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            #[cfg(feature = "codeintel")]
            if super::sqlite_engine::sqlite_context_for_bucket(&self.root).is_some() {
                return self.write_meta_unlocked(intent_meta);
            }
            atomic_write(&self.meta_path(lease.id())?, &meta_bytes)
        })
    }

    /// Publish a legacy import intent only if the complete pre-cutover aggregate
    /// still matches the state observed by the importer. `None` is an exact
    /// expectation that the artifact is absent. A conflict performs no writes.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_legacy_import_if_unchanged(
        &self,
        lease: &SessionLease,
        expected_meta: Option<&SessionMeta>,
        expected_snapshot: Option<&SessionSnapshot>,
        expected_presentation: Option<&PresentationFile>,
        intent_meta: &SessionMeta,
    ) -> SessionResult<bool> {
        self.validate_lease(lease)?;
        ensure_meta_id(lease.id(), intent_meta)?;
        if let Some(expected_meta) = expected_meta {
            ensure_meta_id(lease.id(), expected_meta)?;
            validate_meta(expected_meta)?;
            if expected_meta.owner != StorageOwner::Unconfirmed {
                return Err(SessionStoreError::OwnershipConflict {
                    id: lease.id().to_string(),
                    owner: expected_meta.owner.clone(),
                    operation: "begin legacy import with expected-state CAS",
                });
            }
        }
        if let Some(expected_snapshot) = expected_snapshot {
            validate_snapshot(expected_snapshot)?;
        }
        if let Some(expected_presentation) = expected_presentation {
            expected_presentation.validate()?;
        }
        if intent_meta.owner != StorageOwner::Legacy || intent_meta.import_info.is_some() {
            return Err(SessionStoreError::Corrupt {
                kind: "session import",
                message: "legacy import intent must use owner=legacy without completed provenance"
                    .into(),
            });
        }
        validate_meta(intent_meta)?;
        let intent_bytes = serialize_pretty_bounded(intent_meta, "session meta", MAX_META_BYTES)?;

        self.with_meta_lock(lease.id(), || {
            let current_meta = self.read_optional_meta_artifact(lease.id())?;
            let current_snapshot = self.read_optional_snapshot_artifact(lease.id())?;
            let current_presentation = self.read_optional_presentation_artifact(lease.id())?;
            if current_meta.as_ref().map(|(meta, _)| meta) != expected_meta
                || current_snapshot.as_ref().map(|(snapshot, _)| snapshot) != expected_snapshot
                || current_presentation
                    .as_ref()
                    .map(|(presentation, _)| presentation)
                    != expected_presentation
            {
                return Ok(false);
            }
            #[cfg(feature = "codeintel")]
            if super::sqlite_engine::sqlite_context_for_bucket(&self.root).is_some() {
                self.write_meta_unlocked(intent_meta)?;
                return Ok(true);
            }
            self.commit_atomic_write(
                CommitArtifact::Meta,
                &self.meta_path(lease.id())?,
                &intent_bytes,
            )?;
            Ok(true)
        })
    }

    /// Commit a prepared owner-native metadata repair only if metadata, snapshot,
    /// and presentation still match the state on which the repair was based. The
    /// sidecars are CAS evidence only and are never rewritten by this operation.
    pub fn commit_native_sidecar_repair_if_unchanged(
        &self,
        lease: &SessionLease,
        expected_meta: &SessionMeta,
        expected_snapshot: &SessionSnapshot,
        expected_presentation: &PresentationFile,
        repaired_meta: &SessionMeta,
    ) -> SessionResult<bool> {
        self.validate_lease(lease)?;
        ensure_meta_id(lease.id(), expected_meta)?;
        ensure_meta_id(lease.id(), repaired_meta)?;
        if expected_meta.owner != StorageOwner::Native
            || repaired_meta.owner != StorageOwner::Native
        {
            return Err(SessionStoreError::Corrupt {
                kind: "session sidecar repair",
                message: "sidecar repair requires owner=native metadata".into(),
            });
        }
        validate_meta(expected_meta)?;
        validate_meta(repaired_meta)?;
        validate_snapshot(expected_snapshot)?;
        expected_presentation.validate()?;
        let repaired_meta_bytes =
            serialize_pretty_bounded(repaired_meta, "session meta", MAX_META_BYTES)?;

        self.with_meta_lock(lease.id(), || {
            let current_meta = self.read_meta(lease.id())?;
            if current_meta.owner != StorageOwner::Native {
                return Err(SessionStoreError::OwnershipConflict {
                    id: lease.id().to_string(),
                    owner: current_meta.owner,
                    operation: "commit native sidecar repair",
                });
            }
            let current_snapshot = self.load_snapshot(lease.id())?;
            let current_presentation = self.read_presentation(lease.id())?;
            if &current_meta != expected_meta
                || &current_snapshot != expected_snapshot
                || &current_presentation != expected_presentation
            {
                return Ok(false);
            }
            if &current_meta != repaired_meta {
                #[cfg(feature = "codeintel")]
                if super::sqlite_engine::sqlite_context_for_bucket(&self.root).is_some() {
                    self.write_meta_unlocked(repaired_meta)?;
                    return Ok(true);
                }
                atomic_write(&self.meta_path(lease.id())?, &repaired_meta_bytes)?;
            }
            Ok(true)
        })
    }

    /// Commit an owner-native runtime mutation under the active session lease.
    /// The snapshot is prepared before locking; metadata and presentation are then
    /// loaded and mutated under their shared cross-process lock so a stale caller
    /// cannot overwrite a concurrent rename or presentation append. All three
    /// payloads are validated and serialized before the first replacement;
    /// metadata is written last and is the catalog-visible commit point.
    pub fn commit_native_runtime_mutation<T>(
        &self,
        lease: &SessionLease,
        snapshot: &SessionSnapshot,
        mutate: impl FnOnce(
            &SessionSnapshot,
            &mut SessionMeta,
            &mut PresentationFile,
        ) -> SessionResult<T>,
    ) -> SessionResult<T> {
        self.validate_lease(lease)?;
        validate_snapshot(snapshot)?;
        let snapshot_bytes = serialize_bounded(snapshot, "snapshot", MAX_SNAPSHOT_BYTES)?;

        self.with_meta_lock(lease.id(), || {
            let (current_snapshot, original_snapshot_bytes) =
                self.read_snapshot_artifact(lease.id())?;
            let (mut meta, original_meta_bytes) = self.read_meta_artifact(lease.id())?;
            if meta.owner != StorageOwner::Native {
                return Err(SessionStoreError::OwnershipConflict {
                    id: lease.id().to_string(),
                    owner: meta.owner,
                    operation: "commit native runtime mutation",
                });
            }
            let (mut presentation, original_presentation_bytes) =
                self.read_presentation_artifact(lease.id())?;
            let original_meta = meta.clone();
            let original_presentation = presentation.clone();
            let result = mutate(&current_snapshot, &mut meta, &mut presentation)?;
            ensure_meta_id(lease.id(), &meta)?;
            if meta.owner != StorageOwner::Native {
                return Err(SessionStoreError::OwnershipConflict {
                    id: lease.id().to_string(),
                    owner: meta.owner,
                    operation: "commit native runtime mutation",
                });
            }
            validate_meta(&meta)?;
            presentation.validate()?;
            let presentation_bytes =
                serialize_pretty_bounded(&presentation, "presentation", MAX_PRESENTATION_BYTES)?;
            let meta_bytes = serialize_pretty_bounded(&meta, "session meta", MAX_META_BYTES)?;
            #[cfg(feature = "codeintel")]
            if let Some((data_dir, bucket)) =
                super::sqlite_engine::sqlite_context_for_bucket(&self.root)
            {
                let snap_to_write = (current_snapshot != *snapshot).then_some(snapshot);
                let pres_to_write = (original_presentation != presentation)
                    .then_some(presentation_bytes.as_slice());
                if snap_to_write.is_some() || pres_to_write.is_some() || original_meta != meta {
                    self.commit_sqlite_aggregate(
                        &data_dir,
                        &bucket,
                        &meta,
                        &meta_bytes,
                        snap_to_write,
                        pres_to_write,
                    )?;
                } else {
                    invalidate_catalog_cache_for_bucket(&self.root);
                }
                self.persist_todo_board(lease.id())?;
                return Ok(result);
            }
            let mut replacements = Vec::with_capacity(3);
            if current_snapshot != *snapshot {
                replacements.push(CommitReplacement {
                    artifact: CommitArtifact::Snapshot,
                    path: self.snapshot_path(lease.id())?,
                    before: Some(original_snapshot_bytes),
                    after: snapshot_bytes,
                });
            }
            if original_presentation != presentation {
                replacements.push(CommitReplacement {
                    artifact: CommitArtifact::Presentation,
                    path: self.presentation_path(lease.id())?,
                    before: Some(original_presentation_bytes),
                    after: presentation_bytes,
                });
            }
            if original_meta != meta {
                replacements.push(CommitReplacement {
                    artifact: CommitArtifact::Meta,
                    path: self.meta_path(lease.id())?,
                    before: Some(original_meta_bytes),
                    after: meta_bytes,
                });
            }
            self.commit_replacements_with_rollback(lease.id(), &replacements)?;
            self.persist_todo_board(lease.id())?;
            Ok(result)
        })
    }

    fn validate_lease(&self, lease: &SessionLease) -> SessionResult<()> {
        let expected = self.lease_path(lease.id())?;
        if lease.inner.path == expected {
            Ok(())
        } else {
            Err(SessionStoreError::LeaseMismatch {
                id: lease.id().to_string(),
                expected,
                actual: lease.inner.path.clone(),
            })
        }
    }

    /// Verify that a lease was acquired for this exact project bucket/session.
    /// Drivers use this before transferring an importer-held guard into a runtime.
    pub fn validate_active_lease(&self, lease: &SessionLease) -> SessionResult<()> {
        self.validate_lease(lease)
    }

    fn cleanup_import_staging(&self, id: &str) -> SessionResult<()> {
        let prefixes = [
            format!(".{id}.snapshot."),
            format!(".{id}.meta."),
            format!(".{id}.ui.json."),
        ];
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(io_at(&self.root, error)),
        };
        for entry in entries {
            let entry = entry.map_err(|error| io_at(&self.root, error))?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !name.ends_with(".tmp") || !prefixes.iter().any(|prefix| name.starts_with(prefix)) {
                continue;
            }
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).map_err(|error| io_at(&path, error))?;
            if !metadata.file_type().is_file() {
                return Err(SessionStoreError::UnsafeFile {
                    path,
                    reason: "import staging residue is not a regular file",
                });
            }
            fs::remove_file(&path).map_err(|error| io_at(&path, error))?;
        }
        Ok(())
    }

    pub fn append_presentation(&self, id: &str, entry: PresentationEntry) -> SessionResult<()> {
        self.with_meta_lock(id, || {
            self.ensure_native_writable(id, "append presentation")?;
            let mut presentation = match self.read_presentation(id) {
                Ok(presentation) => presentation,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    PresentationFile::default()
                }
                Err(error) => return Err(error),
            };
            presentation.entries.push(entry.clone());
            self.write_presentation_unlocked(id, &presentation)?;
            // Keep v4 in lockstep when it exists. If this is a v3/no-v4
            // session, the next read migrates/rebuilds from ui.json instead of
            // deleting the v3 migration source here.
            let anchor_turn_id = match entry.anchor {
                DisplayAnchor::AtStart => 0,
                DisplayAnchor::AfterTurn { turn_id } => turn_id,
            };
            let role = match entry.role {
                PresentationRole::User => "user",
                PresentationRole::Assistant => "assistant",
            };
            let content = match entry.role {
                PresentationRole::User => {
                    let meta = self.read_meta(id)?;
                    super::user_text_for_display(
                        std::path::Path::new(&meta.working_dir),
                        &entry.text,
                    )
                }
                PresentationRole::Assistant => entry.text.clone(),
            };
            let _ = self.insert_presentation_rows(
                id,
                anchor_turn_id,
                &[(role.to_string(), content)],
                None,
            );
            Ok(())
        })
    }

    /// Append catalog/UI messages at the latest valid native turn boundary. Meta
    /// lookup, anchor selection and presentation read-modify-write are one locked
    /// operation so a concurrent importer repair cannot invalidate the anchor or
    /// overwrite the appended entries.
    pub fn append_presentation_at_latest_valid_turn(
        &self,
        id: &str,
        messages: &[(PresentationRole, String)],
        client_request_id: Option<&str>,
    ) -> SessionResult<usize> {
        self.with_meta_lock(id, || {
            let meta = self.read_meta(id)?;
            if meta.owner != StorageOwner::Native {
                return Err(SessionStoreError::OwnershipConflict {
                    id: id.to_string(),
                    owner: meta.owner,
                    operation: "append native presentation",
                });
            }
            let anchor = meta
                .turn_stats
                .iter()
                .rev()
                .find(|stat| stat.position_valid && stat.turn_id != 0)
                .map(|stat| DisplayAnchor::AfterTurn {
                    turn_id: stat.turn_id,
                })
                .unwrap_or(DisplayAnchor::AtStart);
            let anchor_turn_id = match anchor {
                DisplayAnchor::AtStart => 0,
                DisplayAnchor::AfterTurn { turn_id } => turn_id,
            };
            let mut presentation = self.read_presentation(id)?;
            // A retried HTTP append must not duplicate UI-only rows. v4 is the
            // durable request ledger for the idempotency key.
            if let Some(request_id) = client_request_id {
                if self.display_has_presentation_request(id, anchor_turn_id, request_id) {
                    return Ok((meta.message_count as usize)
                        .checked_add(presentation.entries.len())
                        .ok_or(SessionStoreError::TooLarge {
                            kind: "catalog message count",
                            limit: usize::MAX,
                            actual: usize::MAX,
                        })?);
                }
            }
            let new_entries: Vec<PresentationEntry> = messages
                .iter()
                .map(|(role, text)| PresentationEntry {
                    anchor,
                    role: *role,
                    text: text.clone(),
                })
                .collect();
            presentation.entries.extend(new_entries.iter().cloned());
            self.write_presentation_unlocked(id, &presentation)?;

            let rows: Vec<(String, String)> = new_entries
                .iter()
                .map(|entry| {
                    let role = match entry.role {
                        PresentationRole::User => "user",
                        PresentationRole::Assistant => "assistant",
                    };
                    let content = match entry.role {
                        PresentationRole::User => super::user_text_for_display(
                            std::path::Path::new(&meta.working_dir),
                            &entry.text,
                        ),
                        PresentationRole::Assistant => entry.text.clone(),
                    };
                    (role.to_string(), content)
                })
                .collect();
            let _ = self
                .insert_presentation_rows(id, anchor_turn_id, &rows, client_request_id)
                .unwrap_or(false);
            (meta.message_count as usize)
                .checked_add(presentation.entries.len())
                .ok_or(SessionStoreError::TooLarge {
                    kind: "catalog message count",
                    limit: usize::MAX,
                    actual: usize::MAX,
                })
        })
    }

    pub fn prune_presentation(
        &self,
        id: &str,
        surviving_turn_ids: &BTreeSet<u64>,
    ) -> SessionResult<usize> {
        self.with_meta_lock(id, || {
            self.ensure_native_writable(id, "prune presentation")?;
            let mut presentation = self.read_presentation(id)?;
            let removed = presentation.retain_turns(surviving_turn_ids);
            if removed != 0 {
                self.write_presentation_unlocked(id, &presentation)?;
            }
            Ok(removed)
        })
    }

    /// Remove raw-transcript turns that an explicit edit/delete/rewind removed
    /// from the canonical snapshot. The transcript is the pre-compaction
    /// display/recall source: leaving deleted turns there lets a later display
    /// backfill resurrect them.
    ///
    /// `turn_id == 0` (legacy backfill records) is preserved: it predates the
    /// stable turn identity and is always older than the mutation boundary.
    pub fn retain_transcript_turns(
        &self,
        id: &str,
        surviving_turn_ids: &BTreeSet<u64>,
    ) -> SessionResult<usize> {
        let path = self.jsonl_path(id)?;
        let bytes = match self.read_bytes_bounded(&path, "transcript", MAX_JSONL_BYTES) {
            Ok(bytes) => bytes,
            Err(SessionStoreError::NotFound { .. }) => return Ok(0),
            Err(error) => return Err(error),
        };
        let mut out = Vec::with_capacity(bytes.len());
        let mut removed = 0usize;
        for line in bytes.split(|byte| *byte == b'\n') {
            if line.is_empty() {
                continue;
            }
            let keep = match serde_json::from_slice::<serde_json::Value>(line) {
                Ok(value) => match value.get("turn_id").and_then(|value| value.as_u64()) {
                    Some(turn_id) => turn_id == 0 || surviving_turn_ids.contains(&turn_id),
                    // A record without turn identity cannot be attributed; keep it
                    // rather than destroying recall on a schema mismatch.
                    None => true,
                },
                // A partial final line is preserved; the next append repairs it.
                Err(_) => true,
            };
            if keep {
                out.extend_from_slice(line);
                out.push(b'\n');
            } else {
                removed += 1;
            }
        }
        if removed > 0 {
            self.write_bytes_atomic(&path, &out, "transcript", MAX_JSONL_BYTES)?;
        }
        Ok(removed)
    }

    /// Drop native turn stats whose stable turn no longer survives. Legacy stats
    /// (`turn_id == 0`) stay untouched until the compatibility importer can map them.
    pub fn prune_turn_stats(
        &self,
        id: &str,
        surviving_turn_ids: &BTreeSet<u64>,
    ) -> SessionResult<usize> {
        self.with_meta_lock(id, || {
            let mut meta = self.read_meta(id)?;
            if meta.owner == StorageOwner::Legacy {
                return Err(SessionStoreError::OwnershipConflict {
                    id: id.to_string(),
                    owner: StorageOwner::Legacy,
                    operation: "prune native turn stats",
                });
            }
            let before = meta.turn_stats.len();
            meta.turn_stats
                .retain(|stat| stat.turn_id == 0 || surviving_turn_ids.contains(&stat.turn_id));
            let removed = before - meta.turn_stats.len();
            if removed != 0 {
                self.write_meta_unlocked(&meta)?;
            }
            Ok(removed)
        })
    }

    #[cfg(test)]
    pub(crate) fn pause_next_meta_read(&self) -> Arc<MetaReadPause> {
        let pause = Arc::new(MetaReadPause {
            entered: Barrier::new(2),
            resume: Barrier::new(2),
        });
        *self.meta_read_pause.lock().unwrap() = Some(pause.clone());
        pause
    }

    /// Scan every project bucket below an explicit sessions root. Missing roots are
    /// an empty catalog; malformed individual entries become diagnostics.
    pub fn scan_catalog(sessions_root: &Path) -> CatalogScan {
        scan_catalog_cached(sessions_root)
    }

    /// 精确定位单个 `(project_bucket, id)` 会话条目，不扫描其他项目桶与无关会话文件。
    pub fn scan_session_in_bucket(
        sessions_root: &Path,
        project_bucket: &str,
        id: &str,
    ) -> CatalogScan {
        scan_single_session_in_bucket(sessions_root, project_bucket, id)
    }

    /// Collapse automatic fork aggregates into one newest logical conversation
    /// row per project. Exact-ID loading and the raw catalog remain unchanged.
    pub fn collapse_fork_lineages(entries: &mut Vec<CatalogEntry>) {
        entries.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.project_bucket.cmp(&b.project_bucket))
                .then_with(|| a.id.cmp(&b.id))
        });
        let mut seen = BTreeSet::new();
        entries.retain(|entry| {
            let logical_id = entry.fork_root_id.as_deref().unwrap_or(&entry.id);
            seen.insert((entry.project_bucket.clone(), logical_id.to_string()))
        });
    }

    pub fn scan_all() -> CatalogScan {
        Self::scan_catalog(&Self::sessions_root())
    }

    /// List all sessions in this project bucket, NEWEST FIRST. Reads ONLY `*.meta`
    /// (never the big snapshot / transcript files); a malformed meta is skipped, not
    /// fatal. Production's `<id>.json` files are ignored (different extension).
    pub fn list(&self) -> Vec<SessionMeta> {
        let mut out = Vec::new();
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, bucket)) =
            super::sqlite_engine::sqlite_context_for_bucket(&self.root)
        {
            if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
                if let Ok(jsons) = store.list_bucket_meta_json(&bucket) {
                    for json in jsons {
                        if let Ok(meta) =
                            deserialize::<SessionMeta>(json.as_bytes(), "session meta")
                        {
                            if meta.v <= META_VERSION && validate_meta(&meta).is_ok() {
                                out.push(meta);
                            }
                        }
                    }
                }
            }
            out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
            return out;
        }
        let Ok(rd) = fs::read_dir(&self.root) else {
            return out;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("meta") {
                continue;
            }
            if let Ok(bytes) = read_regular_file_bounded(&path, "session meta", MAX_META_BYTES) {
                if let Ok(meta) = deserialize::<SessionMeta>(&bytes, "session meta") {
                    // Future-schema metas are skipped like malformed ones (reader-
                    // enforced version bound; see read_meta).
                    let file_id = path.file_stem().and_then(|stem| stem.to_str());
                    if meta.v <= META_VERSION
                        && validate_meta(&meta).is_ok()
                        && file_id == Some(meta.id.as_str())
                    {
                        out.push(meta);
                    }
                }
            }
        }
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        out
    }

    /// Sessions for normal pickers (/resume, webui sidebar): excludes scheduled-run
    /// sessions and subagent child sessions so background or child runs don't flood the user's manual history.
    /// Use `list()` for the full set (e.g. scheduled tasks or cascade eval metrics).
    pub fn list_visible(&self) -> Vec<SessionMeta> {
        self.list()
            .into_iter()
            .filter(|m| {
                !matches!(m.origin, SessionOrigin::Scheduled | SessionOrigin::Subagent)
                    && m.parent_session_id.is_none()
            })
            .collect()
    }

    /// The most-recently-updated session, if any.
    pub fn latest(&self) -> Option<SessionMeta> {
        self.list().into_iter().next()
    }

    /// Rename a session (sets `name` + `user_renamed`). Errors if no meta exists.
    pub fn rename(&self, id: &str, name: &str) -> SessionResult<()> {
        self.update_meta(id, |meta| {
            meta.name = name.to_string();
            meta.user_renamed = true;
        })
    }

    /// Inspect the conversation lineage tree for a session: finds root ID, direct parent
    /// (if forked), direct children branches, and total lineage size.
    pub fn session_lineage(&self, id: &str) -> SessionResult<Option<SessionLineage>> {
        let target = match self.read_meta(id) {
            Ok(m) => m,
            Err(SessionStoreError::NotFound { .. }) => return Ok(None),
            Err(err) => return Err(err),
        };
        let root_id = target
            .fork_info
            .as_ref()
            .map(|f| f.root_id.clone())
            .unwrap_or_else(|| id.to_string());
        let parent_id = target.fork_info.as_ref().map(|f| f.parent_id.clone());

        let all_sessions = self.list();
        let mut children = Vec::new();
        let mut lineage_size = 0;

        for session in &all_sessions {
            let is_in_lineage = session.id == root_id
                || session.fork_info.as_ref().map(|f| f.root_id.as_str()) == Some(root_id.as_str());
            if is_in_lineage {
                lineage_size += 1;
            }
            if let Some(fork) = &session.fork_info {
                if fork.parent_id == id {
                    children.push(SessionForkChild {
                        session_id: session.id.clone(),
                        name: session.name.clone(),
                        forked_at_ms: fork.forked_at_ms,
                        turn_count: session.turn_count,
                        message_count: session.message_count,
                        updated_at: session.updated_at,
                    });
                }
            }
        }
        children.sort_by(|a, b| b.forked_at_ms.cmp(&a.forked_at_ms));

        Ok(Some(SessionLineage {
            session_id: id.to_string(),
            root_id,
            parent_id,
            fork_info: target.fork_info,
            children,
            lineage_size,
        }))
    }

    /// Remove native data plus the corresponding historical core JSON. The caller
    /// must already hold this exact bucket's active-session lease. Lock files remain
    /// persistent so no second inode can be locked while an old descriptor exists.
    pub fn delete(&self, lease: &SessionLease) -> SessionResult<()> {
        let id = lease.id();
        self.validate_lease(lease)?;
        #[cfg(feature = "codeintel")]
        let in_sqlite = if let Some((data_dir, _)) =
            super::sqlite_engine::sqlite_context_for_bucket(&self.root)
        {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            store
                .delete_session_hard(id)
                .map_err(|e| io_at(&data_dir, e))?;
            true
        } else {
            false
        };
        #[cfg(not(feature = "codeintel"))]
        let in_sqlite = false;
        if !in_sqlite {
            let mut targets = Vec::with_capacity(SESSION_SIDECAR_SPECS.len());
            for spec in SESSION_SIDECAR_SPECS {
                if spec.delete_on_session_delete {
                    let ext = spec.suffix.trim_start_matches('.');
                    targets.push(self.path_for(id, ext)?);
                }
            }
            for path in &targets {
                validate_delete_target(path)?;
            }
            for p in targets {
                match fs::remove_file(&p) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(io_at(&p, e)),
                }
            }
        }
        if let Ok(dir) = self.artifacts_dir(id) {
            let freed = dir_file_bytes(&dir);
            let _ = fs::remove_dir_all(&dir); // best-effort; absent dir is fine
            #[cfg(feature = "tools")]
            if freed > 0 {
                crate::tools::artifact_watchdog::ArtifactWatchdog::global()
                    .record_subtraction(freed);
            }
        }
        #[cfg(feature = "codeintel")]
        {
            let tpath = super::blob_store::default_telemetry_db_path_for(&self.root);
            if tpath.exists() {
                if let Ok(db) = super::telemetry_db::TelemetryDb::open_shared(tpath) {
                    db.delete_session(id);
                }
            }
            let blobs_dir = super::blob_store::default_blobs_dir_for(&self.root);
            if blobs_dir.join("meta.db").exists() {
                if let Ok(blobs) = super::blob_store::GlobalBlobStore::open_shared(blobs_dir) {
                    blobs.release_session_refs(id);
                }
            }
        }
        crate::tools::purge_todo_board(id);
        crate::provider::delete_session_compat(id);
        invalidate_catalog_cache_for_bucket(&self.root);
        Ok(())
    }

    /// Read the append-only raw transcript (`<id>.jsonl`) for UI reconstruction.
    ///
    /// Compaction drains messages from the model snapshot but never from this file,
    /// so display consumers use it to rebuild the pre-compaction history. Missing
    /// file = an empty transcript (a brand-new session has not flushed a turn yet).
    pub fn read_transcript_turns(
        &self,
        id: &str,
    ) -> SessionResult<Vec<super::transcript::TurnRecord>> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                .map_err(|e| io_at(&data_dir, e))?;
            let Some(bytes) = store
                .load_session_doc(id, "transcript")
                .map_err(|e| io_at(&data_dir, e))?
            else {
                return Ok(Vec::new());
            };
            let mut out = Vec::new();
            for line in bytes.split(|b| *b == b'\n') {
                if line.is_empty() {
                    continue;
                }
                if out.len() >= MAX_JSONL_LINES {
                    return Err(SessionStoreError::TooLarge {
                        kind: "transcript lines",
                        limit: MAX_JSONL_LINES,
                        actual: out.len() + 1,
                    });
                }
                if let Ok(record) = serde_json::from_slice::<super::transcript::TurnRecord>(line) {
                    out.push(record);
                }
            }
            return Ok(out);
        }
        let path = self.jsonl_path(id)?;
        let mut out = Vec::new();
        match for_each_jsonl_line_tolerant(&path, |line| {
            if out.len() >= MAX_JSONL_LINES {
                return Err(SessionStoreError::TooLarge {
                    kind: "transcript lines",
                    limit: MAX_JSONL_LINES,
                    actual: out.len() + 1,
                });
            }
            match serde_json::from_slice::<super::transcript::TurnRecord>(line) {
                Ok(record) => out.push(record),
                Err(error) => {
                    tracing::warn!(
                        target: "jeikcode_capabilities::session::manager",
                        session_id = id,
                        error = %error,
                        "skipping corrupt transcript line during recovery read"
                    );
                }
            }
            Ok(())
        }) {
            Ok(_) => Ok(out),
            Err(SessionStoreError::NotFound { .. }) => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn append_jsonl_line(&self, id: &str, line: &[u8]) -> SessionResult<()> {
        let path = self.jsonl_path(id)?;
        self.append_jsonl_line_at(id, &path, "transcript", line)
    }

    /// Bounded append to any session-owned JSONL file (transcript / display).
    pub(crate) fn append_jsonl_line_at(
        &self,
        id: &str,
        path: &Path,
        kind: &'static str,
        line: &[u8],
    ) -> SessionResult<()> {
        self.ensure_native_writable(id, "append transcript")?;
        if line.len() > MAX_JSONL_LINE_BYTES {
            return Err(SessionStoreError::TooLarge {
                kind: "transcript line",
                limit: MAX_JSONL_LINE_BYTES,
                actual: line.len(),
            });
        }
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            if let Some((doc_id, doc_kind)) =
                super::sqlite_engine::doc_kind_for_session_path(&self.root, path)
            {
                let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                    .map_err(|e| io_at(&data_dir, e))?;
                store
                    .append_session_doc_bytes(&doc_id, doc_kind, line, MAX_JSONL_BYTES)
                    .map_err(|e| io_at(&data_dir, e))?;
                if doc_kind == "display_log" {
                    let _ = store.index_display_jsonl_into_timeline(&doc_id, line, false);
                }
                return Ok(());
            }
        }
        fs::create_dir_all(&self.root).map_err(|e| io_at(&self.root, e))?;
        // Windows security software and indexers can briefly deny an open or
        // lock while inspecting a newly-updated file. Retry only those
        // pre-write operations: retrying write_all itself could duplicate a
        // partially-written JSONL record.
        let mut file = retry_transient_file_access(|| open_append_file(path))?;
        retry_transient_file_access(|| {
            fs2::FileExt::lock_exclusive(&file).map_err(|e| io_at(path, e))
        })?;
        let current = usize::try_from(file.metadata().map_err(|e| io_at(&path, e))?.len())
            .unwrap_or(usize::MAX);
        let next = current
            .checked_add(line.len())
            .ok_or(SessionStoreError::TooLarge {
                kind,
                limit: MAX_JSONL_BYTES,
                actual: usize::MAX,
            })?;
        if next > MAX_JSONL_BYTES {
            return Err(SessionStoreError::TooLarge {
                kind,
                limit: MAX_JSONL_BYTES,
                actual: next,
            });
        }
        file.write_all(line).map_err(|e| io_at(path, e))
    }

    /// 按单代 `.old` 轮转上限追加会话辅助 JSONL 文件，在 `.meta.lock` 下完成判定与轮转以兼容 Windows 文件锁。
    pub(crate) fn append_jsonl_rotating_at(
        &self,
        id: &str,
        path: &Path,
        kind: &'static str,
        line: &[u8],
        max_bytes: u64,
    ) -> SessionResult<()> {
        self.ensure_native_writable(id, "append rotating sidecar")?;
        if line.len() > MAX_JSONL_LINE_BYTES {
            return Err(SessionStoreError::TooLarge {
                kind,
                limit: MAX_JSONL_LINE_BYTES,
                actual: line.len(),
            });
        }
        self.with_meta_lock(id, || {
            fs::create_dir_all(&self.root).map_err(|e| io_at(&self.root, e))?;
            if let Ok(meta) = fs::metadata(path) {
                if meta.len().saturating_add(line.len() as u64) > max_bytes {
                    let mut old = path.as_os_str().to_owned();
                    old.push(".old");
                    let _ = fs::rename(path, PathBuf::from(old));
                }
            }
            let mut file = retry_transient_file_access(|| open_append_file(path))?;
            file.write_all(line).map_err(|e| io_at(path, e))
        })
    }

    pub(crate) fn read_bytes_bounded(
        &self,
        path: &Path,
        kind: &'static str,
        limit: usize,
    ) -> SessionResult<Vec<u8>> {
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            if let Some((doc_id, doc_kind)) =
                super::sqlite_engine::doc_kind_for_session_path(&self.root, path)
            {
                let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                    .map_err(|e| io_at(&data_dir, e))?;
                let bytes = store
                    .load_session_doc(&doc_id, doc_kind)
                    .map_err(|e| io_at(&data_dir, e))?
                    .ok_or_else(|| SessionStoreError::NotFound {
                        path: path.to_path_buf(),
                    })?;
                ensure_size(kind, bytes.len(), limit)?;
                return Ok(bytes);
            }
        }
        read_regular_file_bounded(path, kind, limit)
    }

    pub(crate) fn write_bytes_atomic(
        &self,
        path: &Path,
        bytes: &[u8],
        kind: &'static str,
        limit: usize,
    ) -> SessionResult<()> {
        ensure_size(kind, bytes.len(), limit)?;
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            if let Some((doc_id, doc_kind)) =
                super::sqlite_engine::doc_kind_for_session_path(&self.root, path)
            {
                let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                    .map_err(|e| io_at(&data_dir, e))?;
                store
                    .save_session_doc(&doc_id, doc_kind, bytes)
                    .map_err(|e| io_at(&data_dir, e))?;
                if doc_kind == "display_log" {
                    let _ = store.index_display_jsonl_into_timeline(&doc_id, bytes, true);
                }
                return Ok(());
            }
        }
        atomic_write(path, bytes)
    }

    /// Persist a rewritten `display_log` together with pre-extracted timeline rows
    /// so SQLite mode never re-parses the full multi-megabyte JSONL payload.
    pub(crate) fn write_display_log_with_timeline_rows(
        &self,
        path: &Path,
        bytes: &[u8],
        limit: usize,
        #[cfg(feature = "codeintel")] timeline_rows: Vec<super::sqlite_repo::TimelineIndexRow>,
        #[cfg(feature = "codeintel")] timeline_replace_all: bool,
    ) -> SessionResult<()> {
        ensure_size("display transcript", bytes.len(), limit)?;
        #[cfg(feature = "codeintel")]
        if let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root) {
            if let Some((doc_id, doc_kind)) =
                super::sqlite_engine::doc_kind_for_session_path(&self.root, path)
            {
                let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
                    .map_err(|e| io_at(&data_dir, e))?;
                store
                    .save_session_doc(&doc_id, doc_kind, bytes)
                    .map_err(|e| io_at(&data_dir, e))?;
                if doc_kind == "display_log" {
                    let row_count = timeline_rows.len() as u64;
                    let idx_started =
                        super::perf_trace::perf_trace_enabled().then(std::time::Instant::now);
                    let _ = store.index_timeline_rows(&doc_id, timeline_rows, timeline_replace_all);
                    if let Some(started) = idx_started {
                        super::perf_trace::record_op(
                            if timeline_replace_all {
                                "timeline_index:full"
                            } else {
                                "timeline_index:delta"
                            },
                            Some(&doc_id),
                            row_count,
                            started.elapsed().as_secs_f64() * 1000.0,
                        );
                    }
                }
                return Ok(());
            }
        }
        atomic_write(path, bytes)
    }

    /// Splice only the tail of a chunked SQLite `display_log` and delta-index changed timeline rows.
    /// Returns `Ok(false)` when not in chunked SQLite mode so the caller falls back to full rewrite.
    #[cfg(feature = "codeintel")]
    pub(crate) fn splice_display_log_tail_with_timeline_rows(
        &self,
        path: &Path,
        splice_offset: u64,
        tail_bytes: &[u8],
        limit: usize,
        timeline_rows: Vec<super::sqlite_repo::TimelineIndexRow>,
    ) -> SessionResult<bool> {
        let Some((data_dir, _)) = super::sqlite_engine::sqlite_context_for_bucket(&self.root)
        else {
            return Ok(false);
        };
        let Some((doc_id, doc_kind)) =
            super::sqlite_engine::doc_kind_for_session_path(&self.root, path)
        else {
            return Ok(false);
        };
        if doc_kind != "display_log" {
            return Ok(false);
        }
        let store = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir)
            .map_err(|e| io_at(&data_dir, e))?;
        let spliced = store
            .splice_session_doc_tail(&doc_id, doc_kind, splice_offset, tail_bytes, limit)
            .map_err(|e| io_at(&data_dir, e))?;
        if !spliced {
            return Ok(false);
        }
        let row_count = timeline_rows.len() as u64;
        let idx_started = super::perf_trace::perf_trace_enabled().then(std::time::Instant::now);
        let _ = store.index_timeline_rows(&doc_id, timeline_rows, false);
        if let Some(started) = idx_started {
            super::perf_trace::record_op(
                "timeline_index:delta",
                Some(&doc_id),
                row_count,
                started.elapsed().as_secs_f64() * 1000.0,
            );
        }
        Ok(true)
    }

    fn ensure_native_writable(&self, id: &str, operation: &'static str) -> SessionResult<()> {
        match self.read_meta(id) {
            Ok(meta) if meta.owner == StorageOwner::Legacy => {
                Err(SessionStoreError::OwnershipConflict {
                    id: id.to_string(),
                    owner: StorageOwner::Legacy,
                    operation,
                })
            }
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            // A corrupt historical meta cannot prove `owner=legacy`. Snapshot/
            // sidecar writes remain non-authoritative staging while the bad meta
            // stays in place; metadata mutation itself still fails closed.
            Err(SessionStoreError::Corrupt { .. }) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

/// One cached whole-root scan, keyed by `sessions_root`. `sig` is the cheap
/// directory fingerprint (see `catalog_signature`); when it matches, the scan
/// hasn't changed on disk and we can hand back the cached copy instead of
/// re-reading + re-parsing every `*.meta`. The scan is shared behind an `Arc`
/// so a hit clones the (small) `CatalogScan` once rather than the map value.
struct CachedCatalog {
    sig: u64,
    scan: Arc<CatalogScan>,
    /// Wall-clock guard so repeated list/detail requests within the same second
    /// don't each walk the whole sessions tree just to recompute the signature.
    checked_at: std::time::Instant,
}

const CATALOG_DISK_VERSION: u32 = 3;

/// On-disk snapshot of the same scan. It is only reused when the cheap
/// `catalog_signature` still matches and the schema version matches, so
/// catalog scanner upgrades or rewind/delete/edit never serve stale diagnostics.
#[derive(Serialize, Deserialize)]
struct DiskCatalog {
    #[serde(default)]
    version: u32,
    sig: u64,
    scan: CatalogScan,
}

fn catalog_index_path(sessions_root: &Path) -> PathBuf {
    sessions_root.join(".catalog-index.json")
}

fn is_catalog_index_entry(name: &str) -> bool {
    name == ".catalog-index.json" || name.starts_with(".catalog-index.")
}

fn load_disk_catalog(sessions_root: &Path, sig: u64) -> Option<CatalogScan> {
    let bytes = fs::read(catalog_index_path(sessions_root)).ok()?;
    let disk: DiskCatalog = serde_json::from_slice(&bytes).ok()?;
    (disk.version == CATALOG_DISK_VERSION && disk.sig == sig).then_some(disk.scan)
}

fn save_disk_catalog(sessions_root: &Path, sig: u64, scan: &CatalogScan) {
    static CATALOG_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = catalog_index_path(sessions_root);
    let seq = CATALOG_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".catalog-index.{}.{seq}.tmp", std::process::id()));
    let Ok(bytes) = serde_json::to_vec(&DiskCatalog {
        version: CATALOG_DISK_VERSION,
        sig,
        scan: scan.clone(),
    }) else {
        return;
    };
    if fs::write(&tmp, bytes).is_ok() {
        #[cfg(windows)]
        let rename_res = match fs::rename(&tmp, &path) {
            Ok(()) => Ok(()),
            Err(_) => {
                let _ = fs::remove_file(&path);
                fs::rename(&tmp, &path)
            }
        };
        #[cfg(not(windows))]
        let rename_res = fs::rename(&tmp, &path);
        if rename_res.is_err() {
            let _ = fs::remove_file(&tmp);
        }
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

/// 复制/移动分叉后，同步重写注入上下文里的 `Current session ID` 与当前工作目录：
/// - 将所有 `Current session ID: <source_id>` 及历史继承的 `Current session ID: <old_id>` 替换为 `<destination_id>`；
/// - 若传入目标工作目录，仅在系统提示词（`<environment>`、`=== SESSION BASELINE ===`、
///   `=== SESSION CONTEXT ===`）及合成消息中更新工作路径，跨工作区迁移时移除旧仓库遗留的 `- Git branch:`；
/// - 绝不改写普通用户或助手历史正文中的内容。
fn rewrite_fork_context_in_messages(
    messages: &mut [Message],
    source_id: &str,
    destination_id: &str,
    target_working_dir_display: Option<&str>,
    dir_changed: bool,
) {
    let sid_prefix = crate::session::status_reminder::SESSION_ID_PREFIX;
    let old_sid_marker = format!("{sid_prefix}{source_id}");
    let new_sid_marker = format!("{sid_prefix}{destination_id}");
    for msg in messages {
        if (msg.role == Role::User || msg.synthetic || msg.text.contains("<system-reminder>"))
            && msg.text.contains(sid_prefix)
        {
            let rewritten = crate::session::status_reminder::rewrite_session_id_in_text(
                &msg.text,
                destination_id,
            );
            if rewritten != msg.text {
                msg.text = rewritten;
            }
        } else if msg.text.contains(&old_sid_marker) {
            msg.text = msg.text.replace(&old_sid_marker, &new_sid_marker);
        }
        let Some(new_cwd) = target_working_dir_display else {
            continue;
        };
        if msg.role != Role::System && !msg.synthetic {
            continue;
        }
        let has_env_tag = msg.role == Role::System && msg.text.contains("<environment>");
        let needs_cwd_rewrite = msg.text.contains("- Project working directory:")
            || msg.text.contains("Working directory:")
            || (dir_changed && has_env_tag && msg.text.contains("- Git branch:"))
            || (dir_changed
                && msg
                    .text
                    .contains("Note: your current working directory is "));
        if !needs_cwd_rewrite {
            continue;
        }
        let mut rebuilt = Vec::new();
        for raw_line in msg.text.split('\n') {
            let (line, cr) = match raw_line.strip_suffix('\r') {
                Some(stripped) => (stripped, "\r"),
                None => (raw_line, ""),
            };
            let trimmed_start = line.trim_start();
            let indent = &line[..line.len() - trimmed_start.len()];
            if trimmed_start.starts_with("- Project working directory:") {
                let is_backticked_sentence =
                    trimmed_start.trim_end().ends_with('.') && trimmed_start.contains('`');
                if trimmed_start.contains(" (project config under `./` or `./.jeikcode/`).") {
                    rebuilt.push(format!(
                        "{indent}- Project working directory: `{new_cwd}` (project config under `./` or `./.jeikcode/`).{cr}"
                    ));
                } else if is_backticked_sentence {
                    rebuilt.push(format!(
                        "{indent}- Project working directory: `{new_cwd}`.{cr}"
                    ));
                } else {
                    rebuilt.push(format!(
                        "{indent}- Project working directory: {new_cwd}{cr}"
                    ));
                }
            } else if trimmed_start.starts_with("Working directory:") {
                rebuilt.push(format!("{indent}Working directory: {new_cwd}{cr}"));
            } else if dir_changed && has_env_tag && trimmed_start.starts_with("- Git branch:") {
                continue;
            } else if dir_changed
                && trimmed_start.contains("Note: your current working directory is ")
            {
                if let Some(idx) = trimmed_start.find("Note: your current working directory is ") {
                    let prefix = &trimmed_start[..idx];
                    rebuilt.push(format!(
                        "{indent}{prefix}Note: your current working directory is {new_cwd}{cr}"
                    ));
                } else {
                    rebuilt.push(format!("{line}{cr}"));
                }
            } else {
                rebuilt.push(format!("{line}{cr}"));
            }
        }
        msg.text = rebuilt.join("\n");
    }
}

fn catalog_cache() -> &'static Mutex<HashMap<PathBuf, CachedCatalog>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedCatalog>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Non-blocking summary of manager-level in-memory caches (`catalog`, `inflight`).
pub fn memory_stats_json() -> serde_json::Value {
    let (catalog_entries, catalog_rows) = match catalog_cache().try_lock() {
        Ok(guard) => (
            Some(guard.len()),
            Some(
                guard
                    .values()
                    .map(|v| v.scan.entries.len() + v.scan.diagnostics.len())
                    .sum::<usize>(),
            ),
        ),
        Err(_) => (None, None),
    };
    #[cfg(feature = "codeintel")]
    let (inflight_valid_entries, inflight_snap_entries, inflight_snap_messages) = {
        let valid_len = inflight_validity_cache().try_lock().ok().map(|g| g.len());
        let (snap_len, snap_msgs) = match inflight_snapshot_cache().try_lock() {
            Ok(guard) => (
                Some(guard.len()),
                Some(
                    guard
                        .values()
                        .map(|v| v.checkpoint.snapshot.messages.len())
                        .sum::<usize>(),
                ),
            ),
            Err(_) => (None, None),
        };
        (valid_len, snap_len, snap_msgs)
    };
    #[cfg(not(feature = "codeintel"))]
    let (inflight_valid_entries, inflight_snap_entries, inflight_snap_messages): (
        Option<usize>,
        Option<usize>,
        Option<usize>,
    ) = (None, None, None);
    serde_json::json!({
        "catalog_cache_entries": catalog_entries,
        "catalog_cache_rows": catalog_rows,
        "inflight_validity_entries": inflight_valid_entries,
        "inflight_snapshot_entries": inflight_snap_entries,
        "inflight_snapshot_messages": inflight_snap_messages,
    })
}

fn invalidate_catalog_cache_for_bucket(bucket_dir: &Path) {
    if let Some(sessions_root) = bucket_dir.parent() {
        catalog_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(sessions_root);
    }
}

/// Drop the whole-root scan cache. Tests that mutate files under a root and
/// re-scan within the same second (below mtime resolution, same file size)
/// call this so the stale-detection edge case can't flake the assertion.
#[cfg(test)]
pub(crate) fn clear_catalog_cache() {
    catalog_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
}

/// Cheap fingerprint of everything under `sessions_root` that could change the
/// catalog: for every file in every bucket, fold `(bucket, filename, mtime,
/// len)` into an order-independent accumulator. It `stat`s but never OPENS or
/// PARSES a file — that's the whole point (the full scan reads + JSON-parses
/// every `*.meta`). Any add / remove / rename / in-place rewrite (which bumps
/// mtime and/or len) changes the fingerprint, so the cache self-invalidates on
/// a change made by ANY process — no explicit invalidation wiring to forget.
fn catalog_signature(sessions_root: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut acc: u64 = 0;
    let Ok(buckets) = fs::read_dir(sessions_root) else {
        return 0;
    };
    for bucket in buckets.flatten() {
        if !bucket.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let bucket_name = bucket.file_name();
        let Ok(files) = fs::read_dir(bucket.path()) else {
            continue;
        };
        for file in files.flatten() {
            let file_name = file.file_name();
            let name_str = file_name.to_string_lossy();
            // 仅对目录清单真正消费的文件调用 stat，跳过辅助日志、索引与锁文件。
            if name_str.starts_with('.')
                || name_str.ends_with(".lock")
                || name_str.ends_with(".lease")
                || name_str.ends_with(".tmp")
                || is_auxiliary_session_artifact(&name_str)
            {
                continue;
            }
            let Ok(md) = file.metadata() else {
                continue;
            };
            if !md.is_file() {
                continue;
            }
            let mtime = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            let mut h = std::collections::hash_map::DefaultHasher::new();
            bucket_name.hash(&mut h);
            file_name.hash(&mut h);
            mtime.hash(&mut h);
            md.len().hash(&mut h);
            // Commutative fold: read_dir order is not stable across calls, so
            // the combine step must not depend on iteration order.
            acc = acc.wrapping_add(h.finish());
        }
    }
    acc
}

/// Cache wrapper around [`scan_catalog_root`]. On a fingerprint hit, returns a
/// clone of the cached scan (skips reading + parsing every `*.meta`); on a
/// miss, does the real scan and stores it. Kept out of the daemon serialize
/// layer so every catalog consumer (TUI `/resume`, `/sessions`, search) shares
/// one cache. Callers are unchanged — this is a transparent speedup.
///
/// NOTE: a hit still pays the `catalog_signature` walk (O(N `stat`s), NOT O(1))
/// — it saves the read + JSON-parse of every `*.meta`, and now can also reuse a
/// signature-validated on-disk snapshot across process restarts. Rewind/delete/
/// edit changes mtime or size, so the snapshot self-invalidates; no TTL-only
/// stale catalog is ever served.
fn scan_catalog_cached(sessions_root: &Path) -> CatalogScan {
    #[cfg(feature = "codeintel")]
    if let Some(data_dir) = super::sqlite_engine::sqlite_data_dir_for_sessions_root(sessions_root) {
        if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
            if let Ok(sig) = store.catalog_signature() {
                {
                    let cache = catalog_cache()
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if let Some(cached) = cache.get(sessions_root) {
                        if cached.sig == sig {
                            return (*cached.scan).clone();
                        }
                    }
                }
                let mut scan = CatalogScan::default();
                if let Ok(rows) = store.list_catalog_rows() {
                    for row in rows {
                        let origin = match row.origin.as_str() {
                            "scheduled" => SessionOrigin::Scheduled,
                            "protocol" => SessionOrigin::Protocol,
                            "subagent" => SessionOrigin::Subagent,
                            _ => SessionOrigin::Manual,
                        };
                        scan.entries.push(CatalogEntry {
                            id: row.id,
                            name: row.name,
                            fork_root_id: row.fork_root_id,
                            project_bucket: row.project_bucket,
                            working_dir: crate::pathnorm::strip_verbatim_path(Path::new(
                                &row.working_dir,
                            )),
                            created_at_ms: row.created_at_ms,
                            updated_at_ms: row.updated_at_ms,
                            message_count: row.message_count as usize,
                            turn_count: row.turn_count as usize,
                            preferred_model: row.preferred_model,
                            approval_mode: row.approval_mode,
                            reasoning_effort: row.reasoning_effort,
                            thinking_budget: row.thinking_budget,
                            origin,
                            presence: CatalogPresence::NativeOnly,
                        });
                    }
                }
                scan.entries.sort_by(|a, b| {
                    b.updated_at_ms
                        .cmp(&a.updated_at_ms)
                        .then_with(|| a.project_bucket.cmp(&b.project_bucket))
                        .then_with(|| a.id.cmp(&b.id))
                });
                catalog_cache()
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(
                        sessions_root.to_path_buf(),
                        CachedCatalog {
                            sig,
                            scan: Arc::new(scan.clone()),
                            checked_at: std::time::Instant::now(),
                        },
                    );
                return scan;
            }
        }
        return CatalogScan::default();
    }
    // Production: a very short reuse window absorbs the multi-tab/multi-request
    // burst on session switches without hiding a new session for long. Tests use
    // zero so writes are observed immediately.
    #[cfg(not(test))]
    const CACHE_REUSE: std::time::Duration = std::time::Duration::from_millis(750);
    #[cfg(test)]
    const CACHE_REUSE: std::time::Duration = std::time::Duration::ZERO;

    {
        let cache = catalog_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(cached) = cache.get(sessions_root) {
            if cached.checked_at.elapsed() < CACHE_REUSE {
                return (*cached.scan).clone();
            }
        }
    }
    let sig = catalog_signature(sessions_root);
    {
        let mut cache = catalog_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(cached) = cache.get_mut(sessions_root) {
            if cached.sig == sig {
                cached.checked_at = std::time::Instant::now();
                return (*cached.scan).clone();
            }
        }
    }
    // Cross-process/restart reuse. Signature matching means file additions,
    // deletions, rewind edits, or length changes all invalidate this snapshot.
    if let Some(disk) = load_disk_catalog(sessions_root, sig) {
        catalog_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                sessions_root.to_path_buf(),
                CachedCatalog {
                    sig,
                    scan: Arc::new(disk.clone()),
                    checked_at: std::time::Instant::now(),
                },
            );
        return disk;
    }
    // Miss: the lock is intentionally NOT held across the (slow) scan.
    let scan = scan_catalog_root(sessions_root);
    save_disk_catalog(sessions_root, sig, &scan);
    let arc = Arc::new(scan.clone());
    catalog_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(
            sessions_root.to_path_buf(),
            CachedCatalog {
                sig,
                scan: arc,
                checked_at: std::time::Instant::now(),
            },
        );
    scan
}

/// Single source of truth describing every session-scoped filename suffix inside a project bucket.
///
/// Entries MUST stay sorted longest-suffix-first so composite suffixes (e.g. `.display.idx.jsonl`,
/// `.trace.jsonl.old`) always match before shorter generic suffixes (`.jsonl`, `.json`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionSidecarSpec {
    pub suffix: &'static str,
    /// Auxiliary files are skipped by `scan_catalog_root` so they never mint fake legacy entries.
    pub is_auxiliary: bool,
    /// Removed by `SessionManager::delete` (lock/lease inodes are intentionally excluded).
    pub delete_on_session_delete: bool,
}

pub const SESSION_SIDECAR_SPECS: &[SessionSidecarSpec] = &[
    SessionSidecarSpec {
        suffix: ".pending_permission.json",
        is_auxiliary: true,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".model-switches.jsonl",
        is_auxiliary: true,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".display.meta.json",
        is_auxiliary: true,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".display.idx.jsonl",
        is_auxiliary: true,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".toolmetrics.jsonl",
        is_auxiliary: true,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".snapshot.inflight",
        is_auxiliary: false,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".trace.jsonl.old",
        is_auxiliary: true,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".rewind.txn.json",
        is_auxiliary: false,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".precompact.json",
        is_auxiliary: true,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".telemetry.json",
        is_auxiliary: true,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".display.jsonl",
        is_auxiliary: true,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".request.json",
        is_auxiliary: true,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".rewind.json",
        is_auxiliary: false,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".trace.jsonl",
        is_auxiliary: true,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".images.json",
        is_auxiliary: true,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".tasks.json",
        is_auxiliary: true,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".snapshot",
        is_auxiliary: false,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".ui.json",
        is_auxiliary: false,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".jsonl",
        is_auxiliary: false,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".meta",
        is_auxiliary: false,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".todo",
        is_auxiliary: true,
        delete_on_session_delete: true,
    },
    SessionSidecarSpec {
        suffix: ".json",
        is_auxiliary: false,
        delete_on_session_delete: true,
    },
];

/// Strip the longest registered session suffix from `name`, returning `(session_id, spec)`.
pub fn strip_session_suffix(name: &str) -> Option<(&str, &'static SessionSidecarSpec)> {
    SESSION_SIDECAR_SPECS
        .iter()
        .find_map(|spec| name.strip_suffix(spec.suffix).map(|id| (id, spec)))
}

/// Return `true` when `name` is a registered session-owned auxiliary artifact.
pub fn is_auxiliary_session_artifact(name: &str) -> bool {
    SESSION_SIDECAR_SPECS
        .iter()
        .any(|spec| spec.is_auxiliary && name.ends_with(spec.suffix))
}

/// Bounded JSONL tail reader shared across observability sidecars.
/// When seeking into the middle of the file, the first partial fragment is always dropped.
pub(crate) fn read_jsonl_tail_lines(path: &Path, max_bytes: u64) -> SessionResult<Vec<String>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(io_at(path, source)),
    };
    let len = file.metadata().map_err(|source| io_at(path, source))?.len();
    let start = len.saturating_sub(max_bytes);
    if start > 0 {
        file.seek(SeekFrom::Start(start))
            .map_err(|source| io_at(path, source))?;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|source| io_at(path, source))?;
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines();
    if start > 0 {
        // 尾读起点可能落在行首或行中，无条件丢弃首个片段（若正好落在 `{` 后半行也绝不能误解析）。
        let _ = lines.next();
    }
    Ok(lines.map(str::to_string).collect())
}

/// Session-owned auxiliary artifacts live in the same project bucket, but their
/// filename stem is `<session-id>.<role>`, not a session id. The generic
/// `.json` / `.jsonl` fallbacks in [`scan_catalog_root`] would otherwise mint
/// fake catalog sources such as `<id>.display` and report them as damaged
/// legacy sessions or orphan sidecars.
///
/// `display.jsonl` is written at prompt admission, BEFORE a brand-new `/chat`
/// session has a `.meta`. Those false diagnostics then prefix-matched the real
/// id in the daemon lookup and blocked the first turn with
/// "matches multiple damaged catalog entries".
fn session_auxiliary_artifact(name: &str) -> bool {
    is_auxiliary_session_artifact(name)
}

fn scan_catalog_root(sessions_root: &Path) -> CatalogScan {
    let mut scan = CatalogScan::default();
    let mut sessions: BTreeMap<(String, String), CatalogAggregate> = BTreeMap::new();
    let mut native_meta_ids = BTreeSet::new();
    let mut native_sidecars = BTreeMap::new();
    let buckets = match fs::read_dir(sessions_root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return scan,
        Err(error) => {
            scan.diagnostics.push(io_catalog_diagnostic(
                None,
                sessions_root.to_path_buf(),
                error,
            ));
            return scan;
        }
    };

    for bucket_result in buckets {
        let bucket_entry = match bucket_result {
            Ok(entry) => entry,
            Err(error) => {
                scan.diagnostics.push(io_catalog_diagnostic(
                    None,
                    sessions_root.to_path_buf(),
                    error,
                ));
                continue;
            }
        };
        let bucket_path = bucket_entry.path();
        let bucket = match bucket_entry.file_name().into_string() {
            Ok(bucket) if is_catalog_index_entry(&bucket) => continue,
            Ok(bucket) if valid_project_bucket(&bucket) => bucket,
            Ok(bucket) => {
                scan.diagnostics.push(CatalogDiagnostic {
                    project_bucket: Some(bucket),
                    path: bucket_path,
                    kind: CatalogDiagnosticKind::InvalidId,
                    message: "project bucket must be exactly 16 ASCII hex characters".into(),
                });
                continue;
            }
            Err(_) => {
                scan.diagnostics.push(CatalogDiagnostic {
                    project_bucket: None,
                    path: bucket_path,
                    kind: CatalogDiagnosticKind::InvalidId,
                    message: "project bucket name is not valid UTF-8".into(),
                });
                continue;
            }
        };
        match bucket_entry.file_type() {
            Ok(file_type) if file_type.is_dir() => {}
            Ok(_) => {
                scan.diagnostics.push(CatalogDiagnostic {
                    project_bucket: Some(bucket),
                    path: bucket_path,
                    kind: CatalogDiagnosticKind::UnsafeFile,
                    message: "project bucket is not a directory".into(),
                });
                continue;
            }
            Err(error) => {
                scan.diagnostics
                    .push(io_catalog_diagnostic(Some(bucket), bucket_path, error));
                continue;
            }
        }

        let files = match fs::read_dir(&bucket_path) {
            Ok(entries) => entries,
            Err(error) => {
                scan.diagnostics
                    .push(io_catalog_diagnostic(Some(bucket), bucket_path, error));
                continue;
            }
        };
        let manager = SessionManager::with_root(&bucket_path);
        for file_result in files {
            let file_entry = match file_result {
                Ok(entry) => entry,
                Err(error) => {
                    scan.diagnostics.push(io_catalog_diagnostic(
                        Some(bucket.clone()),
                        bucket_path.clone(),
                        error,
                    ));
                    continue;
                }
            };
            let path = file_entry.path();
            let name = match file_entry.file_name().into_string() {
                Ok(name) => name,
                Err(_) => {
                    scan.diagnostics.push(CatalogDiagnostic {
                        project_bucket: Some(bucket.clone()),
                        path,
                        kind: CatalogDiagnosticKind::InvalidId,
                        message: "session filename is not valid UTF-8".into(),
                    });
                    continue;
                }
            };
            // Display logs, their index/meta and other session-owned auxiliary
            // files are not catalog sources. Skip them BEFORE the generic
            // suffix parsing so a healthy session never produces fake
            // `<id>.display` sidecars or `<id>.display.meta` legacy entries.
            if session_auxiliary_artifact(&name) {
                continue;
            }
            let direct_sidecar_id = name
                .strip_suffix(".snapshot")
                .or_else(|| name.strip_suffix(".jsonl"))
                .or_else(|| name.strip_suffix(".rewind.txn.json"))
                .or_else(|| name.strip_suffix(".rewind.json"));
            if let Some(id) = direct_sidecar_id {
                match file_entry.file_type() {
                    Ok(file_type) if file_type.is_file() => {}
                    Ok(_) => {
                        scan.diagnostics.push(CatalogDiagnostic {
                            project_bucket: Some(bucket.clone()),
                            path,
                            kind: CatalogDiagnosticKind::UnsafeFile,
                            message: "native session sidecar is not a regular file".into(),
                        });
                        continue;
                    }
                    Err(error) => {
                        scan.diagnostics.push(io_catalog_diagnostic(
                            Some(bucket.clone()),
                            path,
                            error,
                        ));
                        continue;
                    }
                }
                if let Err(error) = validate_session_id(id) {
                    scan.diagnostics.push(catalog_diagnostic_from_error(
                        Some(bucket.clone()),
                        path,
                        error,
                    ));
                    continue;
                }
                native_sidecars
                    .entry((bucket.clone(), id.to_string()))
                    .or_insert(path);
                continue;
            }
            let source = if let Some(id) = name.strip_suffix(".meta") {
                Some((id, false))
            } else if let Some(id) = name.strip_suffix(".json") {
                if let Some(presentation_id) = name.strip_suffix(".ui.json") {
                    let has_native_companion =
                        ["meta", "snapshot", "jsonl"].iter().any(|extension| {
                            bucket_path
                                .join(format!("{presentation_id}.{extension}"))
                                .symlink_metadata()
                                .is_ok()
                        });
                    if has_native_companion {
                        None
                    } else {
                        Some((id, true))
                    }
                } else {
                    Some((id, true))
                }
            } else {
                None
            };
            let Some((id, legacy)) = source else {
                continue;
            };
            match file_entry.file_type() {
                Ok(file_type) if file_type.is_file() => {}
                Ok(_) => {
                    scan.diagnostics.push(CatalogDiagnostic {
                        project_bucket: Some(bucket.clone()),
                        path,
                        kind: CatalogDiagnosticKind::UnsafeFile,
                        message: "catalog source is not a regular file".into(),
                    });
                    continue;
                }
                Err(error) => {
                    scan.diagnostics
                        .push(io_catalog_diagnostic(Some(bucket.clone()), path, error));
                    continue;
                }
            }
            if let Err(error) = validate_session_id(id) {
                scan.diagnostics.push(catalog_diagnostic_from_error(
                    Some(bucket.clone()),
                    path,
                    error,
                ));
                continue;
            }

            let key = (bucket.clone(), id.to_string());
            if legacy {
                match read_legacy_catalog_meta(&path, id) {
                    Ok(meta) => sessions.entry(key).or_default().legacy = Some(meta),
                    Err(error) => scan.diagnostics.push(catalog_diagnostic_from_error(
                        Some(bucket.clone()),
                        path,
                        error,
                    )),
                }
            } else {
                native_meta_ids.insert(key.clone());
                match manager.read_meta(id) {
                    Ok(meta) => sessions.entry(key).or_default().native = Some(meta),
                    Err(error) => scan.diagnostics.push(catalog_diagnostic_from_error(
                        Some(bucket.clone()),
                        path,
                        error,
                    )),
                }
            }
        }
    }

    for (key, path) in native_sidecars {
        if !native_meta_ids.contains(&key) {
            scan.diagnostics.push(CatalogDiagnostic {
                project_bucket: Some(key.0),
                path,
                kind: CatalogDiagnosticKind::Corrupt,
                message: format!("native session {:?} has sidecars but no metadata", key.1),
            });
        }
    }

    scan.entries = sessions
        .into_iter()
        .filter_map(|((project_bucket, id), sources)| catalog_entry(project_bucket, id, sources))
        .collect();
    scan.entries.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| a.id.cmp(&b.id))
            .then_with(|| a.project_bucket.cmp(&b.project_bucket))
    });
    scan.diagnostics.sort_by(|a, b| a.path.cmp(&b.path));
    scan
}

fn scan_single_session_in_bucket(
    sessions_root: &Path,
    project_bucket: &str,
    id: &str,
) -> CatalogScan {
    let mut scan = CatalogScan::default();
    if !valid_project_bucket(project_bucket) || validate_session_id(id).is_err() {
        return scan;
    }
    #[cfg(feature = "codeintel")]
    if let Some(data_dir) = super::sqlite_engine::sqlite_data_dir_for_sessions_root(sessions_root) {
        if let Ok(store) = super::sqlite_repo::SqliteSessionStore::open_shared(&data_dir) {
            if store
                .session_belongs_to_bucket(id, project_bucket)
                .unwrap_or(false)
            {
                if let Ok(Some(json)) = store.load_raw_meta_json(id) {
                    if let Ok(meta) = deserialize::<SessionMeta>(json.as_bytes(), "session meta") {
                        if meta.v <= META_VERSION && validate_meta(&meta).is_ok() {
                            if let Some(entry) = catalog_entry(
                                project_bucket.to_string(),
                                id.to_string(),
                                CatalogAggregate {
                                    native: Some(meta),
                                    legacy: None,
                                },
                            ) {
                                scan.entries.push(entry);
                            }
                        }
                    }
                }
            }
        }
        return scan;
    }
    let bucket_path = sessions_root.join(project_bucket);
    match fs::symlink_metadata(&bucket_path) {
        Ok(meta) if meta.file_type().is_dir() => {}
        Ok(_) => {
            scan.diagnostics.push(CatalogDiagnostic {
                project_bucket: Some(project_bucket.to_string()),
                path: bucket_path,
                kind: CatalogDiagnosticKind::UnsafeFile,
                message: "project bucket is not a directory".into(),
            });
            return scan;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return scan,
        Err(error) => {
            scan.diagnostics.push(io_catalog_diagnostic(
                Some(project_bucket.to_string()),
                bucket_path,
                error,
            ));
            return scan;
        }
    }

    let manager = SessionManager::with_root(&bucket_path);
    let mut sources = CatalogAggregate::default();

    let meta_path = bucket_path.join(format!("{id}.meta"));
    match fs::symlink_metadata(&meta_path) {
        Ok(md) if md.file_type().is_file() => match manager.read_meta(id) {
            Ok(meta) => sources.native = Some(meta),
            Err(error) => scan.diagnostics.push(catalog_diagnostic_from_error(
                Some(project_bucket.to_string()),
                meta_path,
                error,
            )),
        },
        Ok(_) => scan.diagnostics.push(CatalogDiagnostic {
            project_bucket: Some(project_bucket.to_string()),
            path: meta_path,
            kind: CatalogDiagnosticKind::UnsafeFile,
            message: "catalog source is not a regular file".into(),
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => scan.diagnostics.push(io_catalog_diagnostic(
            Some(project_bucket.to_string()),
            meta_path,
            error,
        )),
    }

    let legacy_path = bucket_path.join(format!("{id}.json"));
    let skip_ui_presentation = id.strip_suffix(".ui").is_some_and(|presentation_id| {
        ["meta", "snapshot", "jsonl"].iter().any(|ext| {
            bucket_path
                .join(format!("{presentation_id}.{ext}"))
                .symlink_metadata()
                .is_ok()
        })
    });
    if !skip_ui_presentation {
        match fs::symlink_metadata(&legacy_path) {
            Ok(md) if md.file_type().is_file() => {
                match read_legacy_catalog_meta(&legacy_path, id) {
                    Ok(meta) => sources.legacy = Some(meta),
                    Err(error) => scan.diagnostics.push(catalog_diagnostic_from_error(
                        Some(project_bucket.to_string()),
                        legacy_path,
                        error,
                    )),
                }
            }
            Ok(_) => scan.diagnostics.push(CatalogDiagnostic {
                project_bucket: Some(project_bucket.to_string()),
                path: legacy_path,
                kind: CatalogDiagnosticKind::UnsafeFile,
                message: "catalog source is not a regular file".into(),
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => scan.diagnostics.push(io_catalog_diagnostic(
                Some(project_bucket.to_string()),
                legacy_path,
                error,
            )),
        }
    }

    if sources.native.is_none() {
        for suffix in [".snapshot", ".jsonl", ".rewind.txn.json", ".rewind.json"] {
            let sidecar_path = bucket_path.join(format!("{id}{suffix}"));
            match fs::symlink_metadata(&sidecar_path) {
                Ok(md) if md.file_type().is_file() => {
                    scan.diagnostics.push(CatalogDiagnostic {
                        project_bucket: Some(project_bucket.to_string()),
                        path: sidecar_path,
                        kind: CatalogDiagnosticKind::Corrupt,
                        message: format!("native session {id:?} has sidecars but no metadata"),
                    });
                    break;
                }
                Ok(_) => {
                    scan.diagnostics.push(CatalogDiagnostic {
                        project_bucket: Some(project_bucket.to_string()),
                        path: sidecar_path,
                        kind: CatalogDiagnosticKind::UnsafeFile,
                        message: "native session sidecar is not a regular file".into(),
                    });
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    scan.diagnostics.push(io_catalog_diagnostic(
                        Some(project_bucket.to_string()),
                        sidecar_path,
                        error,
                    ));
                    break;
                }
            }
        }
    }

    if let Some(entry) = catalog_entry(project_bucket.to_string(), id.to_string(), sources) {
        scan.entries.push(entry);
    }
    scan.diagnostics.sort_by(|a, b| a.path.cmp(&b.path));
    scan
}

fn valid_project_bucket(bucket: &str) -> bool {
    bucket.len() == 16 && bucket.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn migrate_sessions_from(legacy_root: &Path, target_root: &Path) -> SessionResult<usize> {
    if !legacy_root.exists() {
        return Ok(0);
    }
    if target_root.exists() {
        let mut entries = fs::read_dir(target_root).map_err(|error| io_at(target_root, error))?;
        if entries.next().is_some() {
            return Ok(0);
        }
    }

    let mut copies = Vec::new();
    for bucket_entry in fs::read_dir(legacy_root).map_err(|error| io_at(legacy_root, error))? {
        let bucket_entry = bucket_entry.map_err(|error| io_at(legacy_root, error))?;
        let bucket_path = bucket_entry.path();
        let file_type = bucket_entry
            .file_type()
            .map_err(|error| io_at(&bucket_path, error))?;
        if !file_type.is_dir() {
            continue;
        }
        let bucket = bucket_entry.file_name().to_string_lossy().into_owned();
        if !valid_project_bucket(&bucket) {
            return Err(SessionStoreError::UnsafeFile {
                path: bucket_path,
                reason: "legacy session bucket is not a 16-character hex id",
            });
        }
        for file_entry in fs::read_dir(&bucket_path).map_err(|error| io_at(&bucket_path, error))? {
            let file_entry = file_entry.map_err(|error| io_at(&bucket_path, error))?;
            let source = file_entry.path();
            if !file_entry
                .file_type()
                .map_err(|error| io_at(&source, error))?
                .is_file()
            {
                return Err(SessionStoreError::UnsafeFile {
                    path: source,
                    reason: "legacy session artifact is not a regular file",
                });
            }
            copies.push((
                source,
                target_root.join(&bucket).join(file_entry.file_name()),
            ));
        }
    }

    for (source, target) in &copies {
        let parent = target.parent().expect("session target always has a bucket");
        fs::create_dir_all(parent).map_err(|error| io_at(parent, error))?;
        let mut input = File::open(source).map_err(|error| io_at(source, error))?;
        let mut output = OpenOptions::new();
        output.create_new(true).write(true);
        set_private_create_mode(&mut output);
        let mut output = output.open(target).map_err(|error| io_at(target, error))?;
        ensure_private_file_permissions(target, &output)?;
        io::copy(&mut input, &mut output).map_err(|error| io_at(target, error))?;
        output.sync_all().map_err(|error| io_at(target, error))?;
    }
    Ok(copies.len())
}

fn read_legacy_catalog_meta(path: &Path, expected_id: &str) -> SessionResult<LegacyCatalogMeta> {
    let bytes = read_regular_file_bounded(path, "legacy session", MAX_LEGACY_SESSION_BYTES)?;
    let meta: LegacyCatalogMeta = deserialize(&bytes, "legacy session")?;
    validate_session_id(&meta.id)?;
    validate_string("legacy session name", &meta.name, MAX_STORED_STRING_BYTES)?;
    validate_string(
        "legacy working directory",
        &meta.working_dir.to_string_lossy(),
        MAX_STORED_STRING_BYTES,
    )?;
    if meta.id != expected_id {
        return Err(SessionStoreError::Corrupt {
            kind: "legacy session",
            message: format!(
                "file id {expected_id:?} does not match stored id {:?}",
                meta.id
            ),
        });
    }
    checked_legacy_millis(meta.created_at)?;
    checked_legacy_millis(meta.updated_at)?;
    Ok(meta)
}

fn checked_legacy_millis(seconds: u64) -> SessionResult<i64> {
    seconds
        .checked_mul(1_000)
        .and_then(|millis| i64::try_from(millis).ok())
        .ok_or_else(|| SessionStoreError::Corrupt {
            kind: "legacy session",
            message: format!("timestamp {seconds} seconds does not fit epoch milliseconds"),
        })
}

fn catalog_entry(
    project_bucket: String,
    id: String,
    sources: CatalogAggregate,
) -> Option<CatalogEntry> {
    match (sources.native, sources.legacy) {
        (Some(native), legacy) => Some(CatalogEntry {
            id,
            fork_root_id: native
                .fork_info
                .as_ref()
                .filter(|fork| !fork.independent)
                .map(|fork| fork.root_id.clone()),
            name: native.name,
            project_bucket,
            working_dir: crate::pathnorm::strip_verbatim_path(Path::new(&native.working_dir)),
            created_at_ms: native.created_at,
            updated_at_ms: native.updated_at,
            message_count: native.message_count as usize,
            turn_count: native.turn_count as usize,
            preferred_model: native.preferred_model.clone(),
            approval_mode: native.approval_mode.clone(),
            reasoning_effort: native.reasoning_effort.clone(),
            thinking_budget: native.thinking_budget,
            origin: native.origin,
            presence: if legacy.is_some() {
                CatalogPresence::Both
            } else {
                CatalogPresence::NativeOnly
            },
        }),
        (None, Some(legacy)) => Some(CatalogEntry {
            id,
            name: legacy.name,
            fork_root_id: None,
            project_bucket,
            working_dir: crate::pathnorm::strip_verbatim_path(&legacy.working_dir),
            created_at_ms: checked_legacy_millis(legacy.created_at).ok()?,
            updated_at_ms: checked_legacy_millis(legacy.updated_at).ok()?,
            message_count: legacy.messages.len(),
            turn_count: legacy.turn_stats.len(),
            preferred_model: None,
            approval_mode: None,
            reasoning_effort: None,
            thinking_budget: None,
            origin: SessionOrigin::Manual,
            presence: CatalogPresence::LegacyOnly,
        }),
        (None, None) => None,
    }
}

fn unique_catalog_match(
    query: &str,
    matches: Vec<&CatalogEntry>,
) -> SessionResult<Option<CatalogEntry>> {
    match matches.as_slice() {
        [] => Ok(None),
        [entry] => Ok(Some((*entry).clone())),
        _ => Err(SessionStoreError::AmbiguousId {
            query: query.to_string(),
            matches: matches
                .into_iter()
                .map(|entry| CatalogLocation {
                    id: entry.id.clone(),
                    project_bucket: entry.project_bucket.clone(),
                })
                .collect(),
        }),
    }
}

fn catalog_diagnostic_from_error(
    project_bucket: Option<String>,
    path: PathBuf,
    error: SessionStoreError,
) -> CatalogDiagnostic {
    let kind = match &error {
        SessionStoreError::InvalidId { .. } => CatalogDiagnosticKind::InvalidId,
        SessionStoreError::TooLarge { .. } => CatalogDiagnosticKind::TooLarge,
        SessionStoreError::FutureSchema { .. } => CatalogDiagnosticKind::FutureSchema,
        SessionStoreError::Corrupt { .. } => CatalogDiagnosticKind::Corrupt,
        SessionStoreError::UnsafeFile { .. } => CatalogDiagnosticKind::UnsafeFile,
        SessionStoreError::NotFound { .. }
        | SessionStoreError::SessionInUse { .. }
        | SessionStoreError::AmbiguousId { .. }
        | SessionStoreError::LeaseMismatch { .. }
        | SessionStoreError::OwnershipConflict { .. }
        | SessionStoreError::Io { .. }
        | SessionStoreError::UncertainCommit { .. } => CatalogDiagnosticKind::Io,
    };
    CatalogDiagnostic {
        project_bucket,
        path,
        kind,
        message: error.to_string(),
    }
}

fn io_catalog_diagnostic(
    project_bucket: Option<String>,
    path: PathBuf,
    error: io::Error,
) -> CatalogDiagnostic {
    CatalogDiagnostic {
        project_bucket,
        path,
        kind: CatalogDiagnosticKind::Io,
        message: error.to_string(),
    }
}

fn validate_delete_target(path: &Path) -> SessionResult<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => Ok(()),
        Ok(_) => Err(SessionStoreError::UnsafeFile {
            path: path.to_path_buf(),
            reason: "delete target is not a regular file",
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_at(path, error)),
    }
}

fn validate_session_query(query: &str) -> SessionResult<()> {
    if query.is_empty() {
        return Err(invalid_id(query, "query must not be empty"));
    }
    if query.len() > MAX_SESSION_ID_BYTES {
        return Err(invalid_id(query, "query exceeds the maximum byte length"));
    }
    if matches!(query, "." | "..")
        || query.starts_with('/')
        || query.starts_with('\\')
        || query.contains('/')
        || query.contains('\\')
        || query
            .chars()
            .any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return Err(invalid_id(
            query,
            "query contains a path separator or filesystem-reserved character",
        ));
    }
    Ok(())
}

pub fn validate_session_id(id: &str) -> SessionResult<()> {
    if id.is_empty() {
        return Err(invalid_id(id, "must not be empty"));
    }
    if id.len() > MAX_SESSION_ID_BYTES {
        return Err(invalid_id(id, "exceeds the maximum byte length"));
    }
    if matches!(id, "." | "..") {
        return Err(invalid_id(id, "dot path components are not allowed"));
    }
    if id.starts_with('/') || id.starts_with('\\') || id.contains('/') || id.contains('\\') {
        return Err(invalid_id(
            id,
            "path separators and absolute paths are not allowed",
        ));
    }
    if id
        .chars()
        .any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return Err(invalid_id(
            id,
            "contains a control or filesystem-reserved character",
        ));
    }
    if id.ends_with(['.', ' ']) {
        return Err(invalid_id(id, "must not end with a dot or space"));
    }
    let stem = id.split('.').next().unwrap_or(id).to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem
            .strip_prefix("COM")
            .is_some_and(is_windows_device_number)
        || stem
            .strip_prefix("LPT")
            .is_some_and(is_windows_device_number);
    if reserved {
        return Err(invalid_id(id, "is a reserved Windows device name"));
    }
    Ok(())
}

fn invalid_id(id: &str, reason: &'static str) -> SessionStoreError {
    let mut shown: String = id.chars().take(MAX_SESSION_ID_BYTES).collect();
    if shown.len() < id.len() {
        shown.push('…');
    }
    SessionStoreError::InvalidId { id: shown, reason }
}

fn is_windows_device_number(suffix: &str) -> bool {
    matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
}

fn validate_meta(meta: &SessionMeta) -> SessionResult<()> {
    validate_session_id(&meta.id)?;
    validate_string("session name", &meta.name, MAX_STORED_STRING_BYTES)?;
    validate_string(
        "working directory",
        &meta.working_dir,
        MAX_STORED_STRING_BYTES,
    )?;
    if let Some(import) = &meta.import_info {
        if meta.owner != StorageOwner::Native {
            return Err(SessionStoreError::Corrupt {
                kind: "session meta",
                message: "import_info requires owner=native".into(),
            });
        }
        validate_string(
            "legacy schema",
            &import.legacy_schema,
            MAX_STORED_STRING_BYTES,
        )?;
        if import.importer_version == 0 {
            return Err(SessionStoreError::Corrupt {
                kind: "session meta",
                message: "importer_version must be non-zero".into(),
            });
        }
        if import.source_sha256.len() != 64
            || !import
                .source_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(SessionStoreError::Corrupt {
                kind: "session meta",
                message: "source_sha256 must be 64 hexadecimal characters".into(),
            });
        }
    }
    if let Some(fork) = &meta.fork_info {
        if meta.owner != StorageOwner::Native {
            return Err(SessionStoreError::Corrupt {
                kind: "session meta",
                message: "fork_info requires owner=native".into(),
            });
        }
        validate_session_id(&fork.root_id)?;
        validate_session_id(&fork.parent_id)?;
        if fork.root_id == meta.id || fork.parent_id == meta.id {
            return Err(SessionStoreError::Corrupt {
                kind: "session meta",
                message: "fork lineage cannot reference the fork itself".into(),
            });
        }
        if fork.forked_at_ms < 0 {
            return Err(SessionStoreError::Corrupt {
                kind: "session meta",
                message: "forked_at_ms must be non-negative".into(),
            });
        }
    }
    if meta.turn_stats.len() > MAX_META_TURN_STATS {
        return Err(SessionStoreError::TooLarge {
            kind: "meta turn stats",
            limit: MAX_META_TURN_STATS,
            actual: meta.turn_stats.len(),
        });
    }
    Ok(())
}

fn ensure_meta_id(expected: &str, meta: &SessionMeta) -> SessionResult<()> {
    if meta.id == expected {
        Ok(())
    } else {
        Err(SessionStoreError::Corrupt {
            kind: "session meta",
            message: format!(
                "mutation changed session id from {expected:?} to {:?}",
                meta.id
            ),
        })
    }
}

/// True when `full` starts with every message in `prefix` (equal length is ok).
fn snapshot_extends_prefix(prefix: &SessionSnapshot, full: &SessionSnapshot) -> bool {
    let n = prefix.messages.len();
    full.messages.len() >= n && full.messages[..n] == prefix.messages[..]
}

/// Display-only extension check for the inflight checkpoint.
///
/// A fresh session's canonical snapshot is seeded with ONLY the raw first user
/// message (`publish_staged_session_with_first_input`). The inflight checkpoint
/// carries the full runtime conversation: the sacred-floor system blocks and the
/// synthetic instruction blocks precede that same user message. The strict
/// [`snapshot_extends_prefix`] test therefore rejects a perfectly valid inflight
/// tail, and a mid-turn refresh falls back to the stale display slice (only the
/// first user row) just as a promoted steer is projected after it.
///
/// For display we accept an extension only when EVERY canonical message carries
/// an authoritative `Message.id` and the same id appears in the inflight in order.
/// Text is never used to pair messages: id-less/legacy rows fail closed, and the
/// strict [`snapshot_extends_prefix`] check remains their only path. Canonical
/// storage and the resume/replay path keep the strict prefix rule.
fn snapshot_extends_display_prefix(
    canonical: &SessionSnapshot,
    inflight: &SessionSnapshot,
) -> bool {
    if snapshot_extends_prefix(canonical, inflight) {
        return true;
    }
    if canonical.messages.is_empty() {
        return !inflight.messages.is_empty();
    }
    if inflight.messages.len() <= canonical.messages.len() {
        return false;
    }
    let mut cursor = 0usize;
    for want in &canonical.messages {
        // No authoritative identity => never guess by text.
        if want.id.is_none() {
            return false;
        }
        let mut found = false;
        while cursor < inflight.messages.len() {
            let candidate = &inflight.messages[cursor];
            cursor += 1;
            if same_display_message(want, candidate) {
                found = true;
                break;
            }
        }
        if !found {
            return false;
        }
    }
    true
}

/// Authoritative display identity: same kernel message id (and role as a
/// consistency guard). Missing ids never match — no text fallback by design.
fn same_display_message(a: &Message, b: &Message) -> bool {
    match (a.id.as_deref(), b.id.as_deref()) {
        (Some(left), Some(right)) => left == right && a.role == b.role,
        _ => false,
    }
}

fn validate_snapshot(snapshot: &SessionSnapshot) -> SessionResult<()> {
    if snapshot.version > SNAPSHOT_VERSION {
        return Err(SessionStoreError::FutureSchema {
            kind: "snapshot",
            found: snapshot.version,
            supported: SNAPSHOT_VERSION,
        });
    }
    if snapshot.messages.len() > MAX_SNAPSHOT_MESSAGES {
        return Err(SessionStoreError::TooLarge {
            kind: "snapshot messages",
            limit: MAX_SNAPSHOT_MESSAGES,
            actual: snapshot.messages.len(),
        });
    }
    for message in &snapshot.messages {
        validate_string("message text", &message.text, MAX_STORED_STRING_BYTES)?;
        if let Some(id) = &message.tool_call_id {
            validate_string("tool call id", id, MAX_STORED_STRING_BYTES)?;
        }
        if let Some(reasoning) = &message.reasoning {
            validate_string("message reasoning", reasoning, MAX_STORED_STRING_BYTES)?;
        }
        if let Some(provider) = &message.reasoning_provider {
            validate_string(
                "message reasoning provider",
                provider,
                MAX_STORED_STRING_BYTES,
            )?;
        }
        for scope in &message.reasoning_rejected_for {
            validate_string(
                "message reasoning rejected scope",
                scope,
                MAX_STORED_STRING_BYTES,
            )?;
        }
        for call in &message.tool_calls {
            validate_string("tool call id", &call.id, MAX_STORED_STRING_BYTES)?;
            validate_string("tool name", &call.name, MAX_STORED_STRING_BYTES)?;
            validate_string("tool arguments", &call.arguments, MAX_STORED_STRING_BYTES)?;
        }
        for image in &message.images {
            validate_string(
                "image media type",
                &image.media_type,
                MAX_STORED_STRING_BYTES,
            )?;
            validate_string("image base64", &image.data, MAX_IMAGE_BASE64_BYTES)?;
        }
        for block in &message.reasoning_blocks {
            validate_string("reasoning block text", &block.text, MAX_STORED_STRING_BYTES)?;
            if let Some(opaque) = &block.opaque {
                validate_string("reasoning opaque payload", opaque, MAX_STORED_STRING_BYTES)?;
            }
            if let Some(provider) = &block.provider {
                validate_string("reasoning provider", provider, MAX_STORED_STRING_BYTES)?;
            }
            if let Some(id) = &block.id {
                validate_string("reasoning item id", id, MAX_STORED_STRING_BYTES)?;
            }
            if let Some(raw_item) = &block.raw_item {
                let raw_json = serde_json::to_string(raw_item).unwrap_or_default();
                validate_string("reasoning raw item", &raw_json, MAX_STORED_STRING_BYTES)?;
            }
            for scope in &block.rejected_for {
                validate_string("reasoning rejected scope", scope, MAX_STORED_STRING_BYTES)?;
            }
        }
    }
    Ok(())
}

fn validate_string(kind: &'static str, value: &str, limit: usize) -> SessionResult<()> {
    if value.len() > limit {
        return Err(SessionStoreError::TooLarge {
            kind,
            limit,
            actual: value.len(),
        });
    }
    Ok(())
}

fn serialize_bounded<T: Serialize>(
    value: &T,
    kind: &'static str,
    limit: usize,
) -> SessionResult<Vec<u8>> {
    let bytes = serde_json::to_vec(value).map_err(|e| SessionStoreError::Corrupt {
        kind,
        message: e.to_string(),
    })?;
    ensure_size(kind, bytes.len(), limit)?;
    Ok(bytes)
}

fn serialize_pretty_bounded<T: Serialize>(
    value: &T,
    kind: &'static str,
    limit: usize,
) -> SessionResult<Vec<u8>> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| SessionStoreError::Corrupt {
        kind,
        message: e.to_string(),
    })?;
    ensure_size(kind, bytes.len(), limit)?;
    Ok(bytes)
}

fn deserialize<T: for<'de> Deserialize<'de>>(bytes: &[u8], kind: &'static str) -> SessionResult<T> {
    serde_json::from_slice(bytes).map_err(|e| SessionStoreError::Corrupt {
        kind,
        message: e.to_string(),
    })
}

pub(super) fn ensure_size(kind: &'static str, actual: usize, limit: usize) -> SessionResult<()> {
    if actual > limit {
        Err(SessionStoreError::TooLarge {
            kind,
            limit,
            actual,
        })
    } else {
        Ok(())
    }
}

pub(crate) fn regular_file_len(path: &Path) -> SessionResult<usize> {
    let metadata = fs::symlink_metadata(path).map_err(|e| io_at(path, e))?;
    if !metadata.file_type().is_file() {
        return Err(SessionStoreError::UnsafeFile {
            path: path.to_path_buf(),
            reason: "expected a regular file; symlinks and special files are rejected",
        });
    }
    usize::try_from(metadata.len()).map_err(|_| SessionStoreError::TooLarge {
        kind: "session file",
        limit: usize::MAX,
        actual: usize::MAX,
    })
}

fn reject_existing_non_regular(path: &Path) -> SessionResult<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => Ok(()),
        Ok(_) => Err(SessionStoreError::UnsafeFile {
            path: path.to_path_buf(),
            reason: "expected a regular file; symlinks and special files are rejected",
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_at(path, error)),
    }
}

fn open_read_file(path: &Path) -> SessionResult<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    no_follow(&mut options);
    let file = options.open(path).map_err(|e| io_at(path, e))?;
    ensure_opened_regular(path, &file)?;
    Ok(file)
}

fn open_append_file(path: &Path) -> SessionResult<File> {
    let mut options = OpenOptions::new();
    // Windows: `append(true)` alone grants only FILE_APPEND_DATA, which is not
    // enough for LockFileEx (requires GENERIC_READ or GENERIC_WRITE) — the
    // transcript append below would fail with ERROR_ACCESS_DENIED (os error 5).
    // Note: `write(true)` is IGNORED when `append(true)` is set (Rust std), so
    // GENERIC_READ via `read(true)` is what satisfies LockFileEx here. Append
    // semantics are unchanged.
    options.create(true).append(true).read(true);
    set_private_create_mode(&mut options);
    no_follow(&mut options);
    let file = options.open(path).map_err(|e| io_at(path, e))?;
    ensure_opened_regular(path, &file)?;
    ensure_private_file_permissions(path, &file)?;
    Ok(file)
}

const TRANSIENT_FILE_ACCESS_RETRY_DELAYS_MS: [u64; 3] = [10, 30, 60];

fn retry_transient_file_access<T>(
    mut operation: impl FnMut() -> SessionResult<T>,
) -> SessionResult<T> {
    for delay_ms in TRANSIENT_FILE_ACCESS_RETRY_DELAYS_MS {
        match operation() {
            Ok(value) => return Ok(value),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::PermissionDenied
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            }
            Err(error) => return Err(error),
        }
    }
    operation()
}

fn open_lock_file(path: &Path) -> SessionResult<File> {
    let mut options = OpenOptions::new();
    options.create(true).read(true).write(true);
    set_private_create_mode(&mut options);
    no_follow(&mut options);
    let file = options.open(path).map_err(|e| io_at(path, e))?;
    ensure_opened_regular(path, &file)?;
    ensure_private_file_permissions(path, &file)?;
    Ok(file)
}

fn set_private_create_mode(options: &mut OpenOptions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = options;
}

fn ensure_private_file_permissions(path: &Path, file: &File) -> SessionResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mode = file
            .metadata()
            .map_err(|error| io_at(path, error))?
            .permissions()
            .mode()
            & 0o777;
        if mode != 0o600 {
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|error| io_at(path, error))?;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        let _ = file;
    }
    Ok(())
}

fn ensure_opened_regular(path: &Path, file: &File) -> SessionResult<()> {
    let metadata = file.metadata().map_err(|e| io_at(path, e))?;
    if metadata.file_type().is_file() {
        Ok(())
    } else {
        Err(SessionStoreError::UnsafeFile {
            path: path.to_path_buf(),
            reason: "opened object is not a regular file",
        })
    }
}

fn no_follow(options: &mut OpenOptions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: open the link/reparse point itself so the
        // post-open regular-file check can reject it instead of following it.
        options.custom_flags(0x0020_0000);
    }
    #[cfg(not(any(unix, windows)))]
    let _ = options;
}

fn read_regular_file_bounded(
    path: &Path,
    kind: &'static str,
    limit: usize,
) -> SessionResult<Vec<u8>> {
    let size = regular_file_len(path)?;
    ensure_size(kind, size, limit)?;
    let file = open_read_file(path)?;
    let take_limit = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    let mut bytes = Vec::with_capacity(size.min(limit));
    file.take(take_limit)
        .read_to_end(&mut bytes)
        .map_err(|e| io_at(path, e))?;
    ensure_size(kind, bytes.len(), limit)?;
    Ok(bytes)
}

/// Read an optional bounded JSON sidecar. Missing file = `None`; malformed/oversized
/// content is an explicit corruption error (never silently defaulted).
pub(crate) fn read_json_optional_bounded<T: for<'de> Deserialize<'de>>(
    path: &Path,
    kind: &'static str,
    limit: usize,
) -> SessionResult<Option<T>> {
    match read_regular_file_bounded(path, kind, limit) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| SessionStoreError::Corrupt {
                    kind,
                    message: error.to_string(),
                })
        }
        Err(SessionStoreError::NotFound { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn for_each_jsonl_line(
    path: &Path,
    mut visit: impl FnMut(&[u8]) -> SessionResult<()>,
) -> SessionResult<(usize, usize)> {
    let size = regular_file_len(path)?;
    ensure_size("transcript", size, MAX_JSONL_BYTES)?;
    let file = open_read_file(path)?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut total = 0usize;
    let mut lines = 0usize;
    loop {
        line.clear();
        let read = reader
            .by_ref()
            .take((MAX_JSONL_LINE_BYTES as u64).saturating_add(1))
            .read_until(b'\n', &mut line)
            .map_err(|e| io_at(path, e))?;
        if read == 0 {
            break;
        }
        ensure_size("transcript line", line.len(), MAX_JSONL_LINE_BYTES)?;
        total = total
            .checked_add(line.len())
            .ok_or(SessionStoreError::TooLarge {
                kind: "transcript",
                limit: MAX_JSONL_BYTES,
                actual: usize::MAX,
            })?;
        ensure_size("transcript", total, MAX_JSONL_BYTES)?;
        lines += 1;
        if lines > MAX_JSONL_LINES {
            return Err(SessionStoreError::TooLarge {
                kind: "transcript lines",
                limit: MAX_JSONL_LINES,
                actual: lines,
            });
        }
        if line.last() == Some(&b'\n') {
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
        }
        visit(&line)?;
    }
    Ok((total, lines))
}

/// 容错按行读取转录 JSONL：允许最高 64 MiB 单行，遇到超限或损坏单行记录警告并跳过，
/// 防止编码长会话因单行超 `MAX_JSONL_LINE_BYTES` 导致 `read_transcript_turns` 整体返回失败并抹掉压缩前历史。
fn for_each_jsonl_line_tolerant(
    path: &Path,
    mut visit: impl FnMut(&[u8]) -> SessionResult<()>,
) -> SessionResult<()> {
    const MAX_TOLERANT_LINE_BYTES: usize = 64 * 1024 * 1024;
    let size = regular_file_len(path)?;
    ensure_size("transcript", size, MAX_JSONL_BYTES)?;
    let file = open_read_file(path)?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut lines = 0usize;
    loop {
        line.clear();
        let read = reader
            .by_ref()
            .take((MAX_TOLERANT_LINE_BYTES as u64).saturating_add(1))
            .read_until(b'\n', &mut line)
            .map_err(|e| io_at(path, e))?;
        if read == 0 {
            break;
        }
        if line.len() > MAX_TOLERANT_LINE_BYTES {
            tracing::warn!(
                target: "jeikcode_capabilities::session::manager",
                path = %path.display(),
                line_index = lines + 1,
                "skipping oversized transcript line exceeding 64 MiB"
            );
            while !line.ends_with(b"\n") {
                line.clear();
                let skipped = reader
                    .read_until(b'\n', &mut line)
                    .map_err(|e| io_at(path, e))?;
                if skipped == 0 {
                    break;
                }
            }
            lines += 1;
            continue;
        }
        lines += 1;
        if lines > MAX_JSONL_LINES {
            return Err(SessionStoreError::TooLarge {
                kind: "transcript lines",
                limit: MAX_JSONL_LINES,
                actual: lines,
            });
        }
        if line.last() == Some(&b'\n') {
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
        }
        if !line.is_empty() {
            visit(&line)?;
        }
    }
    Ok(())
}

/// 按存活消息重建分叉后的 `turn_stats`，保留源会话中对应 `turn_id` 的完整统计与耗时，
/// 并重算精确的 `after_message` 与 `position_valid` 坐标，防止分叉或压缩前重建后触发假覆盖判废。
pub fn rebuild_forked_turn_stats(
    messages: &[jeikcode_kernel::message::Message],
    source_stats: &[TurnStat],
) -> Vec<TurnStat> {
    let by_turn: std::collections::HashMap<u64, &TurnStat> = source_stats
        .iter()
        .filter(|stat| stat.turn_id != 0)
        .map(|stat| (stat.turn_id, stat))
        .collect();
    let mut grouped: BTreeMap<u64, (usize, u32, u64)> = BTreeMap::new();
    for (idx, msg) in messages.iter().enumerate() {
        let Some(turn_id) = msg.meta.as_ref().map(|m| m.turn_id).filter(|&t| t > 0) else {
            continue;
        };
        let entry = grouped.entry(turn_id).or_insert((idx + 1, 0, 0));
        entry.0 = idx + 1;
        entry.1 = entry
            .1
            .saturating_add(u32::try_from(msg.tool_calls.len()).unwrap_or(0));
        if let Some(elapsed) = msg.meta.as_ref().map(|m| m.elapsed_ms).filter(|&e| e > 0) {
            entry.2 = elapsed;
        }
    }
    grouped
        .into_iter()
        .map(
            |(turn_id, (after_message, tool_call_count, fallback_elapsed))| {
                if let Some(existing) = by_turn.get(&turn_id) {
                    let mut cloned = (*existing).clone();
                    cloned.after_message = after_message;
                    cloned.position_valid = true;
                    cloned
                } else {
                    TurnStat {
                        after_message,
                        position_valid: true,
                        turn_id,
                        round_count: 1,
                        tool_call_count,
                        duration_ms: fallback_elapsed,
                        total_tokens: 0,
                        errored: false,
                        used_tokens: 0,
                        ctx_window: 0,
                        model_usage: Vec::new(),
                        stop_reason: None,
                    }
                }
            },
        )
        .collect()
}

fn copy_dir_files_best_effort(src_dir: &Path, dst_dir: &Path) {
    let Ok(entries) = fs::read_dir(src_dir) else {
        return;
    };
    if fs::create_dir_all(dst_dir).is_err() {
        return;
    }
    for entry in entries.flatten() {
        let src_path = entry.path();
        if src_path.is_file() {
            if let Some(name) = src_path.file_name() {
                let _ = fs::copy(&src_path, dst_dir.join(name));
            }
        }
    }
}

fn io_at(path: &Path, source: io::Error) -> SessionStoreError {
    if source.kind() == io::ErrorKind::NotFound {
        SessionStoreError::NotFound {
            path: path.to_path_buf(),
        }
    } else {
        SessionStoreError::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}

/// Write `bytes` to `path` atomically: write a sibling `*.tmp` then `rename` over the
/// target, then sync the parent directory on Unix so the new directory entry survives
/// power loss. A crash mid-write never leaves a half-written (corrupt) session file.
/// The tmp's extension (`…tmp`) is ignored by [`SessionManager::list`]'s `*.meta`
/// filter, so a leftover tmp from a crash never appears as a session.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> SessionResult<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| io_at(parent, e))?;
    reject_existing_non_regular(path)?;
    static NEXT_TMP: AtomicU64 = AtomicU64::new(0);
    let sequence = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("session");
    let tmp = path.with_file_name(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        sequence
    ));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        set_private_create_mode(&mut options);
        let mut file = options.open(&tmp).map_err(|e| io_at(&tmp, e))?;
        ensure_private_file_permissions(&tmp, &file)?;
        file.write_all(bytes).map_err(|e| io_at(&tmp, e))?;
        file.sync_all().map_err(|e| io_at(&tmp, e))?;
        drop(file);
        #[cfg(windows)]
        let _ = fs::remove_file(path);
        fs::rename(&tmp, path).map_err(|e| io_at(path, e))?;
        #[cfg(unix)]
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|e| io_at(parent, e))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::super::presentation::{
        DisplayAnchor, PresentationEntry, PresentationFile, PresentationRole,
        MAX_PRESENTATION_BYTES, PRESENTATION_VERSION,
    };
    use super::*;
    use jeikcode_kernel::message::Message;
    use std::collections::BTreeSet;

    fn snap(texts: &[&str]) -> SessionSnapshot {
        SessionSnapshot::new(texts.iter().map(|t| Message::user(*t)).collect())
    }

    fn native_artifact_bytes(mgr: &SessionManager, id: &str) -> [Vec<u8>; 3] {
        [
            std::fs::read(mgr.snapshot_path(id).unwrap()).unwrap(),
            std::fs::read(mgr.presentation_path(id).unwrap()).unwrap(),
            std::fs::read(mgr.meta_path(id).unwrap()).unwrap(),
        ]
    }

    #[test]
    fn fallback_name_uses_text_after_image_marker_in_first_user_message() {
        let mut meta = SessionMeta::new("image-session", "/project", 1);

        meta.auto_name_from_messages(&[Message::user("[Image #1]识别图片内容")]);

        assert_eq!(meta.name, "识别图片内容");
    }

    #[test]
    fn fallback_name_skips_injected_system_reminder() {
        let mut meta = SessionMeta::new("reminder-session", "/project", 1);

        meta.auto_name_from_messages(&[
            Message::user(crate::reminder::system_reminder(
                "我就在任务1上！继续任务2！",
            )),
            Message::user("修复登录错误"),
        ]);

        assert_eq!(meta.name, "修复登录错误");
    }

    #[test]
    fn fallback_name_preserves_real_bracketed_first_user_message() {
        let mut meta = SessionMeta::new("bracket-session", "/project", 1);

        meta.auto_name_from_messages(&[
            Message::user("[workspace] 修复登录"),
            Message::user("好的"),
        ]);

        assert_eq!(meta.name, "[workspace] 修复登录");
    }

    #[test]
    fn fallback_name_does_not_replace_meaningful_session_prefixed_name() {
        let mut meta = SessionMeta::new("id", "/project", 1);
        meta.name = "session-notes".into();

        meta.auto_name_from_messages(&[Message::user("不应覆盖")]);

        assert_eq!(meta.name, "session-notes");
    }

    /// project_hash must match production's `hash_path` BYTE-FOR-BYTE: hash the
    /// normalized path as a `PathBuf` via the std `DefaultHasher`, `{:016x}`. This is
    /// the regression guard that keeps the new stack on production's session bucket
    /// (a `&str` hash, or a different formatter, would orphan every legacy session).
    #[test]
    fn project_hash_matches_production_hash_path_scheme() {
        let p = Path::new("/Users/theo/Documents/workspace/jeikcode");
        assert_eq!(
            SessionManager::project_hash(p),
            jeikcode_config::util::stable_project_hash(p)
        );
    }

    #[test]
    fn project_hash_is_stable_and_normalizes_trailing_slash() {
        let a = SessionManager::project_hash(Path::new("/work/proj"));
        let b = SessionManager::project_hash(Path::new("/work/proj/"));
        assert_eq!(a, b, "a trailing slash must not change the bucket");
        assert_eq!(a.len(), 16, "16 hex chars");
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn legacy_root_migration_copies_regular_bucket_files_without_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("legacy");
        let target = dir.path().join("target");
        let bucket = "0123456789abcdef";
        std::fs::create_dir_all(legacy.join(bucket)).unwrap();
        std::fs::write(legacy.join(bucket).join("session.json"), b"legacy").unwrap();

        assert_eq!(migrate_sessions_from(&legacy, &target).unwrap(), 1);
        assert_eq!(
            std::fs::read(target.join(bucket).join("session.json")).unwrap(),
            b"legacy"
        );

        std::fs::write(legacy.join(bucket).join("session.json"), b"changed").unwrap();
        assert_eq!(migrate_sessions_from(&legacy, &target).unwrap(), 0);
        assert_eq!(
            std::fs::read(target.join(bucket).join("session.json")).unwrap(),
            b"legacy",
            "an initialized canonical root must never be overwritten"
        );
    }

    #[test]
    fn legacy_root_migration_rejects_untrusted_bucket_names() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("legacy");
        let target = dir.path().join("target");
        std::fs::create_dir_all(legacy.join("not-a-bucket")).unwrap();
        std::fs::write(legacy.join("not-a-bucket").join("session.json"), b"legacy").unwrap();

        assert!(matches!(
            migrate_sessions_from(&legacy, &target),
            Err(SessionStoreError::UnsafeFile { .. })
        ));
        assert!(!target.join("not-a-bucket").exists());
    }

    #[test]
    fn snapshot_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let s = snap(&["hello", "world"]);
        mgr.save_snapshot("s1", &s).unwrap();
        let loaded = mgr.load_snapshot("s1").unwrap();
        assert_eq!(loaded.messages.len(), 2);
        assert_eq!(loaded.messages[0].text, "hello");
    }

    #[test]
    fn read_transcript_turns_round_trips_and_missing_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        assert!(mgr.read_transcript_turns("s1").unwrap().is_empty());

        let line = r#"{"v":1,"ts":123,"iso":"","session_id":"s1","turn_id":7,"undone":false,"user":"Q","assistant":"A","tools":[],"usage":{"prompt":1,"completion":2}}"#;
        std::fs::write(mgr.jsonl_path("s1").unwrap(), format!("{line}\n")).unwrap();
        let turns = mgr.read_transcript_turns("s1").unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].turn_id, 7);
        assert_eq!(turns[0].user, "Q");
        assert_eq!(turns[0].assistant, "A");
    }

    /// Windows 回归测试：transcript 追加必须真实完成 open → lock → append → unlock。
    /// 曾因 `open_append_file` 仅 `append(true)`（Windows 上只有 FILE_APPEND_DATA），
    /// `LockFileEx` 要求 GENERIC_READ/GENERIC_WRITE 而必然失败，
    /// 报 ERROR_ACCESS_DENIED (os error 5)。此问题仅存在于 Windows。
    #[test]
    #[cfg(windows)]
    fn append_jsonl_line_lock_roundtrip_windows() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let id = "s1";
        let mut payload = br#"{"v":1,"msg":"hello"}"#.to_vec();
        payload.push(b'\n');

        // 真实代码路径: open_append_file → lock_exclusive → write_all（unlock 随句柄关闭）
        mgr.append_jsonl_line(id, &payload).unwrap_or_else(|e| {
            panic!("transcript append must not fail on Windows: {e:?}");
        });

        // 内容确实被追加写入
        let written = std::fs::read(mgr.jsonl_path(id).unwrap()).unwrap();
        assert_eq!(written, payload);
    }

    fn presentation_entry(anchor: DisplayAnchor, text: &str) -> PresentationEntry {
        PresentationEntry {
            anchor,
            role: PresentationRole::Assistant,
            text: text.into(),
        }
    }

    #[test]
    fn presentation_round_trips_without_changing_runtime_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let snapshot = snap(&["provider context"]);
        mgr.save_snapshot("s1", &snapshot).unwrap();
        let snapshot_bytes = std::fs::read(mgr.snapshot_path("s1").unwrap()).unwrap();
        let presentation = PresentationFile {
            v: PRESENTATION_VERSION,
            entries: vec![presentation_entry(
                DisplayAnchor::AfterTurn { turn_id: 1 },
                "display only",
            )],
        };

        mgr.write_presentation("s1", &presentation).unwrap();

        assert_eq!(mgr.read_presentation("s1").unwrap(), presentation);
        assert_eq!(mgr.load_snapshot("s1").unwrap(), snapshot);
        assert_eq!(
            std::fs::read(mgr.snapshot_path("s1").unwrap()).unwrap(),
            snapshot_bytes,
            "presentation writes must not mutate provider/runtime context"
        );
        assert!(mgr.presentation_path("s1").unwrap().ends_with("s1.ui.json"));
    }

    #[test]
    fn presentation_bulk_append_updates_v4_display() {
        use crate::session::display::DisplayRecord;

        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        meta.message_count = 2;
        meta.turn_stats = vec![TurnStat {
            after_message: 2,
            position_valid: true,
            turn_id: 1,
            round_count: 1,
            tool_call_count: 0,
            duration_ms: 1,
            total_tokens: 1,
            errored: false,
            used_tokens: 1,
            ctx_window: 10,
            model_usage: Vec::new(),
            stop_reason: None,
        }];
        mgr.write_meta(&meta).unwrap();
        mgr.write_presentation("s1", &PresentationFile::default())
            .unwrap();
        let row = |id: &str, role: &str, content: &str, index: u32| DisplayRecord {
            v: crate::session::display::DISPLAY_VERSION,
            session_id: "s1".into(),
            turn_id: 1,
            index,
            seq: 0,
            role: role.into(),
            id: Some(id.into()),
            content: content.into(),
            created_at: Some(1),
            ..DisplayRecord::default()
        };
        mgr.write_display_backfill(
            "s1",
            &[row("u1", "user", "Q", 0), row("a1", "assistant", "A", 1)],
            1,
        )
        .unwrap();
        mgr.append_presentation_at_latest_valid_turn(
            "s1",
            &[(PresentationRole::Assistant, "display only".into())],
            None,
        )
        .unwrap();
        let (display_meta, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert!(rows.iter().any(|row| {
            row.internal_origin.as_deref() == Some("presentation") && row.content == "display only"
        }));
        assert_eq!(rows.last().unwrap().content, "display only");
        assert_eq!(display_meta.last_seq, 3);
        assert_eq!(
            mgr.read_presentation("s1").unwrap().entries.len(),
            1,
            "ui.json remains the migration/rebuild source"
        );

        mgr.append_presentation_at_latest_valid_turn(
            "s1",
            &[(PresentationRole::Assistant, "second display-only".into())],
            None,
        )
        .unwrap();
        let (_, rows) = mgr.read_display("s1").unwrap().unwrap();
        let presentation_rows: Vec<_> = rows
            .iter()
            .filter(|row| row.internal_origin.as_deref() == Some("presentation"))
            .collect();
        assert_eq!(presentation_rows.len(), 2);
        assert_ne!(presentation_rows[0].id, presentation_rows[1].id);
        assert_eq!(presentation_rows[0].index, 2);
        assert_eq!(presentation_rows[1].index, 3);

        let first = mgr
            .append_presentation_at_latest_valid_turn(
                "s1",
                &[(PresentationRole::Assistant, "idempotent note".into())],
                Some("req-1"),
            )
            .unwrap();
        let retried = mgr
            .append_presentation_at_latest_valid_turn(
                "s1",
                &[(PresentationRole::Assistant, "idempotent note".into())],
                Some("req-1"),
            )
            .unwrap();
        assert_eq!(first, retried);
        let (_, rows) = mgr.read_display("s1").unwrap().unwrap();
        assert_eq!(
            rows.iter()
                .filter(|row| row.internal_origin.as_deref() == Some("presentation"))
                .count(),
            3,
            "a retried request must append exactly once"
        );
    }

    #[test]
    fn presentation_append_and_prune_use_stable_turn_ids() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.append_presentation("s1", presentation_entry(DisplayAnchor::AtStart, "start"))
            .unwrap();
        mgr.append_presentation(
            "s1",
            presentation_entry(DisplayAnchor::AfterTurn { turn_id: 1 }, "gone"),
        )
        .unwrap();
        mgr.append_presentation(
            "s1",
            presentation_entry(DisplayAnchor::AfterTurn { turn_id: 2 }, "keep"),
        )
        .unwrap();

        assert_eq!(
            mgr.prune_presentation("s1", &BTreeSet::from([2])).unwrap(),
            1
        );
        let file = mgr.read_presentation("s1").unwrap();
        assert_eq!(file.entries.len(), 2);
        assert_eq!(file.entries[0].anchor, DisplayAnchor::AtStart);
        assert_eq!(
            file.entries[1].anchor,
            DisplayAnchor::AfterTurn { turn_id: 2 }
        );
    }

    #[test]
    fn presentation_reader_rejects_future_and_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let future = serde_json::json!({ "v": PRESENTATION_VERSION + 1, "entries": [] });
        std::fs::write(
            dir.path().join("future.ui.json"),
            serde_json::to_vec(&future).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            mgr.read_presentation("future"),
            Err(SessionStoreError::FutureSchema {
                kind: "presentation",
                ..
            })
        ));

        let file = std::fs::File::create(dir.path().join("large.ui.json")).unwrap();
        file.set_len((MAX_PRESENTATION_BYTES + 1) as u64).unwrap();
        assert!(matches!(
            mgr.read_presentation("large"),
            Err(SessionStoreError::TooLarge {
                kind: "presentation",
                limit: MAX_PRESENTATION_BYTES,
                ..
            })
        ));
    }

    #[test]
    fn turn_stat_pruning_uses_turn_id_and_preserves_unconverted_legacy_stats() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut meta = SessionMeta::new("s1", "/p", 1);
        let stat = |turn_id, after_message| TurnStat {
            after_message,
            position_valid: true,
            turn_id,
            round_count: 1,
            tool_call_count: 0,
            duration_ms: 1,
            total_tokens: 1,
            errored: false,
            used_tokens: 1,
            ctx_window: 10,
            model_usage: Vec::new(),
            stop_reason: None,
        };
        meta.turn_stats = vec![stat(0, 1), stat(1, 2), stat(2, 3)];
        mgr.write_meta(&meta).unwrap();

        assert_eq!(mgr.prune_turn_stats("s1", &BTreeSet::from([2])).unwrap(), 1);
        let ids: Vec<_> = mgr
            .read_meta("s1")
            .unwrap()
            .turn_stats
            .into_iter()
            .map(|stat| stat.turn_id)
            .collect();
        assert_eq!(ids, vec![0, 2]);
    }

    #[test]
    fn rejects_invalid_session_ids_before_file_access() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let snapshot = snap(&["x"]);

        for id in ["", ".", "..", "../escape", "a/b", r"a\b", "/absolute"] {
            assert!(
                matches!(
                    mgr.save_snapshot(id, &snapshot),
                    Err(SessionStoreError::InvalidId { .. })
                ),
                "unsafe session id must be rejected: {id:?}"
            );
        }
        assert!(
            mgr.save_snapshot("legacy-session_01", &snapshot).is_ok(),
            "safe historical non-UUID ids remain supported"
        );
    }

    #[test]
    fn rejects_future_snapshot_schema_in_the_store_reader() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut snapshot = snap(&["future"]);
        snapshot.version = jeikcode_kernel::message::SNAPSHOT_VERSION + 1;
        std::fs::write(
            dir.path().join("future.snapshot"),
            serde_json::to_vec(&snapshot).unwrap(),
        )
        .unwrap();

        assert!(matches!(
            mgr.load_snapshot("future"),
            Err(SessionStoreError::FutureSchema {
                kind: "snapshot",
                ..
            })
        ));
    }

    #[test]
    fn size_guard_accepts_boundary_and_rejects_boundary_plus_one() {
        assert!(ensure_size("fixture", 8, 8).is_ok());
        assert!(matches!(
            ensure_size("fixture", 9, 8),
            Err(SessionStoreError::TooLarge {
                kind: "fixture",
                limit: 8,
                actual: 9
            })
        ));
    }

    #[test]
    fn rejects_oversized_snapshot_before_deserialization() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let path = dir.path().join("large.snapshot");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len((MAX_SNAPSHOT_BYTES + 1) as u64).unwrap();

        assert!(matches!(
            mgr.load_snapshot("large"),
            Err(SessionStoreError::TooLarge {
                kind: "snapshot",
                limit: MAX_SNAPSHOT_BYTES,
                actual
            }) if actual == MAX_SNAPSHOT_BYTES + 1
        ));
    }

    #[test]
    fn transcript_append_rejects_an_oversized_line_without_creating_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let line = vec![b'x'; MAX_JSONL_LINE_BYTES + 1];

        assert!(matches!(
            mgr.append_jsonl_line("s1", &line),
            Err(SessionStoreError::TooLarge {
                kind: "transcript line",
                limit: MAX_JSONL_LINE_BYTES,
                ..
            })
        ));
        assert!(!mgr.jsonl_path("s1").unwrap().exists());
    }

    #[test]
    fn transient_file_access_is_retried_before_transcript_write() {
        let path = Path::new("transient.jsonl");
        let mut attempts = 0;

        let result = retry_transient_file_access(|| {
            attempts += 1;
            if attempts == 1 {
                Err(io_at(
                    path,
                    io::Error::new(io::ErrorKind::PermissionDenied, "temporarily busy"),
                ))
            } else {
                Ok("opened")
            }
        });

        assert_eq!(result.unwrap(), "opened");
        assert_eq!(attempts, 2);
    }

    #[test]
    fn permanent_file_access_error_is_not_retried() {
        let path = Path::new("broken.jsonl");
        let mut attempts = 0;

        let result = retry_transient_file_access(|| {
            attempts += 1;
            Err::<(), _>(io_at(
                path,
                io::Error::new(io::ErrorKind::InvalidData, "broken"),
            ))
        });

        assert!(matches!(result, Err(SessionStoreError::Io { .. })));
        assert_eq!(attempts, 1);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_snapshot_reads() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let target = dir.path().join("target.json");
        std::fs::write(&target, serde_json::to_vec(&snap(&["secret"])).unwrap()).unwrap();
        symlink(&target, dir.path().join("linked.snapshot")).unwrap();

        assert!(matches!(
            mgr.load_snapshot("linked"),
            Err(SessionStoreError::UnsafeFile { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_does_not_follow_predictable_tmp_symlink() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let victim = dir.path().join("victim");
        std::fs::write(&victim, b"keep-me").unwrap();
        symlink(&victim, dir.path().join("s1.snapshot.tmp")).unwrap();

        mgr.save_snapshot("s1", &snap(&["x"])).unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep-me");
    }

    #[test]
    fn meta_round_trips_and_list_is_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.write_meta(&SessionMeta::new("old", "/p", 1_000))
            .unwrap();
        mgr.write_meta(&SessionMeta::new("new", "/p", 2_000))
            .unwrap();

        let read = mgr.read_meta("old").unwrap();
        assert_eq!(read.id, "old");
        assert_eq!(read.created_at, 1_000);

        let list = mgr.list();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "new", "newest updated_at first");
        assert_eq!(mgr.latest().unwrap().id, "new");
    }

    #[test]
    fn legacy_meta_rewrites_with_s1a_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let legacy = serde_json::json!({
            "v": 1,
            "id": "legacy",
            "name": "Legacy",
            "user_renamed": false,
            "working_dir": "/p",
            "created_at": 1,
            "updated_at": 2,
            "turn_count": 1,
            "message_count": 2,
            "turn_stats": [{
                "after_message": 2,
                "tool_call_count": 1,
                "duration_ms": 10,
                "total_tokens": 7,
                "errored": false
            }]
        });
        std::fs::write(
            mgr.meta_path("legacy").unwrap(),
            serde_json::to_vec_pretty(&legacy).unwrap(),
        )
        .unwrap();

        let meta = mgr.read_meta("legacy").unwrap();
        mgr.write_meta(&meta).unwrap();
        let rewritten: serde_json::Value =
            serde_json::from_slice(&std::fs::read(mgr.meta_path("legacy").unwrap()).unwrap())
                .unwrap();

        assert_eq!(rewritten["ai_named"], false);
        assert_eq!(rewritten["turn_stats"][0]["round_count"], 0);
        assert_eq!(rewritten["turn_stats"][0]["position_valid"], true);
        assert_eq!(rewritten["turn_stats"][0]["used_tokens"], 0);
        assert_eq!(rewritten["turn_stats"][0]["ctx_window"], 0);
        assert_eq!(meta.turn_stats[0].turn_id, 0);
        assert_eq!(rewritten["turn_stats"][0]["turn_id"], 0);
        assert_eq!(meta.owner, StorageOwner::Unconfirmed);
        assert!(meta.import_info.is_none());
        assert!(meta.fork_info.is_none());
        assert_eq!(rewritten["owner"], "unconfirmed");
        assert!(rewritten["import_info"].is_null());
        assert!(rewritten["fork_info"].is_null());
    }

    #[test]
    fn import_metadata_round_trips_separately_from_owner() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut meta = SessionMeta::new("legacy", "/p", 1);
        meta.owner = StorageOwner::Native;
        meta.import_info = Some(ImportInfo {
            legacy_schema: "core-session-json".into(),
            source_sha256: "ab".repeat(32),
            importer_version: 1,
            kind: ImportKind::Full,
        });

        mgr.write_meta(&meta).unwrap();
        assert_eq!(mgr.read_meta("legacy").unwrap(), meta);
    }

    #[test]
    fn native_import_commit_validates_all_payloads_and_commits_meta_last() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let snapshot = snap(&["kept"]);
        let presentation = PresentationFile::default();
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        meta.import_info = Some(ImportInfo {
            legacy_schema: "core-session-json".into(),
            source_sha256: "ab".repeat(32),
            importer_version: 1,
            kind: ImportKind::Full,
        });
        let stale = dir.path().join(".s1.snapshot.999.1.tmp");
        std::fs::write(&stale, b"stale").unwrap();

        mgr.commit_native_import(&lease, Some(&snapshot), Some(&presentation), &meta)
            .unwrap();

        assert_eq!(mgr.load_snapshot("s1").unwrap(), snapshot);
        assert_eq!(mgr.read_presentation("s1").unwrap(), presentation);
        assert_eq!(mgr.read_meta("s1").unwrap(), meta);
        assert!(!stale.exists());
    }

    #[test]
    fn missing_presentation_repair_is_explicit_and_reloads_a_strict_aggregate() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let snapshot = snap(&["kept"]);
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &lease,
            Some(&snapshot),
            Some(&PresentationFile::default()),
            &meta,
        )
        .unwrap();

        std::fs::remove_file(mgr.presentation_path("s1").unwrap()).unwrap();
        assert!(matches!(
            mgr.repair_missing_presentation(&lease, false).unwrap(),
            NativeSessionRepairOutcome::RepairableMissingPresentation { .. }
        ));
        assert!(!mgr.presentation_path("s1").unwrap().exists());

        let repaired = mgr.repair_missing_presentation(&lease, true).unwrap();
        assert!(matches!(repaired, NativeSessionRepairOutcome::Repaired(_)));
        assert_eq!(mgr.load_native_session("s1").unwrap().snapshot, snapshot);
        assert_eq!(
            mgr.read_presentation("s1").unwrap(),
            PresentationFile::default()
        );
        assert!(matches!(
            mgr.repair_missing_presentation(&lease, true).unwrap(),
            NativeSessionRepairOutcome::Healthy(_)
        ));
    }

    #[test]
    fn missing_presentation_repair_never_overwrites_corrupt_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let snapshot = snap(&["kept"]);
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &lease,
            Some(&snapshot),
            Some(&PresentationFile::default()),
            &meta,
        )
        .unwrap();
        let path = mgr.presentation_path("s1").unwrap();
        std::fs::write(&path, b"corrupt presentation").unwrap();

        assert!(matches!(
            mgr.repair_missing_presentation(&lease, true),
            Err(SessionStoreError::Corrupt {
                kind: "presentation",
                ..
            })
        ));
        assert_eq!(std::fs::read(path).unwrap(), b"corrupt presentation");
    }

    #[test]
    fn loaded_native_session_requires_native_owner_and_complete_artifacts() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let snapshot = snap(&["kept"]);
        let presentation = PresentationFile::default();
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;

        mgr.commit_native_import(&lease, Some(&snapshot), Some(&presentation), &meta)
            .unwrap();
        let loaded = mgr.load_native_session("s1").unwrap();
        assert_eq!(loaded.meta, meta);
        assert_eq!(loaded.snapshot, snapshot);
        assert_eq!(loaded.presentation, presentation);

        std::fs::remove_file(mgr.presentation_path("s1").unwrap()).unwrap();
        assert!(matches!(
            mgr.load_native_session("s1"),
            Err(SessionStoreError::NotFound { .. })
        ));

        let mut unconfirmed = SessionMeta::new("pending", "/p", 1);
        unconfirmed.owner = StorageOwner::Unconfirmed;
        mgr.write_meta(&unconfirmed).unwrap();
        assert!(matches!(
            mgr.load_native_session("pending"),
            Err(SessionStoreError::OwnershipConflict {
                owner: StorageOwner::Unconfirmed,
                ..
            })
        ));
    }

    #[test]
    fn fork_native_session_clones_committed_aggregate_while_source_is_leased() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let source_lease = mgr.acquire_lease("source").unwrap();
        let snapshot = snap(&["first", "second"]);
        let presentation = PresentationFile {
            v: PRESENTATION_VERSION,
            entries: vec![presentation_entry(DisplayAnchor::AtStart, "first")],
        };
        let mut source_meta = SessionMeta::new("source", "/project", 10);
        source_meta.owner = StorageOwner::Native;
        source_meta.name = "working session".into();
        source_meta.user_renamed = true;
        source_meta.turn_count = 2;
        source_meta.message_count = 2;
        source_meta.import_info = Some(ImportInfo {
            legacy_schema: "legacy".into(),
            source_sha256: "ab".repeat(32),
            importer_version: 1,
            kind: ImportKind::Full,
        });
        mgr.commit_native_import(
            &source_lease,
            Some(&snapshot),
            Some(&presentation),
            &source_meta,
        )
        .unwrap();

        let (forked, fork_lease) = mgr
            .fork_native_session("source", "destination", 20)
            .unwrap();

        assert_eq!(fork_lease.id(), "destination");
        assert_eq!(forked.snapshot, snapshot);
        assert_eq!(forked.presentation, presentation);
        assert_eq!(forked.meta.id, "destination");
        assert_eq!(forked.meta.name, "working session");
        assert_eq!(forked.meta.working_dir, "/project");
        assert_eq!(forked.meta.created_at, 20);
        assert_eq!(forked.meta.updated_at, 20);
        assert_eq!(forked.meta.turn_count, 2);
        assert_eq!(forked.meta.message_count, 2);
        assert_eq!(forked.meta.import_info, None);
        assert_eq!(
            forked.meta.fork_info,
            Some(ForkInfo {
                root_id: "source".into(),
                parent_id: "source".into(),
                forked_at_ms: 20,
                base_message_count: 2,
                base_turn_count: 2,
                independent: false,
            })
        );
        assert_eq!(mgr.load_native_session("source").unwrap().meta, source_meta);
        assert!(matches!(
            mgr.acquire_lease("source"),
            Err(SessionStoreError::SessionInUse { .. })
        ));
        assert!(matches!(
            mgr.acquire_lease("destination"),
            Err(SessionStoreError::SessionInUse { .. })
        ));
    }

    #[test]
    fn fork_native_session_at_truncates_messages_and_updates_counters_for_branching() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let source_lease = mgr.acquire_lease("source").unwrap();
        let mut m1 = Message::user("turn 1 question");
        m1.meta = Some(jeikcode_kernel::message::MessageMeta {
            turn_id: 1,
            request_id: 1,
            ..Default::default()
        });
        let mut m2 = Message::assistant("turn 1 answer", Vec::new());
        m2.meta = Some(jeikcode_kernel::message::MessageMeta {
            turn_id: 1,
            request_id: 1,
            ..Default::default()
        });
        let mut m3 = Message::user("turn 2 question");
        m3.meta = Some(jeikcode_kernel::message::MessageMeta {
            turn_id: 2,
            request_id: 2,
            ..Default::default()
        });
        let mut m4 = Message::assistant("turn 2 answer", Vec::new());
        m4.meta = Some(jeikcode_kernel::message::MessageMeta {
            turn_id: 2,
            request_id: 3,
            ..Default::default()
        });
        let mut snapshot = SessionSnapshot::new(vec![m1, m2, m3, m4]);
        snapshot.cache_epoch = 5;
        let presentation = PresentationFile::default();
        let mut source_meta = SessionMeta::new("source", "/project", 10);
        source_meta.owner = StorageOwner::Native;
        source_meta.name = "branching session".into();
        source_meta.user_renamed = true;
        source_meta.turn_count = 2;
        source_meta.message_count = 4;
        mgr.commit_native_import(
            &source_lease,
            Some(&snapshot),
            Some(&presentation),
            &source_meta,
        )
        .unwrap();

        let (forked, _fork_lease) = mgr
            .fork_native_session_at("source", "branch", Some(2), 30)
            .unwrap();

        assert_eq!(forked.snapshot.messages.len(), 2);
        assert_eq!(forked.snapshot.messages[0].text, "turn 1 question");
        assert_eq!(forked.snapshot.messages[1].text, "turn 1 answer");
        assert_eq!(forked.snapshot.turn_counter, 1);
        assert_eq!(forked.snapshot.request_counter, 1);
        assert_eq!(forked.snapshot.cache_epoch, 6);
        assert_eq!(forked.meta.message_count, 2);
        assert_eq!(forked.meta.turn_count, 1);
        assert_eq!(
            forked.meta.fork_info,
            Some(ForkInfo {
                root_id: "source".into(),
                parent_id: "source".into(),
                forked_at_ms: 30,
                base_message_count: 2,
                base_turn_count: 1,
                independent: false,
            })
        );
        // Source session remains intact with all 4 messages
        let reloaded_source = mgr.load_native_session("source").unwrap();
        assert_eq!(reloaded_source.snapshot.messages.len(), 4);
        assert_eq!(reloaded_source.meta.message_count, 4);
        assert_eq!(reloaded_source.meta.turn_count, 2);
    }

    #[test]
    fn fork_native_session_does_not_publish_destination_when_source_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());

        assert!(matches!(
            mgr.fork_native_session("missing", "destination", 20),
            Err(SessionStoreError::NotFound { .. })
        ));
        assert!(!mgr.meta_path("destination").unwrap().exists());
        assert!(!mgr.snapshot_path("destination").unwrap().exists());
        assert!(!mgr.presentation_path("destination").unwrap().exists());
    }

    #[test]
    fn fork_native_session_refuses_to_replace_existing_destination() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let source_lease = mgr.acquire_lease("source").unwrap();
        let snapshot = snap(&["source"]);
        let presentation = PresentationFile::default();
        let mut source_meta = SessionMeta::new("source", "/project", 10);
        source_meta.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &source_lease,
            Some(&snapshot),
            Some(&presentation),
            &source_meta,
        )
        .unwrap();
        let destination_lease = mgr.acquire_lease("destination").unwrap();
        let destination_snapshot = snap(&["destination"]);
        let mut destination_meta = SessionMeta::new("destination", "/project", 11);
        destination_meta.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &destination_lease,
            Some(&destination_snapshot),
            Some(&presentation),
            &destination_meta,
        )
        .unwrap();
        drop(destination_lease);

        assert!(matches!(
            mgr.fork_native_session("source", "destination", 20),
            Err(SessionStoreError::OwnershipConflict { .. })
        ));
        assert_eq!(
            mgr.load_native_session("destination").unwrap().snapshot,
            destination_snapshot
        );
    }

    #[test]
    fn fork_native_session_reaps_only_unused_unleased_forks_in_the_same_lineage() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let source_lease = mgr.acquire_lease("source").unwrap();
        let snapshot = snap(&["source"]);
        let presentation = PresentationFile::default();
        let mut source_meta = SessionMeta::new("source", "/project", 10);
        source_meta.owner = StorageOwner::Native;
        source_meta.message_count = 1;
        mgr.commit_native_import(
            &source_lease,
            Some(&snapshot),
            Some(&presentation),
            &source_meta,
        )
        .unwrap();

        for (id, transcript) in [("unused", false), ("used", true)] {
            let lease = mgr.acquire_lease(id).unwrap();
            let mut meta = SessionMeta::new(id, "/project", 15);
            meta.owner = StorageOwner::Native;
            meta.message_count = 1;
            meta.fork_info = Some(ForkInfo {
                root_id: "source".into(),
                parent_id: "source".into(),
                forked_at_ms: 15,
                base_message_count: 1,
                base_turn_count: 0,
                independent: false,
            });
            mgr.commit_native_import(&lease, Some(&snapshot), Some(&presentation), &meta)
                .unwrap();
            if transcript {
                std::fs::write(mgr.jsonl_path(id).unwrap(), b"{\"turn\":1}\n").unwrap();
            }
            drop(lease);
        }

        let (_forked, _lease) = mgr
            .fork_native_session("source", "destination", 20)
            .unwrap();

        assert!(!mgr.meta_path("unused").unwrap().exists());
        assert!(!mgr.snapshot_path("unused").unwrap().exists());
        assert!(mgr.lease_path("unused").unwrap().exists());
        assert!(mgr.meta_lock_path("unused").unwrap().exists());
        assert!(mgr.meta_path("used").unwrap().exists());
    }

    #[test]
    fn catalog_collapse_keeps_newest_fork_but_raw_catalog_keeps_every_aggregate() {
        let root = tempfile::tempdir().unwrap();
        let bucket = root.path().join("0123456789abcdef");
        let mgr = SessionManager::with_root(&bucket);
        for (id, updated_at, fork_root_id) in [
            ("root", 10, None),
            ("fork-a", 20, Some("root")),
            ("fork-b", 30, Some("root")),
        ] {
            let mut meta = SessionMeta::new(id, "/project", updated_at);
            meta.owner = StorageOwner::Native;
            meta.message_count = 1;
            meta.fork_info = fork_root_id.map(|root_id| ForkInfo {
                root_id: root_id.into(),
                parent_id: "root".into(),
                forked_at_ms: updated_at,
                base_message_count: 1,
                base_turn_count: 0,
                independent: false,
            });
            let lease = mgr.acquire_lease(id).unwrap();
            mgr.commit_native_import(
                &lease,
                Some(&snap(&[id])),
                Some(&PresentationFile::default()),
                &meta,
            )
            .unwrap();
        }

        let raw = SessionManager::scan_catalog(root.path());
        assert_eq!(raw.entries.len(), 3);
        let mut visible = raw.entries.clone();
        SessionManager::collapse_fork_lineages(&mut visible);
        assert_eq!(
            visible
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            vec!["fork-b"]
        );
        assert!(mgr.load_native_session("fork-a").is_ok());
    }

    #[test]
    fn session_lineage_tracks_root_parents_children_and_tree_size() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());

        // 1. Missing session returns Ok(None)
        assert_eq!(mgr.session_lineage("nonexistent").unwrap(), None);

        // 2. Create root session
        let root_lease = mgr.acquire_lease("session-root").unwrap();
        let mut root_meta = SessionMeta::new("session-root", "/project", 100);
        root_meta.owner = StorageOwner::Native;
        root_meta.name = "Root Session".into();
        root_meta.message_count = 5;
        root_meta.turn_count = 2;
        mgr.commit_native_import(
            &root_lease,
            Some(&snap(&["msg1"])),
            Some(&PresentationFile::default()),
            &root_meta,
        )
        .unwrap();

        // 3. Create fork-1 off root
        let fork1_lease = mgr.acquire_lease("session-fork-1").unwrap();
        let mut fork1_meta = SessionMeta::new("session-fork-1", "/project", 200);
        fork1_meta.owner = StorageOwner::Native;
        fork1_meta.name = "Fork 1".into();
        fork1_meta.message_count = 8;
        fork1_meta.turn_count = 3;
        fork1_meta.fork_info = Some(ForkInfo {
            root_id: "session-root".into(),
            parent_id: "session-root".into(),
            forked_at_ms: 150,
            base_message_count: 5,
            base_turn_count: 2,
            independent: false,
        });
        mgr.commit_native_import(
            &fork1_lease,
            Some(&snap(&["msg1", "fork1"])),
            Some(&PresentationFile::default()),
            &fork1_meta,
        )
        .unwrap();

        // 4. Create fork-2 off root
        let fork2_lease = mgr.acquire_lease("session-fork-2").unwrap();
        let mut fork2_meta = SessionMeta::new("session-fork-2", "/project", 250);
        fork2_meta.owner = StorageOwner::Native;
        fork2_meta.name = "Fork 2".into();
        fork2_meta.message_count = 6;
        fork2_meta.turn_count = 2;
        fork2_meta.fork_info = Some(ForkInfo {
            root_id: "session-root".into(),
            parent_id: "session-root".into(),
            forked_at_ms: 220,
            base_message_count: 5,
            base_turn_count: 2,
            independent: false,
        });
        mgr.commit_native_import(
            &fork2_lease,
            Some(&snap(&["msg1", "fork2"])),
            Some(&PresentationFile::default()),
            &fork2_meta,
        )
        .unwrap();

        // 5. Query root lineage: should find 2 children, lineage_size = 3
        let root_lineage = mgr
            .session_lineage("session-root")
            .unwrap()
            .expect("root lineage");
        assert_eq!(root_lineage.session_id, "session-root");
        assert_eq!(root_lineage.root_id, "session-root");
        assert_eq!(root_lineage.parent_id, None);
        assert_eq!(root_lineage.fork_info, None);
        assert_eq!(root_lineage.lineage_size, 3);
        assert_eq!(root_lineage.children.len(), 2);
        // Children are sorted newest forked_at_ms first
        assert_eq!(root_lineage.children[0].session_id, "session-fork-2");
        assert_eq!(root_lineage.children[0].forked_at_ms, 220);
        assert_eq!(root_lineage.children[1].session_id, "session-fork-1");
        assert_eq!(root_lineage.children[1].forked_at_ms, 150);

        // 6. Query fork-1 lineage: should reflect root and parent pointing to root
        let fork1_lineage = mgr
            .session_lineage("session-fork-1")
            .unwrap()
            .expect("fork1 lineage");
        assert_eq!(fork1_lineage.session_id, "session-fork-1");
        assert_eq!(fork1_lineage.root_id, "session-root");
        assert_eq!(fork1_lineage.parent_id, Some("session-root".into()));
        assert_eq!(fork1_lineage.lineage_size, 3);
        assert!(fork1_lineage.children.is_empty());
    }

    #[test]
    fn native_import_invalid_sidecar_does_not_publish_snapshot_or_meta() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let invalid = PresentationFile {
            v: PRESENTATION_VERSION,
            entries: vec![presentation_entry(
                DisplayAnchor::AfterTurn { turn_id: 0 },
                "invalid",
            )],
        };
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;

        assert!(mgr
            .commit_native_import(&lease, Some(&snap(&["new"])), Some(&invalid), &meta)
            .is_err());
        assert!(!mgr.snapshot_path("s1").unwrap().exists());
        assert!(!mgr.meta_path("s1").unwrap().exists());
    }

    #[test]
    fn native_import_never_publishes_an_incomplete_aggregate() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let mut legacy = SessionMeta::new("s1", "/p", 1);
        legacy.owner = StorageOwner::Legacy;
        mgr.write_meta(&legacy).unwrap();
        std::fs::write(mgr.snapshot_path("s1").unwrap(), b"not a snapshot").unwrap();
        std::fs::write(
            mgr.presentation_path("s1").unwrap(),
            serde_json::to_vec(&PresentationFile::default()).unwrap(),
        )
        .unwrap();
        let mut native = legacy.clone();
        native.owner = StorageOwner::Native;

        assert!(mgr
            .commit_native_import(&lease, None, None, &native)
            .is_err());
        assert_eq!(mgr.read_meta("s1").unwrap(), legacy);

        let fresh_lease = mgr.acquire_lease("fresh").unwrap();
        let mut fresh = SessionMeta::new("fresh", "/p", 1);
        fresh.owner = StorageOwner::Native;
        assert!(matches!(
            mgr.commit_native_import(&fresh_lease, None, None, &fresh),
            Err(SessionStoreError::Corrupt {
                kind: "session import",
                ..
            })
        ));
        assert!(!mgr.meta_path("fresh").unwrap().exists());
    }

    #[test]
    fn unconfirmed_import_requires_full_expected_state_cas() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let expected_meta = SessionMeta::new("s1", "/p", 1);
        let expected_snapshot = snap(&["native"]);
        let expected_presentation = PresentationFile::default();
        mgr.write_meta(&expected_meta).unwrap();
        mgr.save_snapshot("s1", &expected_snapshot).unwrap();
        mgr.write_presentation("s1", &expected_presentation)
            .unwrap();
        let mut native = expected_meta.clone();
        native.owner = StorageOwner::Native;

        assert!(matches!(
            mgr.commit_native_import(&lease, None, None, &native),
            Err(SessionStoreError::OwnershipConflict {
                owner: StorageOwner::Unconfirmed,
                ..
            })
        ));
        let outcome = mgr
            .commit_native_import_if_unchanged(
                &lease,
                &expected_meta,
                Some(&expected_snapshot),
                Some(&expected_presentation),
                None,
                None,
                &native,
            )
            .unwrap();

        assert_eq!(
            outcome,
            NativeImportCommitOutcome::Committed(native.clone())
        );
        assert_eq!(mgr.load_native_session("s1").unwrap().meta, native);
    }

    #[test]
    fn native_import_cas_conflict_returns_fresh_complete_state_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let expected_meta = SessionMeta::new("s1", "/p", 1);
        let expected_snapshot = snap(&["before"]);
        let expected_presentation = PresentationFile::default();
        mgr.write_meta(&expected_meta).unwrap();
        mgr.save_snapshot("s1", &expected_snapshot).unwrap();
        mgr.write_presentation("s1", &expected_presentation)
            .unwrap();
        let mut concurrent_meta = expected_meta.clone();
        concurrent_meta.name = "concurrent rename".into();
        concurrent_meta.user_renamed = true;
        mgr.write_meta(&concurrent_meta).unwrap();
        let concurrent_snapshot = snap(&["concurrent"]);
        mgr.save_snapshot("s1", &concurrent_snapshot).unwrap();
        let mut concurrent_presentation = expected_presentation.clone();
        concurrent_presentation.entries.push(presentation_entry(
            DisplayAnchor::AtStart,
            "concurrent append",
        ));
        mgr.write_presentation("s1", &concurrent_presentation)
            .unwrap();
        let before = native_artifact_bytes(&mgr, "s1");
        let mut desired_meta = expected_meta.clone();
        desired_meta.owner = StorageOwner::Native;

        let outcome = mgr
            .commit_native_import_if_unchanged(
                &lease,
                &expected_meta,
                Some(&expected_snapshot),
                Some(&expected_presentation),
                None,
                None,
                &desired_meta,
            )
            .unwrap();

        assert_eq!(
            outcome,
            NativeImportCommitOutcome::Conflict {
                meta: concurrent_meta,
                snapshot: Some(concurrent_snapshot),
                presentation: Some(concurrent_presentation),
            }
        );
        assert_eq!(native_artifact_bytes(&mgr, "s1"), before);
    }

    #[test]
    fn empty_metadata_only_recovery_cas_preserves_concurrent_native_state() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let expected_snapshot = SessionSnapshot::new(Vec::new());
        let expected_presentation = PresentationFile::default();
        let mut expected_meta = SessionMeta::new("s1", "/p", 1);
        expected_meta.owner = StorageOwner::Native;
        expected_meta.import_info = Some(ImportInfo {
            legacy_schema: "legacy".into(),
            source_sha256: "a".repeat(64),
            importer_version: 1,
            kind: ImportKind::MetadataOnly,
        });
        mgr.commit_native_import(
            &lease,
            Some(&expected_snapshot),
            Some(&expected_presentation),
            &expected_meta,
        )
        .unwrap();
        let concurrent_snapshot = snap(&["concurrent"]);
        mgr.save_snapshot("s1", &concurrent_snapshot).unwrap();
        let before = native_artifact_bytes(&mgr, "s1");
        let desired_snapshot = snap(&["legacy"]);
        let mut desired_meta = expected_meta.clone();
        desired_meta.message_count = 1;
        desired_meta.import_info.as_mut().unwrap().kind = ImportKind::Full;

        let outcome = mgr
            .recover_empty_metadata_only_import_if_unchanged(
                &lease,
                &expected_meta,
                &expected_snapshot,
                &expected_presentation,
                &desired_snapshot,
                &expected_presentation,
                &desired_meta,
            )
            .unwrap();

        assert!(matches!(
            outcome,
            NativeImportCommitOutcome::Conflict {
                snapshot: Some(snapshot),
                ..
            } if snapshot == concurrent_snapshot
        ));
        assert_eq!(native_artifact_bytes(&mgr, "s1"), before);
    }

    #[test]
    fn native_import_cas_treats_absent_sidecars_as_exact_expectations() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let expected_meta = SessionMeta::new("s1", "/p", 1);
        let expected_snapshot = snap(&["before"]);
        mgr.write_meta(&expected_meta).unwrap();
        mgr.save_snapshot("s1", &expected_snapshot).unwrap();
        let concurrent_presentation = PresentationFile::default();
        mgr.write_presentation("s1", &concurrent_presentation)
            .unwrap();
        let mut desired_meta = expected_meta.clone();
        desired_meta.owner = StorageOwner::Native;

        let outcome = mgr
            .commit_native_import_if_unchanged(
                &lease,
                &expected_meta,
                Some(&expected_snapshot),
                None,
                None,
                Some(&concurrent_presentation),
                &desired_meta,
            )
            .unwrap();

        assert_eq!(
            outcome,
            NativeImportCommitOutcome::Conflict {
                meta: expected_meta.clone(),
                snapshot: Some(expected_snapshot.clone()),
                presentation: Some(concurrent_presentation.clone()),
            }
        );
        assert_eq!(mgr.read_meta("s1").unwrap(), expected_meta);

        std::fs::remove_file(mgr.snapshot_path("s1").unwrap()).unwrap();
        let outcome = mgr
            .commit_native_import_if_unchanged(
                &lease,
                &expected_meta,
                Some(&expected_snapshot),
                Some(&concurrent_presentation),
                Some(&expected_snapshot),
                None,
                &desired_meta,
            )
            .unwrap();
        assert!(matches!(
            outcome,
            NativeImportCommitOutcome::Conflict { snapshot: None, .. }
        ));
        assert_eq!(mgr.read_meta("s1").unwrap(), expected_meta);
        assert!(!mgr.snapshot_path("s1").unwrap().exists());
    }

    #[test]
    fn native_import_cas_rolls_back_all_preimages_after_meta_replacement_error() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let expected_meta = SessionMeta::new("s1", "/p", 1);
        let expected_snapshot = snap(&["before"]);
        let expected_presentation = PresentationFile::default();
        mgr.write_meta(&expected_meta).unwrap();
        mgr.save_snapshot("s1", &expected_snapshot).unwrap();
        mgr.write_presentation("s1", &expected_presentation)
            .unwrap();
        let before = native_artifact_bytes(&mgr, "s1");
        let mut desired_meta = expected_meta.clone();
        desired_meta.owner = StorageOwner::Native;
        let desired_snapshot = snap(&["after"]);
        mgr.fail_commit_write(CommitArtifact::Meta, CommitFaultTiming::AfterReplace);

        let error = mgr
            .commit_native_import_if_unchanged(
                &lease,
                &expected_meta,
                Some(&expected_snapshot),
                Some(&expected_presentation),
                Some(&desired_snapshot),
                None,
                &desired_meta,
            )
            .unwrap_err();

        assert!(matches!(error, SessionStoreError::Io { .. }));
        assert_eq!(native_artifact_bytes(&mgr, "s1"), before);
    }

    #[test]
    fn legacy_import_rollback_restores_corrupt_sidecar_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let mut legacy = SessionMeta::new("s1", "/p", 1);
        legacy.owner = StorageOwner::Legacy;
        mgr.write_meta(&legacy).unwrap();
        let corrupt_snapshot = b"corrupt snapshot";
        let corrupt_presentation = b"corrupt presentation";
        std::fs::write(mgr.snapshot_path("s1").unwrap(), corrupt_snapshot).unwrap();
        std::fs::write(mgr.presentation_path("s1").unwrap(), corrupt_presentation).unwrap();
        let mut native = legacy.clone();
        native.owner = StorageOwner::Native;
        mgr.fail_commit_write(CommitArtifact::Meta, CommitFaultTiming::AfterReplace);

        let error = mgr
            .commit_native_import(
                &lease,
                Some(&snap(&["replacement"])),
                Some(&PresentationFile::default()),
                &native,
            )
            .unwrap_err();

        assert!(matches!(error, SessionStoreError::Io { .. }));
        assert_eq!(
            std::fs::read(mgr.snapshot_path("s1").unwrap()).unwrap(),
            corrupt_snapshot
        );
        assert_eq!(
            std::fs::read(mgr.presentation_path("s1").unwrap()).unwrap(),
            corrupt_presentation
        );
        assert_eq!(mgr.read_meta("s1").unwrap(), legacy);
    }

    #[test]
    fn native_import_idempotency_never_replaces_different_native_sidecars() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        let original_snapshot = snap(&["original"]);
        let original_presentation = PresentationFile::default();
        mgr.commit_native_import(
            &lease,
            Some(&original_snapshot),
            Some(&original_presentation),
            &meta,
        )
        .unwrap();
        let before = native_artifact_bytes(&mgr, "s1");
        let replacement_presentation = PresentationFile {
            v: PRESENTATION_VERSION,
            entries: vec![presentation_entry(DisplayAnchor::AtStart, "replacement")],
        };

        let error = mgr
            .commit_native_import(
                &lease,
                Some(&snap(&["replacement"])),
                Some(&replacement_presentation),
                &meta,
            )
            .unwrap_err();

        assert!(matches!(error, SessionStoreError::OwnershipConflict { .. }));
        assert_eq!(native_artifact_bytes(&mgr, "s1"), before);
    }

    #[test]
    fn owner_legacy_rejects_normal_native_writers_but_import_commit_can_cut_over() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut legacy = SessionMeta::new("s1", "/p", 1);
        legacy.owner = StorageOwner::Legacy;
        mgr.write_meta(&legacy).unwrap();

        assert!(matches!(
            mgr.save_snapshot("s1", &snap(&["blocked"])),
            Err(SessionStoreError::OwnershipConflict { .. })
        ));
        assert!(matches!(
            mgr.write_presentation("s1", &PresentationFile::default()),
            Err(SessionStoreError::OwnershipConflict { .. })
        ));
        assert!(matches!(
            mgr.rename("s1", "blocked"),
            Err(SessionStoreError::OwnershipConflict { .. })
        ));
        assert!(!mgr.snapshot_path("s1").unwrap().exists());
        assert_eq!(mgr.read_meta("s1").unwrap().name, legacy.name);

        let lease = mgr.acquire_lease("s1").unwrap();
        let mut native = legacy;
        native.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &lease,
            Some(&snap(&["committed"])),
            Some(&PresentationFile::default()),
            &native,
        )
        .unwrap();
        assert_eq!(mgr.read_meta("s1").unwrap().owner, StorageOwner::Native);
    }

    #[test]
    fn rename_preserves_ai_named_from_native_meta() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let native = serde_json::json!({
            "v": 1,
            "id": "named",
            "name": "AI title",
            "user_renamed": false,
            "ai_named": true,
            "owner": "native",
            "working_dir": "/p",
            "created_at": 1,
            "updated_at": 2,
            "turn_count": 1,
            "message_count": 2,
            "turn_stats": []
        });
        std::fs::write(
            mgr.meta_path("named").unwrap(),
            serde_json::to_vec_pretty(&native).unwrap(),
        )
        .unwrap();

        mgr.rename("named", "User title").unwrap();
        let rewritten: serde_json::Value =
            serde_json::from_slice(&std::fs::read(mgr.meta_path("named").unwrap()).unwrap())
                .unwrap();

        assert_eq!(rewritten["name"], "User title");
        assert_eq!(rewritten["user_renamed"], true);
        assert_eq!(rewritten["ai_named"], true);
    }

    #[test]
    fn list_ignores_non_meta_files_incl_production_json() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.write_meta(&SessionMeta::new("s1", "/p", 1)).unwrap();
        // A production-style `<id>.json` + a snapshot/jsonl must NOT be listed.
        std::fs::write(dir.path().join("legacy.json"), b"{\"id\":\"legacy\"}").unwrap();
        mgr.save_snapshot("s1", &snap(&["x"])).unwrap();
        std::fs::write(mgr.jsonl_path("s1").unwrap(), b"{}\n").unwrap();

        let ids: Vec<_> = mgr.list().into_iter().map(|m| m.id).collect();
        assert_eq!(ids, vec!["s1"], "only *.meta is a session; got {ids:?}");
    }

    #[test]
    fn rename_sets_name_and_flag() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        mgr.write_meta(&meta).unwrap();
        mgr.rename("s1", "My Session").unwrap();
        let m = mgr.read_meta("s1").unwrap();
        assert_eq!(m.name, "My Session");
        assert!(m.user_renamed);
    }

    fn write_legacy_catalog_session(
        bucket: &Path,
        id: &str,
        working_dir: &str,
        updated_at_secs: u64,
    ) {
        std::fs::create_dir_all(bucket).unwrap();
        let session = serde_json::json!({
            "id": id,
            "name": format!("legacy-{id}"),
            "working_dir": working_dir,
            "created_at": 1,
            "updated_at": updated_at_secs,
            "messages": []
        });
        std::fs::write(
            bucket.join(format!("{id}.json")),
            serde_json::to_vec(&session).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn catalog_signature_is_stable_and_changes_on_mutation() {
        let root = tempfile::tempdir().unwrap();
        let bucket = root.path().join("0123456789abcdef");
        let mgr = SessionManager::with_root(&bucket);
        mgr.write_meta(&SessionMeta::new("a", "/p", 1_000)).unwrap();

        let sig1 = catalog_signature(root.path());
        // Same on-disk state → identical fingerprint (this is what makes a hit).
        assert_eq!(sig1, catalog_signature(root.path()));

        // Adding a session changes the fingerprint.
        mgr.write_meta(&SessionMeta::new("b", "/p", 2_000)).unwrap();
        let sig2 = catalog_signature(root.path());
        assert_ne!(sig1, sig2, "adding a .meta must change the fingerprint");

        // Removing it changes the fingerprint again.
        std::fs::remove_file(bucket.join("b.meta")).unwrap();
        let sig3 = catalog_signature(root.path());
        assert_ne!(sig2, sig3, "removing a .meta must change the fingerprint");
    }

    #[test]
    fn scan_catalog_cache_hit_returns_same_and_self_invalidates() {
        let root = tempfile::tempdir().unwrap();
        let bucket = root.path().join("0123456789abcdef");
        let mgr = SessionManager::with_root(&bucket);
        clear_catalog_cache();
        mgr.write_meta(&SessionMeta::new("a", "/p", 1_000)).unwrap();

        // First scan populates the cache; the second (no change) takes the
        // cache-hit path and must return the same entries.
        let first = SessionManager::scan_catalog(root.path());
        let second = SessionManager::scan_catalog(root.path());
        assert_eq!(first.entries.len(), 1);
        assert_eq!(
            first
                .entries
                .iter()
                .map(|e| e.id.clone())
                .collect::<Vec<_>>(),
            second
                .entries
                .iter()
                .map(|e| e.id.clone())
                .collect::<Vec<_>>(),
        );

        // Adding a session changes the fingerprint → the next scan reflects it
        // WITHOUT any explicit cache clear (the signature self-invalidates).
        mgr.write_meta(&SessionMeta::new("b", "/p", 2_000)).unwrap();
        let third = SessionManager::scan_catalog(root.path());
        assert_eq!(third.entries.len(), 2, "rescan must see the added session");
        assert!(third.entries.iter().any(|e| e.id == "b"));
    }

    #[test]
    fn catalog_scan_merges_physical_sources_and_keeps_diagnostics() {
        let root = tempfile::tempdir().unwrap();
        let bucket = root.path().join("0123456789abcdef");
        let mgr = SessionManager::with_root(&bucket);
        let mut both = SessionMeta::new("both", "/native", 2_000);
        both.name = "native-both".into();
        both.updated_at = 4_000;
        mgr.write_meta(&both).unwrap();
        write_legacy_catalog_session(&bucket, "both", "/legacy", 3);
        write_legacy_catalog_session(&bucket, "legacy", "/legacy-only", 2);
        mgr.write_meta(&SessionMeta::new("native", "/native-only", 1_000))
            .unwrap();
        std::fs::write(bucket.join("broken.meta"), b"{").unwrap();
        std::fs::write(
            bucket.join("broken-legacy.json"),
            br#"{"id":"broken-legacy","name":"broken","working_dir":"/p","created_at":1,"updated_at":1,"messages":"not-an-array"}"#,
        )
        .unwrap();
        std::fs::write(
            bucket.join("future.meta"),
            br#"{"v":999,"id":"future","name":"future","working_dir":"/p","created_at":1,"updated_at":1}"#,
        )
        .unwrap();

        let scan = SessionManager::scan_catalog(root.path());

        assert_eq!(scan.entries.len(), 3);
        let both = scan
            .entries
            .iter()
            .find(|entry| entry.id == "both")
            .unwrap();
        assert_eq!(both.presence, CatalogPresence::Both);
        assert_eq!(both.project_bucket, "0123456789abcdef");
        assert_eq!(both.working_dir, PathBuf::from("/native"));
        assert_eq!(both.created_at_ms, 2_000);
        assert_eq!(both.updated_at_ms, 4_000);
        let legacy = scan
            .entries
            .iter()
            .find(|entry| entry.id == "legacy")
            .unwrap();
        assert_eq!(
            (legacy.presence, legacy.created_at_ms, legacy.updated_at_ms),
            (CatalogPresence::LegacyOnly, 1_000, 2_000)
        );
        let native = scan
            .entries
            .iter()
            .find(|entry| entry.id == "native")
            .unwrap();
        assert_eq!(
            (native.presence, native.created_at_ms, native.updated_at_ms),
            (CatalogPresence::NativeOnly, 1_000, 1_000)
        );
        assert_eq!(scan.diagnostics.len(), 3);
        assert!(scan
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.path.ends_with("broken.meta")));
        assert!(scan
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind == CatalogDiagnosticKind::FutureSchema));
        assert!(scan
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.path.ends_with("broken-legacy.json")));
        assert_eq!(scan.latest().unwrap().id, "both");
        assert_eq!(scan.search_name("LEGACY").len(), 1);
        assert_eq!(scan.search_name("LEGACY")[0].id, "legacy");
    }

    #[test]
    fn catalog_treats_rewind_json_files_as_native_sidecars_not_legacy_sessions() {
        let root = tempfile::tempdir().unwrap();
        let bucket = root.path().join("0123456789abcdef");
        let manager = SessionManager::with_root(&bucket);
        let id = "rewind-catalog";
        manager
            .write_meta(&SessionMeta::new(id, "/project", 1))
            .unwrap();
        manager
            .save_rewind_ledger(
                id,
                &super::super::rewind::RewindLedger {
                    version: super::super::rewind::LEDGER_VERSION,
                    points: Vec::new(),
                },
            )
            .unwrap();
        let lease = manager.acquire_lease(id).unwrap();
        manager
            .save_rewind_transaction_with_lease(
                &lease,
                &super::super::rewind::RewindTransactionJournal {
                    version: super::super::rewind::TRANSACTION_VERSION,
                    previous_points: Vec::new(),
                    retained_points: Vec::new(),
                    recovery_tree: None,
                    restored_files: Vec::new(),
                    target_snapshot: None,
                    committed: false,
                },
            )
            .unwrap();

        let scan = SessionManager::scan_catalog(root.path());

        assert_eq!(scan.entries.len(), 1);
        assert_eq!(scan.entries[0].id, id);
        assert!(
            scan.diagnostics.is_empty(),
            "rewind sidecars must not be parsed as legacy session JSON: {:?}",
            scan.diagnostics
        );
    }

    #[test]
    fn catalog_lookup_rejects_exact_and_prefix_ambiguity_across_buckets() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("1111111111111111");
        let second = root.path().join("2222222222222222");
        write_legacy_catalog_session(&first, "abc-one", "/one", 1);
        write_legacy_catalog_session(&second, "abc-two", "/two", 2);
        write_legacy_catalog_session(&first, "same", "/one", 1);
        write_legacy_catalog_session(&second, "same", "/two", 2);
        let scan = SessionManager::scan_catalog(root.path());

        assert!(matches!(
            scan.find("abc"),
            Err(SessionStoreError::AmbiguousId { ref matches, .. }) if matches.len() == 2
        ));
        assert!(matches!(
            scan.find("same"),
            Err(SessionStoreError::AmbiguousId { ref matches, .. }) if matches.len() == 2
        ));
        assert_eq!(
            scan.find("abc-one").unwrap().unwrap().working_dir,
            PathBuf::from("/one")
        );
        assert!(scan.find("missing").unwrap().is_none());
        assert!(matches!(
            scan.find("../escape"),
            Err(SessionStoreError::InvalidId { .. })
        ));
    }

    #[test]
    fn catalog_reports_orphan_native_sidecars_but_ignores_persistent_locks() {
        let root = tempfile::tempdir().unwrap();
        let bucket = root.path().join("0123456789abcdef");
        let mgr = SessionManager::with_root(&bucket);
        mgr.save_snapshot("orphan", &snap(&["x"])).unwrap();
        let lock_only = mgr.acquire_lease("deleted").unwrap();
        drop(lock_only);

        let scan = SessionManager::scan_catalog(root.path());

        assert!(scan.entries.is_empty());
        assert_eq!(scan.diagnostics.len(), 1);
        assert!(scan.diagnostics[0].path.ends_with("orphan.snapshot"));
        assert_eq!(scan.diagnostics[0].kind, CatalogDiagnosticKind::Corrupt);
    }

    #[test]
    fn catalog_ignores_session_auxiliary_artifacts_as_sources() {
        let root = tempfile::tempdir().unwrap();
        let bucket = root.path().join("0123456789abcdef");
        std::fs::create_dir_all(&bucket).unwrap();
        std::fs::write(root.path().join(".catalog-index.json"), b"{}").unwrap();
        std::fs::write(root.path().join(".catalog-index.tmp-1234"), b"{}").unwrap();
        let id = "bae75c33-b339-49cd-9e0a-f8dd3ea881a6";
        for name in [
            format!("{id}.display.jsonl"),
            format!("{id}.display.idx.jsonl"),
            format!("{id}.display.meta.json"),
            format!("{id}.toolmetrics.jsonl"),
            format!("{id}.model-switches.jsonl"),
            format!("{id}.trace.jsonl"),
            format!("{id}.trace.jsonl.old"),
            format!("{id}.images.json"),
            format!("{id}.pending_permission.json"),
            format!("{id}.precompact.json"),
        ] {
            std::fs::write(bucket.join(name), b"{}").unwrap();
        }

        let scan = SessionManager::scan_catalog(root.path());

        assert!(scan.entries.is_empty());
        assert!(
            scan.diagnostics.is_empty(),
            "session-owned auxiliaries and catalog index files must never become catalog sources: {:?}",
            scan.diagnostics
        );
    }

    #[test]
    fn catalog_disk_cache_version_bump_invalidates_stale_diagnostics() {
        let root = tempfile::tempdir().unwrap();
        let bucket = root.path().join("0123456789abcdef");
        std::fs::create_dir_all(&bucket).unwrap();
        let trace = bucket.join("bae75c33-b339-49cd-9e0a-f8dd3ea881a6.trace.jsonl");
        std::fs::write(&trace, b"{}").unwrap();

        let sig = catalog_signature(root.path());
        for stale_payload in [
            serde_json::json!({
                "sig": sig,
                "scan": {
                    "entries": [],
                    "diagnostics": [{
                        "project_bucket": null,
                        "path": root.path().join(".catalog-index.json"),
                        "kind": "InvalidId",
                        "message": "stale false positive"
                    }]
                }
            }),
            serde_json::json!({
                "version": 2,
                "sig": sig,
                "scan": {
                    "entries": [],
                    "diagnostics": [{
                        "project_bucket": "0123456789abcdef",
                        "path": bucket.join("bae75c33-b339-49cd-9e0a-f8dd3ea881a6.precompact.json"),
                        "kind": "Corrupt",
                        "message": "corrupt legacy session: missing field `id`"
                    }]
                }
            }),
        ] {
            std::fs::write(
                catalog_index_path(root.path()),
                serde_json::to_vec(&stale_payload).unwrap(),
            )
            .unwrap();

            let scan = SessionManager::scan_catalog(root.path());
            assert!(
                scan.diagnostics.is_empty(),
                "stale disk catalog cache must not replay obsolete diagnostics: {:?}",
                scan.diagnostics
            );
        }
    }

    #[test]
    fn catalog_keeps_native_session_with_display_artifacts_single_and_clean() {
        let root = tempfile::tempdir().unwrap();
        let bucket = root.path().join("0123456789abcdef");
        let mgr = SessionManager::with_root(&bucket);
        let id = "display-native";
        let lease = mgr.acquire_lease(id).unwrap();
        let mut meta = SessionMeta::new(id, "/project", 1);
        meta.owner = StorageOwner::Native;
        meta.message_count = 1;
        mgr.commit_native_import(
            &lease,
            Some(&snap(&["hello"])),
            Some(&PresentationFile::default()),
            &meta,
        )
        .unwrap();
        mgr.append_display_user(id, "prompt-1", "hello", &[], None)
            .unwrap();
        let _ = mgr.read_display(id).unwrap();

        let scan = SessionManager::scan_catalog(root.path());

        assert_eq!(scan.entries.len(), 1);
        assert_eq!(scan.entries[0].id, id);
        assert!(
            scan.diagnostics.is_empty(),
            "display sidecars of a healthy session are not damage: {:?}",
            scan.diagnostics
        );
    }

    #[test]
    fn logical_delete_requires_the_same_bucket_lease_and_keeps_lock_files() {
        let root = tempfile::tempdir().unwrap();
        let bucket_a = root.path().join("aaaaaaaaaaaaaaaa");
        let bucket_b = root.path().join("bbbbbbbbbbbbbbbb");
        let mgr_a = SessionManager::with_root(&bucket_a);
        let mgr_b = SessionManager::with_root(&bucket_b);
        mgr_b.write_meta(&SessionMeta::new("s1", "/p", 1)).unwrap();
        mgr_b.save_snapshot("s1", &snap(&["x"])).unwrap();
        std::fs::write(mgr_b.jsonl_path("s1").unwrap(), b"{}\n").unwrap();
        mgr_b
            .write_presentation("s1", &PresentationFile::default())
            .unwrap();
        write_legacy_catalog_session(&bucket_b, "s1", "/p", 1);
        let wrong_bucket_lease = mgr_a.acquire_lease("s1").unwrap();

        assert!(matches!(
            mgr_b.delete(&wrong_bucket_lease),
            Err(SessionStoreError::LeaseMismatch { ref id, .. }) if id == "s1"
        ));
        assert!(mgr_b.snapshot_path("s1").unwrap().exists());

        let lease = mgr_b.acquire_lease("s1").unwrap();
        mgr_b.delete(&lease).unwrap();
        assert!(!mgr_b.meta_path("s1").unwrap().exists());
        assert!(!mgr_b.snapshot_path("s1").unwrap().exists());
        assert!(!mgr_b.jsonl_path("s1").unwrap().exists());
        assert!(!mgr_b.presentation_path("s1").unwrap().exists());
        assert!(!bucket_b.join("s1.json").exists());
        assert!(bucket_b.join("s1.lease").exists());
        assert!(bucket_b.join("s1.meta.lock").exists());

        mgr_b.delete(&lease).unwrap();
        let scan = SessionManager::scan_catalog(root.path());
        assert!(scan.entries.is_empty());
        assert!(scan.diagnostics.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn logical_delete_validates_every_target_before_removing_anything() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.save_snapshot("s1", &snap(&["keep"])).unwrap();
        let outside = dir.path().join("outside");
        std::fs::write(&outside, b"outside").unwrap();
        symlink(&outside, dir.path().join("s1.json")).unwrap();
        let lease = mgr.acquire_lease("s1").unwrap();

        assert!(matches!(
            mgr.delete(&lease),
            Err(SessionStoreError::UnsafeFile { .. })
        ));
        assert!(mgr.snapshot_path("s1").unwrap().exists());
        assert_eq!(std::fs::read(&outside).unwrap(), b"outside");
    }

    #[test]
    fn delete_removes_all_session_files_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.write_meta(&SessionMeta::new("s1", "/p", 1)).unwrap();
        mgr.save_snapshot("s1", &snap(&["x"])).unwrap();
        std::fs::write(mgr.jsonl_path("s1").unwrap(), b"{}\n").unwrap();
        mgr.write_presentation("s1", &PresentationFile::default())
            .unwrap();

        let lease = mgr.acquire_lease("s1").unwrap();
        std::fs::write(mgr.todo_board_path("s1").unwrap(), b"{}").unwrap();
        std::fs::write(mgr.pending_permission_path("s1").unwrap(), b"{}").unwrap();
        assert!(mgr.todo_board_path("s1").unwrap().exists());
        assert!(mgr.pending_permission_path("s1").unwrap().exists());
        mgr.save_rewind_transaction_with_lease(
            &lease,
            &super::super::rewind::RewindTransactionJournal {
                version: super::super::rewind::TRANSACTION_VERSION,
                previous_points: Vec::new(),
                retained_points: Vec::new(),
                recovery_tree: None,
                restored_files: Vec::new(),
                target_snapshot: None,
                committed: false,
            },
        )
        .unwrap();
        mgr.delete(&lease).unwrap();
        assert!(!mgr.meta_path("s1").unwrap().exists());
        assert!(!mgr.snapshot_path("s1").unwrap().exists());
        assert!(!mgr.jsonl_path("s1").unwrap().exists());
        assert!(!mgr.presentation_path("s1").unwrap().exists());
        assert!(!mgr.rewind_transaction_path("s1").unwrap().exists());
        assert!(!mgr.todo_board_path("s1").unwrap().exists());
        assert!(!mgr.pending_permission_path("s1").unwrap().exists());
        // Idempotent: deleting again is fine.
        mgr.delete(&lease).unwrap();
    }

    #[test]
    fn delete_purges_todo_board_from_memory() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.write_meta(&SessionMeta::new("s_purge", "/p", 1))
            .unwrap();
        mgr.save_snapshot("s_purge", &snap(&["task turn"])).unwrap();

        let item = crate::tools::TodoItem {
            id: None,
            content: "in-memory task to purge".into(),
            status: crate::tools::TodoStatus::InProgress,
        };
        crate::tools::commit_todo_board("s_purge", &[item]);
        assert!(crate::tools::read_todo_board("s_purge").is_some());

        let lease = mgr.acquire_lease("s_purge").unwrap();
        mgr.delete(&lease).unwrap();
        assert!(
            crate::tools::read_todo_board("s_purge").is_none(),
            "in-memory todo board must be fully purged on session delete"
        );
    }

    #[test]
    fn fork_native_session_preserves_todo_board_on_disk_and_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let source_lease = mgr.acquire_lease("source_todo").unwrap();
        let snapshot = snap(&["first turn", "second turn"]);
        let presentation = PresentationFile {
            v: PRESENTATION_VERSION,
            entries: vec![],
        };
        let mut source_meta = SessionMeta::new("source_todo", "/project", 10);
        source_meta.owner = StorageOwner::Native;
        source_meta.turn_count = 2;
        source_meta.message_count = 2;
        mgr.commit_native_import(
            &source_lease,
            Some(&snapshot),
            Some(&presentation),
            &source_meta,
        )
        .unwrap();

        let task = crate::tools::TodoItem {
            id: None,
            content: "retained branched task".into(),
            status: crate::tools::TodoStatus::InProgress,
        };
        crate::tools::commit_todo_board("source_todo", &[task.clone()]);
        mgr.save_snapshot("source_todo", &snapshot).unwrap();
        assert!(mgr.todo_board_path("source_todo").unwrap().is_file());

        let (forked, fork_lease) = mgr
            .fork_native_session("source_todo", "dest_todo", 20)
            .unwrap();

        assert_eq!(forked.meta.id, "dest_todo");
        assert!(
            mgr.todo_board_path("dest_todo").unwrap().is_file(),
            "forked session must inherit persisted .todo file on disk"
        );

        let inherited_board = crate::tools::read_todo_board("dest_todo")
            .expect("forked session must inherit live todo board in memory");
        assert_eq!(inherited_board.items.len(), 1);
        assert_eq!(inherited_board.items[0].content, "retained branched task");
        assert_eq!(
            inherited_board.items[0].status,
            crate::tools::TodoStatus::InProgress
        );

        // Cleanup
        mgr.delete(&fork_lease).unwrap();
        assert!(!mgr.todo_board_path("dest_todo").unwrap().exists());
        assert!(crate::tools::read_todo_board("dest_todo").is_none());

        mgr.delete(&source_lease).unwrap();
        assert!(!mgr.todo_board_path("source_todo").unwrap().exists());
        assert!(crate::tools::read_todo_board("source_todo").is_none());
    }

    #[test]
    fn fork_native_session_restores_todo_board_to_memory_when_source_only_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let source_lease = mgr.acquire_lease("source_cold").unwrap();
        let snapshot = snap(&["turn 1"]);
        let presentation = PresentationFile {
            v: PRESENTATION_VERSION,
            entries: vec![],
        };
        let mut source_meta = SessionMeta::new("source_cold", "/project", 10);
        source_meta.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &source_lease,
            Some(&snapshot),
            Some(&presentation),
            &source_meta,
        )
        .unwrap();

        // Write .todo directly on disk, but ensure it is not registered in memory
        let board = crate::tools::TodoBoard {
            id: "cold-board-1".into(),
            seq: 1,
            revision: 0,
            items: vec![crate::tools::TodoItem {
                id: None,
                content: "cold persisted task".into(),
                status: crate::tools::TodoStatus::Pending,
            }],
        };
        let bytes = serde_json::to_vec(&board).unwrap();
        std::fs::write(mgr.todo_board_path("source_cold").unwrap(), bytes).unwrap();
        assert!(crate::tools::read_todo_board("source_cold").is_none());

        let (forked, fork_lease) = mgr
            .fork_native_session("source_cold", "dest_cold", 20)
            .unwrap();
        assert_eq!(forked.meta.id, "dest_cold");
        assert!(mgr.todo_board_path("dest_cold").unwrap().is_file());

        let restored = crate::tools::read_todo_board("dest_cold").expect(
            "forked session must restore todo board to memory even when source was cold on disk",
        );
        assert_eq!(restored.items.len(), 1);
        assert_eq!(restored.items[0].content, "cold persisted task");
        assert_eq!(restored.items[0].status, crate::tools::TodoStatus::Pending);

        mgr.delete(&fork_lease).unwrap();
        assert!(!mgr.todo_board_path("dest_cold").unwrap().exists());
        assert!(crate::tools::read_todo_board("dest_cold").is_none());

        mgr.delete(&source_lease).unwrap();
        assert!(!mgr.todo_board_path("source_cold").unwrap().exists());
        assert!(crate::tools::read_todo_board("source_cold").is_none());
    }

    #[test]
    fn native_runtime_mutation_persists_and_clears_todo_board() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let session_id = "test_mutation_todo";
        let lease = mgr.acquire_lease(session_id).unwrap();
        let snapshot = snap(&["turn 1"]);
        let presentation = PresentationFile {
            v: PRESENTATION_VERSION,
            entries: vec![],
        };
        let mut meta = SessionMeta::new(session_id, "/project", 10);
        meta.owner = StorageOwner::Native;
        mgr.commit_native_import(&lease, Some(&snapshot), Some(&presentation), &meta)
            .unwrap();

        // 1. Commit active task, then commit_native_runtime_mutation -> .todo should be persisted on disk
        let task = crate::tools::TodoItem {
            id: None,
            content: "task in progress".into(),
            status: crate::tools::TodoStatus::InProgress,
        };
        crate::tools::commit_todo_board(session_id, &[task]);
        mgr.commit_native_runtime_mutation(&lease, &snapshot, |_, _, _| Ok(()))
            .unwrap();
        assert!(
            mgr.todo_board_path(session_id).unwrap().is_file(),
            "active todo must be persisted by commit_native_runtime_mutation"
        );

        // 2. Mark completed and closed -> commit_native_runtime_mutation must delete the .todo file
        assert!(crate::tools::close_todo_board_if_complete(session_id).is_none()); // only 1 task and it's in_progress
        let completed_task = crate::tools::TodoItem {
            id: None,
            content: "task in progress".into(),
            status: crate::tools::TodoStatus::Completed,
        };
        crate::tools::commit_todo_board(session_id, &[completed_task]);
        let closed = crate::tools::close_todo_board_if_complete(session_id);
        assert!(closed.is_some(), "all items completed must close the board");

        mgr.commit_native_runtime_mutation(&lease, &snapshot, |_, _, _| Ok(()))
            .unwrap();
        assert!(
            !mgr.todo_board_path(session_id).unwrap().exists(),
            "completed and closed todo file must be deleted by commit_native_runtime_mutation"
        );

        mgr.delete(&lease).unwrap();
    }

    #[test]
    fn load_snapshot_does_not_resurrect_completed_or_stale_todo_board() {
        use jeikcode_kernel::message::Message;
        use jeikcode_kernel::tool::ToolCall;

        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let session_id = "test_stale_resurrect";

        // Case 1: Disk has a .todo file where all items are completed -> load_snapshot must delete it and NOT resurrect
        let completed_board = crate::tools::TodoBoard {
            id: "todo-done".into(),
            seq: 1,
            revision: 0,
            items: vec![crate::tools::TodoItem {
                id: None,
                content: "already done task".into(),
                status: crate::tools::TodoStatus::Completed,
            }],
        };
        let bytes = serde_json::to_vec(&completed_board).unwrap();
        std::fs::write(mgr.todo_board_path(session_id).unwrap(), bytes).unwrap();
        let empty_snap = SessionSnapshot::new(Vec::new());
        mgr.save_snapshot(session_id, &empty_snap).unwrap();

        // Ensure memory is clean
        crate::tools::purge_todo_board(session_id);
        assert!(crate::tools::read_todo_board(session_id).is_none());

        // load_snapshot should NOT restore completed board and should remove the file
        let loaded = mgr.load_snapshot(session_id).unwrap();
        assert_eq!(loaded.messages.len(), 0);
        assert!(
            crate::tools::read_todo_board(session_id).is_none(),
            "completed todo board must NOT be resurrected into memory"
        );
        assert!(
            !mgr.todo_board_path(session_id).unwrap().exists(),
            "completed todo file on disk must be cleaned up"
        );

        // Case 2: Disk has an old .todo file with an InProgress task, but transcript shows it was already completed
        let stale_board = crate::tools::TodoBoard {
            id: "todo-stale".into(),
            seq: 1,
            revision: 0,
            items: vec![crate::tools::TodoItem {
                id: None,
                content: "step 1".into(),
                status: crate::tools::TodoStatus::InProgress,
            }],
        };
        let stale_bytes = serde_json::to_vec(&stale_board).unwrap();
        std::fs::write(mgr.todo_board_path(session_id).unwrap(), stale_bytes).unwrap();

        // Create transcript where step 1 was added then completed
        let transcript_msgs = vec![
            Message::user("do work"),
            Message::assistant(
                "",
                vec![ToolCall {
                    id: "c1".into(),
                    name: "todo_write".into(),
                    arguments: r#"{"actions":[{"action":"add","content":"step 1"}]}"#.into(),
                }],
            ),
            Message::tool_result("c1", "Added task: step 1", false),
            Message::assistant(
                "",
                vec![ToolCall {
                    id: "c2".into(),
                    name: "todo_write".into(),
                    arguments: r#"{"actions":[{"id":1,"status":"completed"}]}"#.into(),
                }],
            ),
            Message::tool_result("c2", "#1 -> completed", false),
        ];
        let mut snap_with_history = SessionSnapshot::new(transcript_msgs);
        snap_with_history
            .messages
            .push(Message::user("is todo empty?"));

        // Save snapshot without triggering persist_todo_board overwrite by writing directly or save_snapshot
        let snap_bytes =
            serialize_bounded(&snap_with_history, "snapshot", MAX_SNAPSHOT_BYTES).unwrap();
        atomic_write(&mgr.snapshot_path(session_id).unwrap(), &snap_bytes).unwrap();

        // Memory clean
        crate::tools::purge_todo_board(session_id);
        assert!(crate::tools::read_todo_board(session_id).is_none());
        assert!(mgr.todo_board_path(session_id).unwrap().is_file());

        // load_snapshot should detect transcript is completed, delete the stale disk file and NOT restore
        let _ = mgr.load_snapshot(session_id).unwrap();
        assert!(
            crate::tools::read_todo_board(session_id).is_none(),
            "stale todo board must NOT be resurrected when transcript is completed"
        );
        assert!(
            !mgr.todo_board_path(session_id).unwrap().exists(),
            "stale todo file on disk must be cleaned up"
        );
    }

    #[test]
    fn native_runtime_mutation_commits_snapshot_presentation_then_meta_under_lease() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut original_meta = SessionMeta::new("s1", "/p", 1);
        original_meta.owner = StorageOwner::Native;
        original_meta.message_count = 2;
        mgr.write_meta(&original_meta).unwrap();
        mgr.save_snapshot("s1", &snap(&["before", "removed"]))
            .unwrap();
        mgr.write_presentation(
            "s1",
            &PresentationFile {
                v: super::super::presentation::PRESENTATION_VERSION,
                entries: vec![],
            },
        )
        .unwrap();
        let lease = mgr.acquire_lease("s1").unwrap();
        let next_snapshot = snap(&["after"]);
        let mut next_meta = original_meta;
        next_meta.message_count = 1;
        let next_presentation = PresentationFile::default();

        let receipt = mgr
            .commit_native_runtime_mutation(&lease, &next_snapshot, |_, meta, presentation| {
                *meta = next_meta.clone();
                *presentation = next_presentation.clone();
                Ok("committed")
            })
            .unwrap();

        assert_eq!(receipt, "committed");
        assert_eq!(mgr.load_snapshot("s1").unwrap(), next_snapshot);
        assert_eq!(mgr.read_presentation("s1").unwrap(), next_presentation);
        assert_eq!(mgr.read_meta("s1").unwrap(), next_meta);
    }

    #[test]
    fn invalid_runtime_mutation_writes_none_of_the_three_artifacts() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        let before_snapshot = snap(&["before"]);
        let before_presentation = PresentationFile::default();
        let lease = mgr.acquire_lease("s1").unwrap();
        mgr.commit_native_import(
            &lease,
            Some(&before_snapshot),
            Some(&before_presentation),
            &meta,
        )
        .unwrap();

        let result = mgr.commit_native_runtime_mutation(
            &lease,
            &snap(&["must not be published"]),
            |_, meta, presentation| {
                meta.id = "different-session".into();
                presentation.entries.push(PresentationEntry {
                    anchor: DisplayAnchor::AtStart,
                    role: PresentationRole::Assistant,
                    text: "must not be published".into(),
                });
                Ok(())
            },
        );

        assert!(matches!(
            result,
            Err(SessionStoreError::Corrupt {
                kind: "session meta",
                ..
            })
        ));
        assert_eq!(mgr.load_snapshot("s1").unwrap(), before_snapshot);
        assert_eq!(mgr.read_presentation("s1").unwrap(), before_presentation);
        assert_eq!(mgr.read_meta("s1").unwrap(), meta);
    }

    #[test]
    fn runtime_mutation_rejects_incomplete_native_aggregate_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        let before_snapshot = snap(&["before"]);
        mgr.write_meta(&meta).unwrap();
        mgr.save_snapshot("s1", &before_snapshot).unwrap();
        let lease = mgr.acquire_lease("s1").unwrap();

        let result = mgr.commit_native_runtime_mutation(
            &lease,
            &snap(&["must not be published"]),
            |_, meta, _presentation| {
                meta.updated_at = 2;
                Ok(())
            },
        );

        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(mgr.load_snapshot("s1").unwrap(), before_snapshot);
        assert_eq!(mgr.read_meta("s1").unwrap(), meta);
        assert!(!mgr.presentation_path("s1").unwrap().exists());
    }

    #[test]
    fn runtime_mutation_rolls_back_all_preimages_after_presentation_replacement_error() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let mut meta = SessionMeta::new("s1", "/before", 1);
        meta.owner = StorageOwner::Native;
        let snapshot = snap(&["before"]);
        let presentation = PresentationFile::default();
        mgr.commit_native_import(&lease, Some(&snapshot), Some(&presentation), &meta)
            .unwrap();
        let before = native_artifact_bytes(&mgr, "s1");
        mgr.fail_commit_write(
            CommitArtifact::Presentation,
            CommitFaultTiming::AfterReplace,
        );

        let error = mgr
            .commit_native_runtime_mutation(&lease, &snap(&["after"]), |_, meta, presentation| {
                meta.working_dir = "/after".into();
                presentation
                    .entries
                    .push(presentation_entry(DisplayAnchor::AtStart, "after"));
                Ok(())
            })
            .unwrap_err();

        assert!(matches!(error, SessionStoreError::Io { .. }));
        assert_eq!(native_artifact_bytes(&mgr, "s1"), before);
    }

    #[test]
    fn runtime_mutation_rolls_back_all_preimages_after_meta_replacement_error() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let mut meta = SessionMeta::new("s1", "/before", 1);
        meta.owner = StorageOwner::Native;
        let snapshot = snap(&["before"]);
        let presentation = PresentationFile::default();
        mgr.commit_native_import(&lease, Some(&snapshot), Some(&presentation), &meta)
            .unwrap();
        mgr.take_commit_write_log();
        let before = native_artifact_bytes(&mgr, "s1");
        mgr.fail_commit_write(CommitArtifact::Meta, CommitFaultTiming::AfterReplace);

        let error = mgr
            .commit_native_runtime_mutation(&lease, &snap(&["after"]), |_, meta, presentation| {
                meta.working_dir = "/after".into();
                presentation
                    .entries
                    .push(presentation_entry(DisplayAnchor::AtStart, "after"));
                Ok(())
            })
            .unwrap_err();

        assert!(matches!(error, SessionStoreError::Io { .. }));
        assert_eq!(native_artifact_bytes(&mgr, "s1"), before);
        assert_eq!(
            mgr.take_commit_write_log(),
            vec![
                CommitArtifact::Snapshot,
                CommitArtifact::Presentation,
                CommitArtifact::Meta,
                CommitArtifact::Meta,
                CommitArtifact::Presentation,
                CommitArtifact::Snapshot,
            ]
        );
    }

    #[test]
    fn runtime_mutation_reports_uncertain_commit_when_rollback_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let mut meta = SessionMeta::new("s1", "/before", 1);
        meta.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &lease,
            Some(&snap(&["before"])),
            Some(&PresentationFile::default()),
            &meta,
        )
        .unwrap();
        mgr.fail_commit_write(
            CommitArtifact::Presentation,
            CommitFaultTiming::AfterReplace,
        );
        mgr.fail_commit_write(
            CommitArtifact::Presentation,
            CommitFaultTiming::BeforeReplace,
        );

        let error = mgr
            .commit_native_runtime_mutation(&lease, &snap(&["after"]), |_, meta, presentation| {
                meta.working_dir = "/after".into();
                presentation
                    .entries
                    .push(presentation_entry(DisplayAnchor::AtStart, "after"));
                Ok(())
            })
            .unwrap_err();

        assert!(matches!(
            error,
            SessionStoreError::UncertainCommit {
                ref rollback_errors,
                ..
            } if !rollback_errors.is_empty()
        ));
    }

    #[test]
    fn runtime_mutation_does_not_rewrite_unchanged_sidecars() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let mut meta = SessionMeta::new("s1", "/before", 1);
        meta.owner = StorageOwner::Native;
        let snapshot = snap(&["same"]);
        mgr.commit_native_import(
            &lease,
            Some(&snapshot),
            Some(&PresentationFile::default()),
            &meta,
        )
        .unwrap();
        mgr.take_commit_write_log();

        mgr.commit_native_runtime_mutation(&lease, &snapshot, |_, meta, _presentation| {
            meta.updated_at = 2;
            Ok(())
        })
        .unwrap();

        assert_eq!(mgr.take_commit_write_log(), vec![CommitArtifact::Meta]);
    }

    #[test]
    fn snapshot_write_and_native_aggregate_load_wait_for_meta_lock() {
        use std::sync::mpsc::{self, RecvTimeoutError};
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let mgr = Arc::new(SessionManager::with_root(dir.path()));
        let lease = mgr.acquire_lease("s1").unwrap();
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &lease,
            Some(&snap(&["before"])),
            Some(&PresentationFile::default()),
            &meta,
        )
        .unwrap();

        let (lock_entered_tx, lock_entered_rx) = mpsc::channel();
        let (release_lock_tx, release_lock_rx) = mpsc::channel();
        let lock_mgr = Arc::clone(&mgr);
        let lock_thread = std::thread::spawn(move || {
            lock_mgr
                .with_meta_lock("s1", || {
                    lock_entered_tx.send(()).unwrap();
                    release_lock_rx.recv().unwrap();
                    Ok(())
                })
                .unwrap();
        });
        lock_entered_rx.recv().unwrap();

        let (save_started_tx, save_started_rx) = mpsc::channel();
        let (save_done_tx, save_done_rx) = mpsc::channel();
        let save_mgr = Arc::clone(&mgr);
        let save_thread = std::thread::spawn(move || {
            save_started_tx.send(()).unwrap();
            let result = save_mgr.save_snapshot("s1", &snap(&["after"]));
            save_done_tx.send(result).unwrap();
        });
        save_started_rx.recv().unwrap();
        assert!(matches!(
            save_done_rx.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout)
        ));

        let (load_started_tx, load_started_rx) = mpsc::channel();
        let (load_done_tx, load_done_rx) = mpsc::channel();
        let load_mgr = Arc::clone(&mgr);
        let load_thread = std::thread::spawn(move || {
            load_started_tx.send(()).unwrap();
            let result = load_mgr.load_native_session("s1");
            load_done_tx.send(result).unwrap();
        });
        load_started_rx.recv().unwrap();
        assert!(matches!(
            load_done_rx.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout)
        ));

        release_lock_tx.send(()).unwrap();
        lock_thread.join().unwrap();
        save_done_rx.recv().unwrap().unwrap();
        load_done_rx.recv().unwrap().unwrap();
        save_thread.join().unwrap();
        load_thread.join().unwrap();
    }

    #[test]
    fn update_meta_returns_fresh_state_decision_without_overwriting_user_rename() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        mgr.write_meta(&meta).unwrap();
        mgr.rename("s1", "User title").unwrap();

        let renamed = mgr
            .update_meta("s1", |meta| {
                if meta.user_renamed || meta.ai_named {
                    false
                } else {
                    meta.name = "AI title".into();
                    meta.ai_named = true;
                    true
                }
            })
            .unwrap();

        assert!(!renamed);
        let meta = mgr.read_meta("s1").unwrap();
        assert_eq!(meta.name, "User title");
        assert!(meta.user_renamed);
        assert!(!meta.ai_named);
    }

    #[test]
    fn update_meta_cannot_change_storage_owner() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        mgr.write_meta(&meta).unwrap();

        assert!(matches!(
            mgr.update_meta("s1", |meta| meta.owner = StorageOwner::Legacy),
            Err(SessionStoreError::OwnershipConflict {
                owner: StorageOwner::Legacy,
                ..
            })
        ));
        assert_eq!(mgr.read_meta("s1").unwrap(), meta);
    }

    #[test]
    fn stale_sidecar_repair_does_not_overwrite_concurrent_native_updates() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        let snapshot = snap(&["native"]);
        let presentation = PresentationFile::default();
        let lease = mgr.acquire_lease("s1").unwrap();
        mgr.commit_native_import(&lease, Some(&snapshot), Some(&presentation), &meta)
            .unwrap();
        let expected_meta = mgr.read_meta("s1").unwrap();
        let expected_presentation = mgr.read_presentation("s1").unwrap();
        let mut repaired_meta = expected_meta.clone();
        repaired_meta.updated_at = 2;

        mgr.rename("s1", "user rename").unwrap();
        mgr.append_presentation_at_latest_valid_turn(
            "s1",
            &[(PresentationRole::User, "concurrent append".into())],
            None,
        )
        .unwrap();

        let committed = mgr
            .commit_native_sidecar_repair_if_unchanged(
                &lease,
                &expected_meta,
                &snapshot,
                &expected_presentation,
                &repaired_meta,
            )
            .unwrap();

        assert!(!committed);
        assert_eq!(mgr.read_meta("s1").unwrap().name, "user rename");
        assert_eq!(
            mgr.read_presentation("s1").unwrap().entries[0].text,
            "concurrent append"
        );
    }

    #[test]
    fn stale_sidecar_repair_does_not_commit_after_snapshot_changes() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        let original_snapshot = snap(&["original"]);
        let presentation = PresentationFile::default();
        let lease = mgr.acquire_lease("s1").unwrap();
        mgr.commit_native_import(&lease, Some(&original_snapshot), Some(&presentation), &meta)
            .unwrap();
        let mut repaired_meta = meta.clone();
        repaired_meta.updated_at = 2;

        mgr.save_snapshot("s1", &snap(&["concurrent"])).unwrap();

        let committed = mgr
            .commit_native_sidecar_repair_if_unchanged(
                &lease,
                &meta,
                &original_snapshot,
                &presentation,
                &repaired_meta,
            )
            .unwrap();

        assert!(!committed);
        assert_eq!(mgr.read_meta("s1").unwrap(), meta);
    }

    #[test]
    fn native_sidecar_repair_writes_only_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        let presentation = PresentationFile {
            v: PRESENTATION_VERSION,
            entries: vec![presentation_entry(DisplayAnchor::AtStart, "keep")],
        };
        let snapshot = snap(&["native"]);
        mgr.commit_native_import(&lease, Some(&snapshot), Some(&presentation), &meta)
            .unwrap();
        let presentation_bytes = std::fs::read(mgr.presentation_path("s1").unwrap()).unwrap();
        let mut repaired_meta = meta.clone();
        repaired_meta.updated_at = 2;

        assert!(mgr
            .commit_native_sidecar_repair_if_unchanged(
                &lease,
                &meta,
                &snapshot,
                &presentation,
                &repaired_meta,
            )
            .unwrap());

        assert_eq!(mgr.read_meta("s1").unwrap(), repaired_meta);
        assert_eq!(
            std::fs::read(mgr.presentation_path("s1").unwrap()).unwrap(),
            presentation_bytes
        );
    }

    #[test]
    fn legacy_import_intent_is_durable_before_sidecar_publication() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let mut intent = SessionMeta::new("s1", "/legacy", 1);
        intent.owner = StorageOwner::Legacy;
        let mut invalid_intent = intent.clone();
        invalid_intent.import_info = Some(ImportInfo {
            legacy_schema: "legacy".into(),
            source_sha256: "0".repeat(64),
            importer_version: 1,
            kind: ImportKind::Full,
        });

        assert!(matches!(
            mgr.begin_legacy_import(&lease, &invalid_intent),
            Err(SessionStoreError::Corrupt {
                kind: "session import",
                ..
            })
        ));
        assert!(!mgr.meta_path("s1").unwrap().exists());

        mgr.begin_legacy_import(&lease, &intent).unwrap();

        assert_eq!(mgr.read_meta("s1").unwrap(), intent);
        assert!(!mgr.snapshot_path("s1").unwrap().exists());
        assert!(!mgr.presentation_path("s1").unwrap().exists());
    }

    #[test]
    fn legacy_import_intent_refuses_to_replace_native_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut native = SessionMeta::new("s1", "/native", 1);
        native.owner = StorageOwner::Native;
        mgr.write_meta(&native).unwrap();
        let lease = mgr.acquire_lease("s1").unwrap();
        let mut intent = SessionMeta::new("s1", "/legacy", 2);
        intent.owner = StorageOwner::Legacy;

        assert!(matches!(
            mgr.begin_legacy_import(&lease, &intent),
            Err(SessionStoreError::OwnershipConflict {
                owner: StorageOwner::Native,
                ..
            })
        ));
        assert_eq!(mgr.read_meta("s1").unwrap(), native);
    }

    #[test]
    fn legacy_import_intent_cas_refuses_to_downgrade_native_aggregate() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let snapshot = snap(&["native"]);
        let presentation = PresentationFile::default();
        let mut native = SessionMeta::new("s1", "/native", 1);
        native.owner = StorageOwner::Native;
        mgr.commit_native_import(&lease, Some(&snapshot), Some(&presentation), &native)
            .unwrap();
        let original_meta = std::fs::read(mgr.meta_path("s1").unwrap()).unwrap();
        let original_snapshot = std::fs::read(mgr.snapshot_path("s1").unwrap()).unwrap();
        let original_presentation = std::fs::read(mgr.presentation_path("s1").unwrap()).unwrap();
        let mut intent = native.clone();
        intent.owner = StorageOwner::Legacy;

        assert!(matches!(
            mgr.begin_legacy_import_if_unchanged(
                &lease,
                Some(&native),
                Some(&snapshot),
                Some(&presentation),
                &intent,
            ),
            Err(SessionStoreError::OwnershipConflict {
                owner: StorageOwner::Native,
                ..
            })
        ));
        assert_eq!(
            std::fs::read(mgr.meta_path("s1").unwrap()).unwrap(),
            original_meta
        );
        assert_eq!(
            std::fs::read(mgr.snapshot_path("s1").unwrap()).unwrap(),
            original_snapshot
        );
        assert_eq!(
            std::fs::read(mgr.presentation_path("s1").unwrap()).unwrap(),
            original_presentation
        );
    }

    #[test]
    fn legacy_import_intent_refuses_unconfirmed_without_expected_state_cas() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let original = SessionMeta::new("s1", "/native", 1);
        mgr.write_meta(&original).unwrap();
        let lease = mgr.acquire_lease("s1").unwrap();
        let mut intent = original.clone();
        intent.owner = StorageOwner::Legacy;

        mgr.rename("s1", "concurrent rename").unwrap();

        assert!(matches!(
            mgr.begin_legacy_import(&lease, &intent),
            Err(SessionStoreError::OwnershipConflict {
                owner: StorageOwner::Unconfirmed,
                ..
            })
        ));
        assert_eq!(mgr.read_meta("s1").unwrap().name, "concurrent rename");
    }

    #[test]
    fn legacy_import_intent_cas_preserves_concurrent_unconfirmed_state() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let original = SessionMeta::new("s1", "/native", 1);
        mgr.write_meta(&original).unwrap();
        let lease = mgr.acquire_lease("s1").unwrap();
        let mut stale_intent = original.clone();
        stale_intent.owner = StorageOwner::Legacy;

        mgr.rename("s1", "concurrent rename").unwrap();

        assert!(!mgr
            .begin_legacy_import_if_unchanged(&lease, Some(&original), None, None, &stale_intent,)
            .unwrap());
        let renamed = mgr.read_meta("s1").unwrap();
        assert_eq!(renamed.name, "concurrent rename");
        let mut fresh_intent = renamed.clone();
        fresh_intent.owner = StorageOwner::Legacy;
        assert!(mgr
            .begin_legacy_import_if_unchanged(&lease, Some(&renamed), None, None, &fresh_intent,)
            .unwrap());
        assert_eq!(mgr.read_meta("s1").unwrap(), fresh_intent);
    }

    #[test]
    fn catalog_presentation_append_selects_latest_valid_turn_under_lock() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        meta.message_count = 3;
        meta.turn_stats = vec![
            TurnStat {
                after_message: 2,
                position_valid: true,
                turn_id: 7,
                round_count: 1,
                tool_call_count: 0,
                duration_ms: 1,
                total_tokens: 1,
                errored: false,
                used_tokens: 1,
                ctx_window: 10,
                model_usage: Vec::new(),
                stop_reason: None,
            },
            TurnStat {
                after_message: 99,
                position_valid: false,
                turn_id: 8,
                round_count: 1,
                tool_call_count: 0,
                duration_ms: 1,
                total_tokens: 1,
                errored: false,
                used_tokens: 1,
                ctx_window: 10,
                model_usage: Vec::new(),
                stop_reason: None,
            },
        ];
        mgr.write_meta(&meta).unwrap();
        mgr.write_presentation("s1", &PresentationFile::default())
            .unwrap();

        let count = mgr
            .append_presentation_at_latest_valid_turn(
                "s1",
                &[(PresentationRole::Assistant, "note".into())],
                None,
            )
            .unwrap();

        assert_eq!(count, 4);
        assert_eq!(
            mgr.read_presentation("s1").unwrap().entries[0].anchor,
            DisplayAnchor::AfterTurn { turn_id: 7 }
        );
    }

    #[test]
    fn catalog_presentation_append_rejects_missing_native_presentation() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.owner = StorageOwner::Native;
        mgr.write_meta(&meta).unwrap();

        let error = mgr
            .append_presentation_at_latest_valid_turn(
                "s1",
                &[(PresentationRole::Assistant, "note".into())],
                None,
            )
            .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(!mgr.presentation_path("s1").unwrap().exists());
    }

    #[test]
    fn active_lease_rejects_second_owner_until_last_clone_drops() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let lease = mgr.acquire_lease("s1").unwrap();
        let lease_clone = lease.clone();

        assert!(matches!(
            mgr.acquire_lease("s1"),
            Err(SessionStoreError::SessionInUse { ref id, .. }) if id == "s1"
        ));
        drop(lease);
        assert!(matches!(
            mgr.acquire_lease("s1"),
            Err(SessionStoreError::SessionInUse { .. })
        ));

        drop(lease_clone);
        mgr.acquire_lease("s1").unwrap();
    }

    #[test]
    fn delete_requires_the_active_session_lease() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.save_snapshot("s1", &snap(&["keep"])).unwrap();
        let lease = mgr.acquire_lease("s1").unwrap();

        assert!(matches!(
            mgr.acquire_lease("s1"),
            Err(SessionStoreError::SessionInUse { ref id, .. }) if id == "s1"
        ));
        assert!(mgr.snapshot_path("s1").unwrap().exists());

        mgr.delete(&lease).unwrap();
        assert!(!mgr.snapshot_path("s1").unwrap().exists());
    }

    #[test]
    fn delete_removes_artifacts_dir() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.save_snapshot("s1", &snap(&["keep"])).unwrap();
        let lease = mgr.acquire_lease("s1").unwrap();
        let art = mgr.artifacts_dir("s1").unwrap();
        std::fs::create_dir_all(&art).unwrap();
        std::fs::write(art.join("deadbeefdeadbeef"), b"x").unwrap();
        assert!(art.exists());
        mgr.delete(&lease).unwrap();
        assert!(!art.exists(), "artifacts dir removed with the session");
    }

    #[cfg(unix)]
    #[test]
    fn active_lease_rejects_a_symlink_lock_file() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let target = dir.path().join("target");
        std::fs::write(&target, b"do not follow").unwrap();
        symlink(&target, mgr.lease_path("s1").unwrap()).unwrap();

        assert!(matches!(
            mgr.acquire_lease("s1"),
            Err(SessionStoreError::UnsafeFile { .. })
        ));
        assert_eq!(std::fs::read(&target).unwrap(), b"do not follow");
    }

    #[test]
    fn atomic_write_leaves_no_tmp_behind() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.save_snapshot("s1", &snap(&["x"])).unwrap();
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.path().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "no .tmp must survive a successful write"
        );
    }

    #[cfg(unix)]
    #[test]
    fn session_writers_create_and_repair_private_permissions() {
        use std::os::unix::fs::PermissionsExt;

        fn mode(path: &Path) -> u32 {
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        }

        let dir = tempfile::tempdir().unwrap();

        let atomic_path = dir.path().join("private.snapshot");
        atomic_write(&atomic_path, b"first").unwrap();
        assert_eq!(mode(&atomic_path), 0o600);
        std::fs::set_permissions(&atomic_path, fs::Permissions::from_mode(0o644)).unwrap();
        atomic_write(&atomic_path, b"second").unwrap();
        assert_eq!(
            mode(&atomic_path),
            0o600,
            "atomic replacement must tighten an existing session artifact"
        );

        let transcript_path = dir.path().join("private.jsonl");
        drop(open_append_file(&transcript_path).unwrap());
        assert_eq!(mode(&transcript_path), 0o600);
        std::fs::set_permissions(&transcript_path, fs::Permissions::from_mode(0o644)).unwrap();
        drop(open_append_file(&transcript_path).unwrap());
        assert_eq!(
            mode(&transcript_path),
            0o600,
            "opening an existing transcript for append must tighten it before writing"
        );

        let lock_path = dir.path().join("private.lease");
        drop(open_lock_file(&lock_path).unwrap());
        assert_eq!(mode(&lock_path), 0o600);
        std::fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o644)).unwrap();
        drop(open_lock_file(&lock_path).unwrap());
        assert_eq!(
            mode(&lock_path),
            0o600,
            "opening an existing session lock must tighten it before use"
        );
    }

    #[test]
    fn session_cost_groups_by_provider_and_model_without_relabeling_legacy_usage() {
        let mut meta = SessionMeta::new("cost", "/project", 1);
        let stat = |turn_id, usage: Vec<ModelUsageStat>, legacy_total| TurnStat {
            after_message: turn_id as usize * 2,
            position_valid: true,
            turn_id,
            round_count: 1,
            tool_call_count: 0,
            duration_ms: 1,
            total_tokens: legacy_total,
            errored: false,
            used_tokens: 0,
            ctx_window: 0,
            model_usage: usage,
            stop_reason: None,
        };
        let paid = Some(ModelPricing {
            input_per_million: 1.0,
            output_per_million: 3.0,
            cached_input_per_million: 0.1,
        });
        meta.turn_stats.push(stat(
            1,
            vec![ModelUsageStat {
                provider_id: "provider-a".into(),
                model_id: "same-name".into(),
                tokens: TokenBreakdown {
                    input: 100,
                    output: 20,
                    cached_input: 50,
                },
                pricing: paid,
            }],
            170,
        ));
        meta.turn_stats.push(stat(
            2,
            vec![ModelUsageStat {
                provider_id: "provider-b".into(),
                model_id: "same-name".into(),
                tokens: TokenBreakdown {
                    input: 10,
                    output: 0,
                    cached_input: 0,
                },
                pricing: None,
            }],
            10,
        ));
        meta.turn_stats.push(stat(3, Vec::new(), 40));

        let report = aggregate_session_cost(&meta);
        assert_eq!(report.models.len(), 2);
        assert_eq!(report.models[0].provider_id, "provider-a");
        assert_eq!(report.models[0].tokens.total(), 170);
        assert!(report.models[0].estimated_cost_usd.is_some());
        assert_eq!(report.models[1].provider_id, "provider-b");
        assert_eq!(report.models[1].tokens.total(), 10);
        assert_eq!(report.models[1].estimated_cost_usd, None);
        assert_eq!(report.unattributed_tokens, 40);
        assert_eq!(report.total_tokens, 220);
        assert_eq!(report.estimated_cost_usd, None);
    }

    #[test]
    fn explicit_zero_pricing_is_distinct_from_unknown_pricing() {
        let free = ModelPricing {
            input_per_million: 0.0,
            output_per_million: 0.0,
            cached_input_per_million: 0.0,
        };
        let mut meta = SessionMeta::new("free", "/project", 1);
        meta.turn_stats.push(TurnStat {
            after_message: 2,
            position_valid: true,
            turn_id: 1,
            round_count: 1,
            tool_call_count: 0,
            duration_ms: 1,
            total_tokens: 12,
            errored: false,
            used_tokens: 0,
            ctx_window: 0,
            model_usage: vec![ModelUsageStat {
                provider_id: "local".into(),
                model_id: "free-model".into(),
                tokens: TokenBreakdown {
                    input: 10,
                    output: 2,
                    cached_input: 0,
                },
                pricing: Some(free),
            }],
            stop_reason: None,
        });

        let report = aggregate_session_cost(&meta);
        assert_eq!(report.models[0].estimated_cost_usd, Some(0.0));
        assert!(report.models[0].explicitly_free);
        assert_eq!(report.estimated_cost_usd, Some(0.0));
    }

    #[test]
    fn detached_model_usage_is_aggregated_without_changing_turn_count() {
        let mut meta = SessionMeta::new("s1", "/p", 1);
        meta.detached_model_usage.push(ModelUsageStat {
            provider_id: "fast".into(),
            model_id: "fast-model".into(),
            tokens: TokenBreakdown {
                input: 10,
                output: 2,
                cached_input: 3,
            },
            pricing: None,
        });

        let report = aggregate_session_cost(&meta);
        assert_eq!(meta.turn_count, 0);
        assert_eq!(report.total_tokens, 15);
        assert_eq!(report.models.len(), 1);
        assert_eq!(report.models[0].provider_id, "fast");
        assert_eq!(report.models[0].tokens.total(), 15);
    }

    #[test]
    fn archiving_turn_stats_preserves_attributed_and_legacy_cost() {
        let mut meta = SessionMeta::new("archive", "/p", 1);
        meta.turn_stats.push(TurnStat {
            after_message: 2,
            position_valid: true,
            turn_id: 1,
            round_count: 1,
            tool_call_count: 0,
            duration_ms: 1,
            total_tokens: 12,
            errored: false,
            used_tokens: 0,
            ctx_window: 0,
            model_usage: vec![ModelUsageStat {
                provider_id: "p".into(),
                model_id: "m".into(),
                tokens: TokenBreakdown {
                    input: 10,
                    output: 2,
                    cached_input: 0,
                },
                pricing: None,
            }],
            stop_reason: None,
        });
        meta.turn_stats.push(TurnStat {
            after_message: 4,
            position_valid: true,
            turn_id: 2,
            round_count: 1,
            tool_call_count: 0,
            duration_ms: 1,
            total_tokens: 7,
            errored: false,
            used_tokens: 0,
            ctx_window: 0,
            model_usage: Vec::new(),
            stop_reason: None,
        });

        let archived = meta.archive_turn_stats_where(|_| true);

        assert_eq!(archived.len(), 2);
        assert!(meta.turn_stats.is_empty());
        assert_eq!(meta.detached_unattributed_tokens, 7);
        let report = aggregate_session_cost(&meta);
        assert_eq!(report.models[0].tokens.total(), 12);
        assert_eq!(report.unattributed_tokens, 7);
        assert_eq!(report.total_tokens, 19);

        merge_model_usage(
            &mut meta.detached_model_usage,
            ModelUsageStat {
                provider_id: "p".into(),
                model_id: "m".into(),
                tokens: TokenBreakdown {
                    input: 1,
                    output: 0,
                    cached_input: 0,
                },
                pricing: None,
            },
        );
        meta.detached_unattributed_tokens += 3;
        meta.remove_archived_turn_usage(&archived);
        let concurrent_only = aggregate_session_cost(&meta);
        assert_eq!(concurrent_only.models[0].tokens.total(), 1);
        assert_eq!(concurrent_only.unattributed_tokens, 3);
        assert_eq!(concurrent_only.total_tokens, 4);
    }

    #[test]
    fn resume_recovers_only_one_user_message_beyond_canonical() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let id = "recover-user-prompt";
        let lease = mgr.acquire_lease(id).unwrap();
        let canonical = snap(&["completed"]);
        let mut meta = SessionMeta::new(id, "/project", 1);
        meta.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &lease,
            Some(&canonical),
            Some(&PresentationFile::default()),
            &meta,
        )
        .unwrap();
        let inflight = snap(&["completed", "accepted before crash"]);
        mgr.save_inflight_snapshot(id, &inflight, true).unwrap();

        assert_eq!(
            mgr.load_native_session(id).unwrap().snapshot,
            canonical,
            "general native loads remain canonical"
        );
        assert_eq!(
            mgr.load_native_session_for_resume(&lease).unwrap(),
            (
                LoadedSession {
                    meta: mgr.read_meta(id).unwrap(),
                    snapshot: canonical,
                    presentation: PresentationFile::default(),
                },
                inflight.messages.last().cloned(),
            ),
            "the leased resume boundary returns canonical history plus a prompt to replay"
        );
    }

    #[test]
    fn resume_recovers_inflight_assistant_state() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let id = "recover-assistant-inflight";
        let lease = mgr.acquire_lease(id).unwrap();
        let canonical = snap(&["completed"]);
        let mut meta = SessionMeta::new(id, "/project", 1);
        meta.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &lease,
            Some(&canonical),
            Some(&PresentationFile::default()),
            &meta,
        )
        .unwrap();
        let inflight = SessionSnapshot::new(vec![
            Message::user("completed"),
            Message::assistant(
                "waiting on approval",
                vec![jeikcode_kernel::tool::ToolCall {
                    id: "c1".into(),
                    name: "write".into(),
                    arguments: "{}".into(),
                }],
            ),
        ]);
        mgr.save_inflight_snapshot(id, &inflight, false).unwrap();

        let (loaded, pending) = mgr.load_native_session_for_resume(&lease).unwrap();
        assert_eq!(pending, None);
        assert_eq!(
            loaded.snapshot.messages.len(),
            3,
            "dangling tool is backfilled"
        );
        assert_eq!(loaded.snapshot.messages[1].text, "waiting on approval");
        assert_eq!(
            loaded.snapshot.messages[2].tool_call_id.as_deref(),
            Some("c1")
        );
        assert!(
            mgr.has_inflight_snapshot(id),
            "in-progress checkpoints stay until turn_complete"
        );
        let mut displayed = mgr.load_native_session(id).unwrap();
        assert_eq!(displayed.snapshot, canonical);
        mgr.overlay_inflight_for_display(id, &mut displayed);
        assert_eq!(displayed.snapshot.messages[1].text, "waiting on approval");
    }

    #[test]
    fn resume_does_not_replay_after_model_processing_started() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let id = "recover-without-replay";
        let lease = mgr.acquire_lease(id).unwrap();
        let canonical = snap(&["completed"]);
        let mut meta = SessionMeta::new(id, "/project", 1);
        meta.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &lease,
            Some(&canonical),
            Some(&PresentationFile::default()),
            &meta,
        )
        .unwrap();
        let inflight = snap(&["completed", "possibly executed"]);
        mgr.save_inflight_snapshot_with_lease(&lease, &inflight, true)
            .unwrap();
        mgr.mark_inflight_not_replayable(id).unwrap();

        let (loaded, pending) = mgr.load_native_session_for_resume(&lease).unwrap();

        assert_eq!(loaded.snapshot, inflight);
        assert_eq!(pending, None);
    }

    #[test]
    fn overlay_inflight_ignores_diverging_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let id = "diverging-inflight";
        let lease = mgr.acquire_lease(id).unwrap();
        let canonical = snap(&["completed"]);
        let mut meta = SessionMeta::new(id, "/project", 1);
        meta.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &lease,
            Some(&canonical),
            Some(&PresentationFile::default()),
            &meta,
        )
        .unwrap();
        let diverging = snap(&["different history", "extra"]);
        mgr.save_inflight_snapshot(id, &diverging, false).unwrap();

        let mut displayed = mgr.load_native_session(id).unwrap();
        mgr.overlay_inflight_for_display(id, &mut displayed);
        assert_eq!(displayed.snapshot, canonical);

        let (loaded, pending) = mgr.load_native_session_for_resume(&lease).unwrap();
        assert_eq!(loaded.snapshot, canonical);
        assert_eq!(pending, None);
        assert!(
            !mgr.has_inflight_snapshot(id),
            "diverging checkpoints are cleared on resume"
        );
    }

    #[test]
    fn overlay_inflight_accepts_staged_first_user_with_leading_sacred_floor_context() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let id = "staged-first-user-inflight";
        let lease = mgr.acquire_lease(id).unwrap();

        // A fresh session's canonical snapshot is seeded with only the raw first
        // user row; the instruction blocks and persona are not in it.
        let mut first = Message::user("first question");
        first.id = Some("u-first".into());
        let canonical = SessionSnapshot::new(vec![first.clone()]);
        let mut meta = SessionMeta::new(id, "/project", 1);
        meta.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &lease,
            Some(&canonical),
            Some(&PresentationFile::default()),
            &meta,
        )
        .unwrap();

        // The inflight conversation carries the sacred-floor context before the
        // same user row, then the assistant/steer tail.
        let mut inflight_messages = vec![
            Message::system("persona"),
            Message::synthetic_user("<project_instructions>...</project_instructions>"),
            first.clone(),
        ];
        let mut assistant = Message::assistant("working", Vec::new());
        assistant.id = Some("m-1".into());
        inflight_messages.push(assistant);
        let mut steer = Message::user("steer after the first answer");
        steer.id = Some("u-steer".into());
        inflight_messages.push(steer);
        let inflight = SessionSnapshot::new(inflight_messages);
        mgr.save_inflight_snapshot(id, &inflight, false).unwrap();

        let mut displayed = mgr.load_native_session(id).unwrap();
        assert_eq!(displayed.snapshot, canonical);
        mgr.overlay_inflight_for_display(id, &mut displayed);
        assert_eq!(displayed.snapshot, inflight);

        // Resume/replay keeps the strict prefix rule; only display widens it.
        let (resumed, _) = mgr.load_native_session_for_resume(&lease).unwrap();
        assert_eq!(resumed.snapshot, canonical);
    }

    #[test]
    fn display_prefix_never_pairs_messages_by_text() {
        let mut canonical_user = Message::user("same text");
        canonical_user.id = Some("u-1".into());
        let canonical = SessionSnapshot::new(vec![canonical_user.clone()]);

        // Same text, different authoritative id: must NOT be treated as the same row.
        let mut other_user = Message::user("same text");
        other_user.id = Some("u-2".into());
        let inflight = SessionSnapshot::new(vec![
            Message::system("persona"),
            other_user,
            Message::assistant("answer", Vec::new()),
        ]);
        assert!(!snapshot_extends_display_prefix(&canonical, &inflight));

        // Id-less canonical rows fail closed even when an identical text row follows
        // extra leading context; the strict prefix check is their only path.
        let idless = SessionSnapshot::new(vec![Message::user("same text")]);
        let inflight_with_twin = SessionSnapshot::new(vec![
            Message::system("persona"),
            Message::user("same text"),
            Message::assistant("answer", Vec::new()),
        ]);
        assert!(!snapshot_extends_display_prefix(
            &idless,
            &inflight_with_twin
        ));

        // The same authoritative id with leading sacred-floor context is accepted.
        let accepted = SessionSnapshot::new(vec![
            Message::system("persona"),
            canonical_user,
            Message::assistant("answer", Vec::new()),
        ]);
        assert!(snapshot_extends_display_prefix(&canonical, &accepted));
    }

    #[test]
    fn delete_removes_the_inflight_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let id = "delete-inflight";
        let lease = mgr.acquire_lease(id).unwrap();
        let snapshot = snap(&["accepted"]);
        let mut meta = SessionMeta::new(id, "/project", 1);
        meta.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &lease,
            Some(&snapshot),
            Some(&PresentationFile::default()),
            &meta,
        )
        .unwrap();
        mgr.save_inflight_snapshot_with_lease(&lease, &snapshot, true)
            .unwrap();

        mgr.delete(&lease).unwrap();

        assert!(!mgr.has_inflight_snapshot(id));
    }

    #[test]
    fn retain_transcript_turns_drops_removed_turns_and_keeps_legacy() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let id = "retain-transcript";
        let path = mgr.jsonl_path(id).unwrap();
        let line = |turn_id: u64, user: &str| {
            serde_json::json!({
                "v": 1,
                "ts": 1,
                "iso": "x",
                "session_id": id,
                "turn_id": turn_id,
                "user": user,
                "assistant": "a",
                "usage": {}
            })
            .to_string()
        };
        std::fs::write(
            &path,
            format!(
                "{}\n{}\n{}\n{}\n",
                line(0, "legacy"),
                line(1, "one"),
                line(2, "two"),
                line(3, "three")
            ),
        )
        .unwrap();
        let surviving = BTreeSet::from([1, 3]);
        assert_eq!(mgr.retain_transcript_turns(id, &surviving).unwrap(), 1);
        let out = std::fs::read_to_string(&path).unwrap();
        assert!(out.contains("\"turn_id\":0"), "legacy record stays");
        assert!(out.contains("\"turn_id\":1"));
        assert!(!out.contains("\"turn_id\":2"), "removed turn is gone");
        assert!(out.contains("\"turn_id\":3"));
    }

    #[test]
    fn artifacts_dir_is_sibling_of_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let snap = mgr.snapshot_path("abc").unwrap();
        let art = mgr.artifacts_dir("abc").unwrap();
        assert_eq!(art, snap.with_extension("artifacts"));
    }

    #[test]
    fn session_origin_defaults_manual_and_roundtrips() {
        let mut m = SessionMeta::new("s1", "/tmp/p", 0);
        assert_eq!(m.origin, SessionOrigin::Manual); // default
        m.origin = SessionOrigin::Scheduled;
        let json = serde_json::to_string(&m).unwrap();
        let back: SessionMeta = serde_json::from_str(&json).unwrap();
        assert_eq!(back.origin, SessionOrigin::Scheduled);
        m.origin = SessionOrigin::Protocol;
        let proto: SessionMeta = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(proto.origin, SessionOrigin::Protocol);
        // old meta without the field → Manual
        let old = r#"{"id":"x","name":"n","working_dir":"/w","created_at":0,"updated_at":0}"#;
        let parsed: SessionMeta = serde_json::from_str(old).unwrap();
        assert_eq!(parsed.origin, SessionOrigin::Manual);
    }

    #[test]
    fn protocol_key_survives_display_rename_and_roundtrip() {
        let mut meta = SessionMeta::new("s1", "/tmp/p", 0);
        meta.protocol_key = Some("alice".into());
        meta.name = "Renamed in WebUI".into();
        let json = serde_json::to_string(&meta).unwrap();
        let back: SessionMeta = serde_json::from_str(&json).unwrap();
        assert_eq!(back.protocol_key.as_deref(), Some("alice"));
        assert_eq!(back.name, "Renamed in WebUI");

        // Old metadata without the field must still deserialize.
        let old = r#"{"id":"x","name":"n","working_dir":"/w","created_at":0,"updated_at":0}"#;
        let parsed: SessionMeta = serde_json::from_str(old).unwrap();
        assert!(parsed.protocol_key.is_none());
    }

    #[test]
    fn scan_session_in_bucket_locates_exact_id_without_scanning_siblings() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("proj-a");
        std::fs::create_dir_all(&project).unwrap();
        let bucket = SessionManager::project_hash(&project);
        let mgr = SessionManager::with_root(dir.path().join(&bucket));
        let meta = SessionMeta::new("target-sess-1", project.to_string_lossy(), 1);
        mgr.write_meta(&meta).unwrap();

        // 在无关分桶写入坏 JSON：单桶 O(1) 定位不得触碰或因它中断
        let bad_bucket = dir.path().join("other-bucket-ffff");
        std::fs::create_dir_all(&bad_bucket).unwrap();
        std::fs::write(bad_bucket.join("corrupt.meta.json"), b"{bad").unwrap();

        let scan = SessionManager::scan_session_in_bucket(dir.path(), &bucket, "target-sess-1");
        assert_eq!(scan.entries.len(), 1);
        assert_eq!(scan.entries[0].id, "target-sess-1");

        // 非法路径穿越 id 必须被安全拒绝返回空结果
        let rejected = SessionManager::scan_session_in_bucket(dir.path(), &bucket, "../escape");
        assert!(rejected.entries.is_empty());
    }

    #[test]
    fn overlay_inflight_accepts_post_compaction_checkpoint_and_rejects_unbumped() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let id = "compacted-inflight";
        let lease = mgr.acquire_lease(id).unwrap();

        let mut canonical = snap(&["u0", "a0", "u1", "a1"]);
        canonical.cache_epoch = 0;
        canonical.turn_counter = 2;
        canonical.request_counter = 2;
        let mut meta = SessionMeta::new(id, "/project", 1);
        meta.owner = StorageOwner::Native;
        mgr.commit_native_import(
            &lease,
            Some(&canonical),
            Some(&PresentationFile::default()),
            &meta,
        )
        .unwrap();

        // 回合内触发压缩后消息条数短于 canonical、且不再是前缀扩展，但带有递增的 cache_epoch 和压缩锚点。
        let mut post_compact = SessionSnapshot::new(vec![
            Message::synthetic_user("<!-- jeikcode:anchor v1 -->\nsummary"),
            Message::assistant("continued after compact", Vec::new()),
        ]);
        post_compact.cache_epoch = 1;
        post_compact.turn_counter = 2;
        post_compact.request_counter = 2;
        mgr.save_inflight_snapshot(id, &post_compact, false)
            .unwrap();

        let mut displayed = mgr.load_native_session(id).unwrap();
        mgr.overlay_inflight_for_display(id, &mut displayed);
        assert_eq!(displayed.snapshot, post_compact);

        // 若未递增 cache_epoch 或缺少压缩锚点，短快照仍应按分歧检查点被拒绝。
        let mut stale = post_compact.clone();
        stale.cache_epoch = 0;
        mgr.save_inflight_snapshot(id, &stale, false).unwrap();
        let mut displayed_stale = mgr.load_native_session(id).unwrap();
        mgr.overlay_inflight_for_display(id, &mut displayed_stale);
        assert_eq!(displayed_stale.snapshot, canonical);
    }

    #[test]
    fn rewrite_fork_context_updates_working_dir_without_touching_regular_dialogue() {
        let mut msgs = vec![
            Message::system(
                "<environment>\n- Project working directory: E:/old/repo\n- Git branch: main\n</environment>",
            ),
            Message::user(
                "Keep path E:/old/repo in my message\n\n<system-reminder>\nCurrent session ID: src-1 — Use this ONLY\n</system-reminder>",
            ),
            Message::assistant("- Project working directory: E:/old/repo", Vec::new()),
        ];

        rewrite_fork_context_in_messages(&mut msgs, "src-1", "dst-2", Some("G:/new/repo"), true);
        assert!(msgs[0]
            .text
            .contains("- Project working directory: G:/new/repo"));
        assert!(!msgs[0].text.contains("E:/old/repo"));
        assert!(!msgs[0].text.contains("- Git branch: main"));
        assert!(msgs[1].text.contains("Keep path E:/old/repo in my message"));
        assert!(msgs[1].text.contains("Current session ID: dst-2"));
        assert!(!msgs[1].text.contains("src-1"));
        assert_eq!(msgs[2].text, "- Project working directory: E:/old/repo");

        // 同工作区复制/移动应保留 `- Git branch:`
        let mut same_dir_msgs = vec![Message::system(
            "<environment>\n- Project working directory: `E:/old/repo`.\n- Git branch: main.\n</environment>",
        )];
        rewrite_fork_context_in_messages(
            &mut same_dir_msgs,
            "src-1",
            "dst-2",
            Some("E:/old/repo"),
            false,
        );
        assert!(same_dir_msgs[0]
            .text
            .contains("- Project working directory: `E:/old/repo`."));
        assert!(same_dir_msgs[0].text.contains("- Git branch: main."));
    }

    #[test]
    fn session_meta_catalog_and_fork_strip_verbatim_prefixes() {
        let mut meta = SessionMeta::new("s-verbatim", r"\\?\C:\Users\Administrator", 10);
        assert_eq!(meta.working_dir, r"C:\Users\Administrator");

        let entry = catalog_entry(
            "legacy-bucket".into(),
            "s-verbatim".into(),
            CatalogAggregate {
                native: Some({
                    meta.working_dir = r"\\?\C:\Users\Administrator".into();
                    meta
                }),
                legacy: None,
            },
        )
        .unwrap();
        assert_eq!(entry.working_dir, PathBuf::from(r"C:\Users\Administrator"));

        // 同目录 fork 历史污染会话时也应清洗 <environment> 与 meta 中的 `\\?\`
        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("workspace");
        fs::create_dir_all(&src_dir).unwrap();
        let mgr = SessionManager::with_root(tmp.path().join("bucket"));
        let lease = mgr.acquire_lease("src-verbatim").unwrap();
        let snap = SessionSnapshot::new(vec![
            Message::system(
                "<environment>\n- Project working directory: `//?/C:/Users/Administrator`.\n- Git branch: main.\n</environment>",
            ),
            Message::user("hi\n\n<system-reminder>\nCurrent session ID: src-verbatim\n</system-reminder>"),
        ]);
        let mut raw_meta = SessionMeta::new("src-verbatim", src_dir.to_string_lossy(), 100);
        raw_meta.owner = StorageOwner::Native;
        raw_meta.working_dir = r"\\?\C:\Users\Administrator".into();
        raw_meta.message_count = 2;
        mgr.commit_native_import(
            &lease,
            Some(&snap),
            Some(&PresentationFile::default()),
            &raw_meta,
        )
        .unwrap();
        drop(lease);

        let (forked, dst_lease) = mgr
            .fork_native_session_with_messages_into(
                &mgr,
                "src-verbatim",
                "dst-clean",
                None,
                None,
                None,
                200,
            )
            .unwrap();
        drop(dst_lease);
        assert_eq!(forked.meta.working_dir, r"C:\Users\Administrator");
        assert!(!forked.snapshot.messages[0].text.contains("//?/"));
        assert!(!forked.snapshot.messages[0].text.contains(r"\\?\"));
        // `pathnorm::to_display` 仅在 Windows 上把 `\` 转为 `/`，非 Windows 保持原始反斜杠字符不变。
        let expected_display = if cfg!(windows) {
            "C:/Users/Administrator"
        } else {
            r"C:\Users\Administrator"
        };
        assert!(forked.snapshot.messages[0].text.contains(&format!(
            "- Project working directory: `{expected_display}`."
        )));
        assert!(forked.snapshot.messages[0]
            .text
            .contains("- Git branch: main."));
    }

    #[test]
    fn fork_rewrites_inherited_ancestor_session_id_even_across_multi_hop_forks() {
        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("proj-a");
        let dst_dir = tmp.path().join("proj-b");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        let src_mgr = SessionManager::with_root(tmp.path().join("bucket-a"));
        let dst_mgr = SessionManager::with_root(tmp.path().join("bucket-b"));
        let lease = src_mgr.acquire_lease("hop-2-id").unwrap();
        let snap = SessionSnapshot::new(vec![
            Message::system("<environment>\n- Project working directory: `a`.\n</environment>"),
            Message::user(
                "first prompt\n\n<system-reminder>\nCurrent session ID: ancestor-111 — keep clean\n</system-reminder>",
            ),
        ]);
        let mut meta = SessionMeta::new("hop-2-id", src_dir.to_string_lossy(), 100);
        meta.owner = StorageOwner::Native;
        meta.message_count = 2;
        src_mgr
            .commit_native_import(
                &lease,
                Some(&snap),
                Some(&PresentationFile::default()),
                &meta,
            )
            .unwrap();
        drop(lease);

        let dst_str = dst_dir.to_string_lossy().into_owned();
        let (forked, dst_lease) = src_mgr
            .fork_native_session_with_messages_into(
                &dst_mgr,
                "hop-2-id",
                "hop-3-id",
                None,
                None,
                Some(&dst_str),
                200,
            )
            .unwrap();
        drop(dst_lease);

        assert!(!forked.snapshot.messages[1].text.contains("ancestor-111"));
        assert!(forked.snapshot.messages[1]
            .text
            .contains("Current session ID: hop-3-id — keep clean"));
    }

    #[test]
    fn telemetry_sidecar_round_trips_with_monotonic_rev() {
        let dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::with_root(dir.path());
        assert_eq!(manager.read_telemetry("s1").unwrap(), None);

        let first = manager
            .update_telemetry("s1", |telemetry| {
                telemetry.prompt = 659_934;
                telemetry.completion = 382;
                telemetry.cached = 659_584;
                telemetry.ctx_window = 1_048_576;
                telemetry.turn_id = 188;
                telemetry.request_id = Some(1193);
                telemetry.context_breakdown = Some(ContextBreakdownStats {
                    prompt: 659_934,
                    system_prompt: 3_019,
                    user_prompt: 2_720,
                    skills_prompt: 420,
                    mcp_prompt: 680,
                    tool_defs: 3_997,
                    user_request: 16_664,
                    model_output: 107_890,
                    tool_result: 139_876,
                    cold_summary: 5_435,
                    other: 333,
                    request_id: Some(1193),
                    turn_id: 188,
                });
                telemetry.turn_output = Some(TurnOutputBreakdown {
                    turn_id: 188,
                    turn_output: 349,
                    turn_billable: 2_352,
                    tool: 148,
                    body: 201,
                    reasoning: 0,
                });
            })
            .unwrap();
        assert_eq!(first.rev, 1);
        assert!(first.updated_at_ms > 0);

        let loaded = manager.read_telemetry("s1").unwrap().unwrap();
        assert_eq!(loaded, first);
        let patch = loaded.view_usage_patch();
        assert_eq!(patch["prompt"], 659_934);
        assert_eq!(patch["turn_output"], 349);
        assert_eq!(patch["turn_tool"], 148);
        assert_eq!(patch["context_breakdown"]["system_prompt"], 3_019);
        assert_eq!(patch["context_breakdown"]["skills_prompt"], 420);
        assert_eq!(patch["context_breakdown"]["mcp_prompt"], 680);

        let second = manager
            .update_telemetry("s1", |telemetry| {
                telemetry.compacted_context_tokens = Some(66_400);
                telemetry.context_breakdown = None;
            })
            .unwrap();
        assert_eq!(second.rev, 2);
        let patch = second.view_usage_patch();
        assert_eq!(patch["prompt"], 66_400);
        assert!(patch["context_breakdown"].is_null());
    }

    #[test]
    fn session_sidecar_specs_are_unique_sorted_and_cover_auxiliary_leaks() {
        let mut seen = BTreeSet::new();
        let mut prev_len = usize::MAX;
        for spec in SESSION_SIDECAR_SPECS {
            assert!(
                spec.suffix.starts_with('.'),
                "suffix must start with dot: {}",
                spec.suffix
            );
            assert!(
                seen.insert(spec.suffix),
                "duplicate suffix in SESSION_SIDECAR_SPECS: {}",
                spec.suffix
            );
            assert!(
                spec.suffix.len() <= prev_len,
                "SESSION_SIDECAR_SPECS must stay sorted longest-first before {}",
                spec.suffix
            );
            prev_len = spec.suffix.len();
        }
        assert!(is_auxiliary_session_artifact("s1.telemetry.json"));
        assert!(is_auxiliary_session_artifact("s1.todo"));
        assert!(is_auxiliary_session_artifact("s1.trace.jsonl.old"));
        assert!(is_auxiliary_session_artifact("s1.display.idx.jsonl"));
        assert!(is_auxiliary_session_artifact("s1.images.json"));
        assert_eq!(
            strip_session_suffix("abc.display.idx.jsonl").map(|(id, spec)| (id, spec.suffix)),
            Some(("abc", ".display.idx.jsonl"))
        );
        assert_eq!(
            strip_session_suffix("abc.trace.jsonl.old").map(|(id, spec)| (id, spec.suffix)),
            Some(("abc", ".trace.jsonl.old"))
        );

        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let id = "s-delete-all";
        let lease = mgr.acquire_lease(id).unwrap();
        for suffix in [
            ".meta",
            ".display.idx.jsonl",
            ".trace.jsonl",
            ".trace.jsonl.old",
            ".images.json",
            ".telemetry.json",
            ".todo",
        ] {
            std::fs::write(dir.path().join(format!("{id}{suffix}")), b"{}").unwrap();
        }
        mgr.delete(&lease).unwrap();
        for suffix in [
            ".meta",
            ".display.idx.jsonl",
            ".trace.jsonl",
            ".trace.jsonl.old",
            ".images.json",
            ".telemetry.json",
            ".todo",
        ] {
            assert!(
                !dir.path().join(format!("{id}{suffix}")).exists(),
                "delete leaked {id}{suffix}"
            );
        }
    }
}
