//! 异步预压缩（Precompute）状态机、`<id>.precompact.json` 原子持久化与跳过工具正文的语义指纹。
//!
//! 设计原则：
//! - **所有新能力严格受 `compaction_strategy == Precompute` 门控**，`Legacy` 模式永不读写侧文件；
//! - **无跨 `.await` 锁**：统一采用 `std::sync::Mutex<PrecomputeSlotState>` 管理单槽与在飞元信息，
//!   以 `generation` 代际号彻底杜绝取消 / 重算 / 落盘之间的 ABA 竞态；
//! - **会话级取消门（`CompactCancelGate`）**：单轮 Turn 在标准水位下结束绝不取消后台任务；仅在
//!   用户停止、策略切回 `Legacy`、篡改历史、`/compact <focus>`、关闭退出或切窗不兼容时触发取消。

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use jeikcode_kernel::message::{CompactionView, ContextCompactionRuntimeConfig, Message, Role};
use jeikcode_kernel::provider::PinnedProviderSnapshot;
use jeikcode_kernel::stream::{CompactionSuppressionTier, TokenUsage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::tools::output_artifact::ArtifactStore;

use super::compaction_summary::{
    calibrated_context_tokens, resolve_drain_target, span_tokens, GiantTurnSplitPlan,
    SummarizeFailure,
};
use super::span_has_non_anchor;

/// 侧文件结构版本号（与历史/未来版本失配时静默销毁视为无缓存，绝不阻塞启动）。
pub(super) const PRECOMPACT_SCHEMA_VERSION: u32 = 3;
/// 单周期连续瞬态失败熔断阈值：达到 2 次暂停本周期后台预压缩直至下次压缩成功或切换模型。
pub(super) const PRECOMPACT_TRANSIENT_BREAKER_LIMIT: u8 = 2;

/// 全局存活预压缩运行时注册表（用于在用户保存策略切回 `Legacy` 或磁盘编辑/回溯时即时跨会话止血）。
static ACTIVE_RUNTIMES: OnceLock<Mutex<HashMap<u64, Weak<PrecomputeRuntimeState>>>> =
    OnceLock::new();
static NEXT_RUNTIME_ID: AtomicU64 = AtomicU64::new(1);
/// 会话级共享预压缩槽位：同一 session 的多个短生命周期 runtime（或回合重建的 Agent）
/// 复用同一个 slot / 取消门 / 信号量，预压缩不会随 Agent/OverflowCompaction Drop 而丢失。
static SESSION_SLOTS: OnceLock<
    Mutex<HashMap<(String, Option<PathBuf>), Weak<SharedPrecomputeSlot>>>,
> = OnceLock::new();

fn registry() -> &'static Mutex<HashMap<u64, Weak<PrecomputeRuntimeState>>> {
    ACTIVE_RUNTIMES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn session_slots() -> &'static Mutex<HashMap<(String, Option<PathBuf>), Weak<SharedPrecomputeSlot>>>
{
    SESSION_SLOTS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn register_active_runtime(rt: &Arc<PrecomputeRuntimeState>) {
    let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, w| w.strong_count() > 0);
    map.insert(rt.instance_id, Arc::downgrade(rt));
}

pub(super) fn unregister_active_runtime(instance_id: u64) {
    let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
    map.remove(&instance_id);
}

/// 当策略被前端热切换回 `Legacy` 时调用：立即取消全部存活会话的在飞预压缩并清理全部持久化侧文件及 `.pin`。
pub fn cancel_all_active_precomputes_and_purge() {
    let snapshot: Vec<Arc<PrecomputeRuntimeState>> = {
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, w| w.strong_count() > 0);
        map.values().filter_map(|w| w.upgrade()).collect()
    };
    for rt in snapshot {
        rt.cancel_and_purge_all();
    }
    let mut slots = session_slots().lock().unwrap_or_else(|e| e.into_inner());
    slots.clear();
}

/// 会话删除/清空时调用：取消该会话所有存活预压缩、清理侧文件与 `.pin`，并移除会话共享槽。
pub fn cancel_session_precomputes_and_purge(session_id: &str) {
    if session_id.trim().is_empty() {
        return;
    }
    let snapshot: Vec<Arc<PrecomputeRuntimeState>> = {
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, w| w.strong_count() > 0);
        map.values()
            .filter_map(|w| w.upgrade())
            .filter(|rt| rt.session_id.as_deref() == Some(session_id))
            .collect()
    };
    for rt in snapshot {
        rt.cancel_session_all();
    }
    let mut slots = session_slots().lock().unwrap_or_else(|e| e.into_inner());
    slots.retain(|(sid, _), w| sid != session_id && w.strong_count() > 0);
}

/// 当主 Loop 外部（如 WebUI 编辑/删除/回溯或 `/undo`）修改了会话消息时：取消对应存活会话在飞任务并核销过期侧文件。
pub fn invalidate_active_precompute_for_session(session_id: &str, msgs: &[Message]) -> usize {
    let snapshot: Vec<Arc<PrecomputeRuntimeState>> = {
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, w| w.strong_count() > 0);
        map.values()
            .filter_map(|w| w.upgrade())
            .filter(|rt| rt.session_id.as_deref() == Some(session_id))
            .collect()
    };
    let mut affected = 0usize;
    for rt in snapshot {
        if rt.invalidate_if_stale(msgs) {
            affected += 1;
        }
    }
    affected
}

/// 查询指定会话当前是否存在静默执行中的后台预压缩任务（只读，供闲置 runtime 回收守卫使用）。
pub fn has_inflight_precompute_for_session(session_id: &str) -> bool {
    if session_id.trim().is_empty() {
        return false;
    }
    let snapshot: Vec<Arc<PrecomputeRuntimeState>> = {
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, w| w.strong_count() > 0);
        map.values()
            .filter_map(|w| w.upgrade())
            .filter(|rt| rt.session_id.as_deref() == Some(session_id))
            .collect()
    };
    snapshot.iter().any(|rt| {
        rt.shared
            .slot
            .try_lock()
            .is_ok_and(|g| g.inflight.is_some())
    })
}

/// 磁盘侧直接校验并作废过期 `<id>.precompact.json` 侧文件（供 Idle 会话改动主快照后复用，不依赖活动 `Agent` 实例）。
///
/// 返回 `true` 表示侧文件存在但因越界、损坏或语义指纹失配而被清理（并顺手 `unpin` 归档）。
/// 校验侧文件或进行中任务的索引边界是否合法且包含可裁剪前缀。
pub(super) fn is_sidecar_bounds_valid(
    drain_to: usize,
    summarized_end: usize,
    msg_len: usize,
) -> bool {
    drain_to > 0 && drain_to <= summarized_end && summarized_end <= msg_len && drain_to < msg_len
}

pub fn invalidate_precompute_sidecar_if_stale_at(
    precompact_path: &Path,
    archive_dir: Option<&Path>,
    msgs: &[Message],
) -> bool {
    let Some(sidecar) = load_sidecar_tolerant(precompact_path) else {
        // 若文件存在但损坏或版本失配，`load_sidecar_tolerant` 已静默删除并返回 `None`。
        return false;
    };
    let still_valid = is_sidecar_bounds_valid(sidecar.drain_to, sidecar.summarized_end, msgs.len())
        && compute_semantic_fingerprint(msgs, sidecar.summarized_end)
            == sidecar.semantic_fingerprint;
    if still_valid {
        return false;
    }
    tracing::warn!(
        session_id = precompact_path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".precompact.json"))
            .unwrap_or("-"),
        ts_ms = super::compaction_now_ms(),
        lifecycle = "precompute_invalidated",
        status = "invalidated",
        stage = "disk_sidecar",
        reason = "bounds_or_fingerprint_mismatch",
        precompact_path = %precompact_path.display(),
        messages = msgs.len(),
        summarized_end = sidecar.summarized_end,
        drain_to = sidecar.drain_to,
        "compaction precompute sidecar on disk invalidated (bounds or fingerprint mismatch)"
    );
    #[cfg(not(all(feature = "session", feature = "codeintel")))]
    let _ = std::fs::remove_file(precompact_path);
    #[cfg(all(feature = "session", feature = "codeintel"))]
    {
        let _ = std::fs::remove_file(precompact_path);
        if let Some((data_dir, sid)) = sqlite_precompact_target(precompact_path) {
            if let Ok(db) = crate::session::telemetry_db::TelemetryDb::open_shared(
                data_dir.join("telemetry.db"),
            ) {
                db.record_trace_event(
                    &sid,
                    &crate::session::eval_trace::TraceRecord::CompactionEvent {
                        v: crate::session::eval_trace::EVAL_TRACE_VERSION,
                        ts_ms: super::compaction_now_ms(),
                        turn_id: None,
                        round: None,
                        epoch_before: None,
                        epoch_after: None,
                        lifecycle: "precompute_invalidated".to_string(),
                        status: "invalidated".to_string(),
                        strategy: Some("precompute".to_string()),
                        stage: Some("disk_sidecar".to_string()),
                        duration_ms: None,
                        timeout_secs: None,
                        used_tokens: None,
                        ctx_window: None,
                        reason: Some("bounds_or_fingerprint_mismatch".to_string()),
                        error_message: None,
                        detail: Some(serde_json::json!({
                            "messages": msgs.len(),
                            "summarized_end": sidecar.summarized_end,
                            "drain_to": sidecar.drain_to,
                        })),
                    },
                );
            }
            if let Ok(store) = crate::session::SqliteSessionStore::open_shared(&data_dir) {
                let _ = store.delete_session_doc(&sid, "precompact");
            }
        }
    }
    if let (Some(dir), Some(aid)) = (archive_dir, sidecar.artifact_id.as_deref()) {
        #[cfg(all(feature = "session", feature = "codeintel"))]
        let store = match dir.parent() {
            Some(sessions_root) => ArtifactStore::new_global(
                dir.to_path_buf(),
                crate::session::default_blobs_dir_for(sessions_root),
            ),
            None => ArtifactStore::new(dir.to_path_buf()),
        };
        #[cfg(not(all(feature = "session", feature = "codeintel")))]
        let store = ArtifactStore::new(dir.to_path_buf());
        let _ = store.unpin(aid);
    }
    true
}

/// 读取 `<id>.precompact.json` 确认目前是否有“无需计算即可 0ms 消费”的有效预压缩暂存（供 Daemon 无参 `/compact` 跳过 `"compacting"` 广播）。
pub fn has_ready_sidecar_on_disk(
    precompact_path: &Path,
    msgs: &[Message],
    used_tokens: u32,
    rt: &ContextCompactionRuntimeConfig,
    budget: u32,
    mcp_enabled: bool,
    mcp_servers: &[String],
) -> bool {
    if !rt.is_precompute() {
        return false;
    }
    let Some(sidecar) = load_sidecar_tolerant(precompact_path) else {
        return false;
    };
    matches!(
        evaluate_sidecar_compatibility(
            &sidecar,
            msgs,
            used_tokens,
            rt,
            budget,
            false,
            mcp_enabled,
            mcp_servers,
        ),
        SidecarCompatibility::Compatible
    )
}

/// 会话级异步取消门（独立于单轮 Turn，支持跨多轮生存直至显式触发取消）。
#[derive(Debug, Default)]
pub(super) struct CompactCancelGate {
    tokens: Mutex<Vec<CancellationToken>>,
}

impl CompactCancelGate {
    pub(super) fn new() -> Self {
        Self {
            tokens: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn issue_token(&self) -> CancellationToken {
        let tok = CancellationToken::new();
        let mut list = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|t| !t.is_cancelled());
        list.push(tok.clone());
        tok
    }

    pub(super) fn cancel_all(&self) {
        let mut list = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        for tok in list.drain(..) {
            tok.cancel();
        }
    }
}

/// 持久化 `<id>.precompact.json` 数据契约。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct PrecomputedSidecar {
    pub(super) schema_version: u32,
    pub(super) drain_to: usize,
    pub(super) summarized_end: usize,
    pub(super) semantic_fingerprint: String,
    pub(super) summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) artifact_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) preserved_turn_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) preserved_steers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) intra_turn_rewrites: Vec<(usize, String)>,
    #[serde(default)]
    pub(super) giant_turn_split: bool,
    #[serde(default)]
    pub(super) usage: TokenUsage,
    #[serde(default)]
    pub(super) summary_mode: String,
    #[serde(default)]
    pub(super) summary_ms: u64,
    #[serde(default)]
    pub(super) nudged: bool,
    #[serde(default)]
    pub(super) created_ms: u64,
    #[serde(default)]
    pub(super) mcp_enabled: bool,
    #[serde(default)]
    pub(super) mcp_servers: Vec<String>,
}

/// 「跳过工具正文的语义指纹」：
/// 按顺序对 `[0..summarized_end)` 内消息摘要哈希以下字段：
/// 序号、角色、消息 ID、`is_steer` 标记、非 Tool 文本、tool_call_id、`tool_calls` 的 name 与 arguments。
/// **故意跳过 `Role::Tool` 输出正文与 `images` 字段**——保证工程折叠 0 误杀，而改/删/回溯立刻作废。
pub(super) fn compute_semantic_fingerprint(msgs: &[Message], summarized_end: usize) -> String {
    let mut h = Sha256::new();
    let end = summarized_end.min(msgs.len());
    h.update((end as u64).to_le_bytes());

    for (idx, m) in msgs[..end].iter().enumerate() {
        h.update(b"|M|");
        h.update((idx as u64).to_le_bytes());
        let role_tag: u8 = match m.role {
            Role::System => 0,
            Role::User => 1,
            Role::Assistant => 2,
            Role::Tool => 3,
        };
        h.update([role_tag, u8::from(m.is_steer), u8::from(m.synthetic)]);

        let id = m.id.as_deref().unwrap_or("");
        h.update((id.len() as u64).to_le_bytes());
        h.update(id.as_bytes());

        let tcid = m.tool_call_id.as_deref().unwrap_or("");
        h.update((tcid.len() as u64).to_le_bytes());
        h.update(tcid.as_bytes());

        if m.role != Role::Tool {
            // 显式跳过 Role::Tool 输出正文与内联图片；非 Tool 文本完整参与指纹。
            h.update((m.text.len() as u64).to_le_bytes());
            h.update(m.text.as_bytes());
        }

        h.update((m.tool_calls.len() as u64).to_le_bytes());
        for tc in &m.tool_calls {
            h.update((tc.name.len() as u64).to_le_bytes());
            h.update(tc.name.as_bytes());
            h.update((tc.arguments.len() as u64).to_le_bytes());
            h.update(tc.arguments.as_bytes());
        }
    }
    let digest = h.finalize();
    hex_encode(&digest)
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(all(feature = "session", feature = "codeintel"))]
fn sqlite_precompact_target(path: &Path) -> Option<(std::path::PathBuf, String)> {
    let parent = path.parent()?;
    let fname = path.file_name()?.to_str()?;
    let sid = fname.strip_suffix(".precompact.json")?;
    let (data_dir, _) = crate::session::sqlite_context_for_bucket(parent)?;
    Some((data_dir, sid.to_string()))
}

/// 原子写盘 `<id>.precompact.json`（SQLite 模式下路由进 `session_docs("precompact")`）。
pub(super) fn save_sidecar_atomic(
    path: &Path,
    sidecar: &PrecomputedSidecar,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(sidecar).map_err(std::io::Error::other)?;
    #[cfg(all(feature = "session", feature = "codeintel"))]
    if let Some((data_dir, sid)) = sqlite_precompact_target(path) {
        let store = crate::session::SqliteSessionStore::open_shared(&data_dir)?;
        return store.save_session_doc(&sid, "precompact", &bytes);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(&bytes)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;

    let mut pending = tmp;
    let mut last_err = None;
    for delay_ms in [1u64, 3, 10, 25] {
        match pending.persist(path) {
            Ok(_) => return Ok(()),
            Err(e) => {
                pending = e.file;
                last_err = Some(e.error);
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
        }
    }
    match pending.persist(path) {
        Ok(_) => Ok(()),
        Err(e) => Err(last_err.unwrap_or(e.error)),
    }
}

/// 容错加载 `<id>.precompact.json`；若遇 JSON 损坏或版本号不匹配，静默删记录视为空槽，绝不阻塞启动。
pub(super) fn load_sidecar_tolerant(path: &Path) -> Option<PrecomputedSidecar> {
    #[cfg(all(feature = "session", feature = "codeintel"))]
    if let Some((data_dir, sid)) = sqlite_precompact_target(path) {
        let store = crate::session::SqliteSessionStore::open_shared(&data_dir).ok()?;
        let bytes = store.load_session_doc(&sid, "precompact").ok()??;
        return match serde_json::from_slice::<PrecomputedSidecar>(&bytes) {
            Ok(sc) if sc.schema_version == PRECOMPACT_SCHEMA_VERSION => Some(sc),
            Ok(_) | Err(_) => {
                let _ = store.delete_session_doc(&sid, "precompact");
                None
            }
        };
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(_) => return None,
    };
    match serde_json::from_slice::<PrecomputedSidecar>(&bytes) {
        Ok(sc) if sc.schema_version == PRECOMPACT_SCHEMA_VERSION => Some(sc),
        Ok(_) | Err(_) => {
            let _ = std::fs::remove_file(path);
            None
        }
    }
}

/// 删除侧文件并解除临时归档 `.pin` 保护。
pub(super) fn purge_sidecar_and_unpin(
    path: Option<&Path>,
    artifact_id: Option<&str>,
    archive: Option<&ArtifactStore>,
) {
    if let Some(p) = path {
        #[cfg(all(feature = "session", feature = "codeintel"))]
        if let Some((data_dir, sid)) = sqlite_precompact_target(p) {
            if let Ok(store) = crate::session::SqliteSessionStore::open_shared(&data_dir) {
                let _ = store.delete_session_doc(&sid, "precompact");
            }
        } else {
            let _ = std::fs::remove_file(p);
        }
        #[cfg(not(all(feature = "session", feature = "codeintel")))]
        let _ = std::fs::remove_file(p);
    }
    if let (Some(aid), Some(store)) = (artifact_id, archive) {
        let _ = store.unpin(aid);
    }
}

/// 从拼接或指针正文中提取 16 位十六进制 `artifact=<id>` 归档标识。
pub(super) fn extract_archive_id_from_pointer(pointer: &str) -> Option<String> {
    pointer
        .lines()
        .find_map(|line| line.strip_prefix("[Verbatim archive] artifact="))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 侧文件兼容度检查结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SidecarCompatibility {
    Compatible,
    Discard { reason: &'static str },
}

/// 校验已保存（或刚从磁盘恢复）的预压缩结果在当前上下文与窗口约束下是否仍可安全换入。
pub(super) fn evaluate_sidecar_compatibility(
    sidecar: &PrecomputedSidecar,
    msgs: &[Message],
    used_tokens: u32,
    rt: &ContextCompactionRuntimeConfig,
    budget: u32,
    require_above_prefire: bool,
    mcp_enabled: bool,
    mcp_servers: &[String],
) -> SidecarCompatibility {
    if sidecar.summarized_end > msgs.len()
        || sidecar.drain_to == 0
        || sidecar.drain_to >= msgs.len()
        || sidecar.drain_to > sidecar.summarized_end
    {
        return SidecarCompatibility::Discard {
            reason: "index_out_of_bounds",
        };
    }
    if compute_semantic_fingerprint(msgs, sidecar.summarized_end) != sidecar.semantic_fingerprint {
        return SidecarCompatibility::Discard {
            reason: "fingerprint_mismatch",
        };
    }
    if sidecar.mcp_enabled != mcp_enabled || sidecar.mcp_servers != mcp_servers {
        return SidecarCompatibility::Discard {
            reason: "mcp_mount_changed",
        };
    }

    let est_pre = calibrated_context_tokens(used_tokens, msgs);
    if require_above_prefire && est_pre < rt.prefire(budget) as usize {
        return SidecarCompatibility::Discard {
            reason: "below_prefire_after_switch",
        };
    }

    let est_post = estimate_post_swap_tokens(msgs, sidecar, used_tokens);
    if est_post >= est_pre {
        return SidecarCompatibility::Discard {
            reason: "no_net_reduction",
        };
    }
    let swap_safe = rt.swap_safe(budget) as usize;
    if swap_safe > 0 && est_post >= swap_safe {
        return SidecarCompatibility::Discard {
            reason: "exceeds_swap_safe",
        };
    }
    SidecarCompatibility::Compatible
}

/// 估算如果将 `sidecar` 换入当前会话后，存活前缀与后续原文的总 Token 体量。
fn estimate_post_swap_tokens(
    msgs: &[Message],
    sidecar: &PrecomputedSidecar,
    used_tokens: u32,
) -> usize {
    let tail_est = span_tokens(&msgs[sidecar.drain_to..]);
    let summary_est = Message::synthetic_user(&sidecar.summary).estimate_tokens() as usize;
    let raw_post = summary_est + tail_est;
    let raw_total = span_tokens(msgs);
    if used_tokens > 0 && raw_total > 0 {
        let scaled =
            ((raw_post as u64).saturating_mul(used_tokens as u64) / raw_total as u64) as usize;
        raw_post.max(scaled)
    } else {
        raw_post
    }
}

/// 运行期失败抑制表与连续瞬态故障熔断器。
#[derive(Debug, Default, Clone)]
pub(super) struct CompactionSuppressionState {
    pub(super) tier: Option<CompactionSuppressionTier>,
    pub(super) last_reason: Option<String>,
    pub(super) consecutive_transient_failures: u8,
}

impl CompactionSuppressionState {
    pub(super) fn allows_background_precompute(&self) -> bool {
        self.tier.is_none()
            && self.consecutive_transient_failures < PRECOMPACT_TRANSIENT_BREAKER_LIMIT
    }

    pub(super) fn allows_sync_llm_summary(&self) -> bool {
        self.tier.is_none()
    }

    pub(super) fn record_failure(&mut self, fail: &SummarizeFailure) {
        match fail {
            SummarizeFailure::Cancelled => {
                // 用户取消 / 切策略 / 篡改触发的终止，严禁计入抑制与熔断次数！
            }
            SummarizeFailure::ProviderSuppressed { tier, message } => {
                self.tier = Some(*tier);
                self.last_reason = Some(message.clone());
            }
            SummarizeFailure::ProviderTransient { message } => {
                self.consecutive_transient_failures =
                    self.consecutive_transient_failures.saturating_add(1);
                self.last_reason = Some(message.clone());
            }
            SummarizeFailure::TimedOut => {
                self.consecutive_transient_failures =
                    self.consecutive_transient_failures.saturating_add(1);
                self.last_reason = Some("summary_timeout".to_string());
            }
            SummarizeFailure::Degenerate => {
                self.consecutive_transient_failures =
                    self.consecutive_transient_failures.saturating_add(1);
                self.last_reason = Some("summary_degenerate".to_string());
            }
            SummarizeFailure::PayloadTooLarge { .. }
            | SummarizeFailure::WindowBudgetInfeasible { .. } => {
                self.tier = Some(CompactionSuppressionTier::Size);
                self.last_reason = Some(match fail {
                    SummarizeFailure::PayloadTooLarge { message } => message.clone(),
                    other => other.log_kind().1,
                });
            }
            SummarizeFailure::NoProvider => {}
        }
    }

    pub(super) fn on_compaction_committed(&mut self) {
        self.consecutive_transient_failures = 0;
        if matches!(
            self.tier,
            Some(CompactionSuppressionTier::Size | CompactionSuppressionTier::Other)
        ) {
            self.tier = None;
            self.last_reason = None;
        }
    }

    pub(super) fn on_llm_summary_succeeded(&mut self) {
        self.tier = None;
        self.last_reason = None;
        self.consecutive_transient_failures = 0;
    }

    pub(super) fn on_main_turn_succeeded(&mut self) {
        if matches!(
            self.tier,
            Some(CompactionSuppressionTier::CreditBlock | CompactionSuppressionTier::Other)
        ) {
            self.tier = None;
            self.last_reason = None;
        }
    }

    pub(super) fn on_model_switched(&mut self) -> bool {
        let had_suppression = self.tier.is_some() || self.consecutive_transient_failures > 0;
        self.tier = None;
        self.last_reason = None;
        self.consecutive_transient_failures = 0;
        had_suppression
    }

    pub(super) fn suppression_label(&self) -> Option<String> {
        self.tier.map(|t| format!("{t:?}").to_lowercase())
    }
}

/// 后台在飞预压缩任务的句柄与兼容预测元数据。
#[allow(dead_code)]
pub(super) struct InFlightPrecompute {
    pub(super) generation: u64,
    pub(super) drain_to: usize,
    pub(super) summarized_end: usize,
    pub(super) semantic_fingerprint: String,
    pub(super) planned_tail_tokens: usize,
    pub(super) pinned_snapshot: PinnedProviderSnapshot,
    pub(super) cancel: CancellationToken,
    pub(super) join_handle: Option<JoinHandle<()>>,
}

impl InFlightPrecompute {
    /// 切模型冷态与小窗预测：检查该在飞任务切换后是否仍兼容且值得短等。
    pub(super) fn is_compatible_after_switch(
        &self,
        est_total_tokens: usize,
        rt: &ContextCompactionRuntimeConfig,
        new_budget: u32,
    ) -> bool {
        if !rt.is_precompute() || !rt.precompute_window_eligible(new_budget) {
            return false;
        }
        // 小切大后当前大小已远低于新起飞线：取消不白等。
        if est_total_tokens < rt.prefire(new_budget) as usize {
            return false;
        }
        // 大切小预判：即使旧预压缩写完，保留尾窗 + 摘要开销(~15K) 是否仍装进新 swap_safe？
        let swap_safe = rt.swap_safe(new_budget) as usize;
        if swap_safe > 0 && self.planned_tail_tokens.saturating_add(15_000) >= swap_safe {
            return false;
        }
        true
    }
}

/// 会话级共享预压缩状态（slot/取消门/信号量），跨 OverflowCompaction 实例存活。
///
/// 后台预压缩与前台同步摘要（Manual / Auto Tier-2 / Overflow）使用独立的取消闸门，
/// 确保切换策略调用 `cancel_all_active_precomputes_and_purge()` 时不会误杀前台正在进行的摘要；
/// 仅在删除/清空会话（`cancel_session_precomputes_and_purge`）时同时取消两把闸门。
pub(super) struct SharedPrecomputeSlot {
    pub(super) cancel_gate: CompactCancelGate,
    pub(super) fg_cancel_gate: CompactCancelGate,
    pub(super) bg_semaphore: Arc<Semaphore>,
    pub(super) slot: Mutex<PrecomputeSlotState>,
}

impl SharedPrecomputeSlot {
    fn new(saved: Option<PrecomputedSidecar>) -> Self {
        Self {
            cancel_gate: CompactCancelGate::new(),
            fg_cancel_gate: CompactCancelGate::new(),
            bg_semaphore: Arc::new(Semaphore::new(1)),
            slot: Mutex::new(PrecomputeSlotState {
                saved,
                ..PrecomputeSlotState::default()
            }),
        }
    }
}

/// `PrecomputeRuntimeState` 内部可变槽位，严格在极短同步锁内原子切换，永不持锁跨越 `.await`。
pub(super) struct PrecomputeSlotState {
    pub(super) generation: u64,
    pub(super) saved: Option<PrecomputedSidecar>,
    pub(super) inflight: Option<InFlightPrecompute>,
    pub(super) suppression: CompactionSuppressionState,
}

impl Default for PrecomputeSlotState {
    fn default() -> Self {
        Self {
            generation: 1,
            saved: None,
            inflight: None,
            suppression: CompactionSuppressionState::default(),
        }
    }
}

/// 每个 `OverflowCompaction` 实例持有的共享预压缩运行时上下文（支持从内部策略/后台任务/全局注册表安全共享）。
///
/// `slot` / `cancel_gate` / `bg_semaphore` 归 `SharedPrecomputeSlot`，同一 session 的所有实例
/// 复用同一份会话级状态；本结构体保留实例级的 provider/archive/path，资源随任务 Arc 存活。
pub(super) struct PrecomputeRuntimeState {
    pub(super) instance_id: u64,
    pub(super) precompute_path: Option<PathBuf>,
    pub(super) session_id: Option<String>,
    pub(super) telemetry_sessions_root: Option<PathBuf>,
    pub(super) archive: Option<Arc<ArtifactStore>>,
    pub(super) runtime_config: Option<jeikcode_kernel::message::SharedCompactionConfig>,
    pub(super) shared: Arc<SharedPrecomputeSlot>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_lifecycle_event(
    sessions_root: Option<&Path>,
    session_id: Option<&str>,
    lifecycle: &str,
    status: &str,
    strategy: Option<&str>,
    stage: Option<&str>,
    duration_ms: Option<u64>,
    timeout_secs: Option<u64>,
    used_tokens: Option<u64>,
    ctx_window: Option<u64>,
    reason: Option<&str>,
    error_message: Option<String>,
    detail: Option<serde_json::Value>,
) {
    #[cfg(all(feature = "session", feature = "codeintel"))]
    {
        let (Some(root), Some(sid)) = (sessions_root, session_id.filter(|s| !s.is_empty())) else {
            return;
        };
        if let Ok(db) = crate::session::telemetry_db::TelemetryDb::for_sessions_root(root) {
            db.record_trace_event(
                sid,
                &crate::session::eval_trace::TraceRecord::CompactionEvent {
                    v: crate::session::eval_trace::EVAL_TRACE_VERSION,
                    ts_ms: super::compaction_now_ms(),
                    turn_id: None,
                    round: None,
                    epoch_before: None,
                    epoch_after: None,
                    lifecycle: lifecycle.to_string(),
                    status: status.to_string(),
                    strategy: strategy.map(str::to_string),
                    stage: stage.map(str::to_string),
                    duration_ms,
                    timeout_secs,
                    used_tokens,
                    ctx_window,
                    reason: reason.map(str::to_string),
                    error_message,
                    detail,
                },
            );
        }
    }
    #[cfg(not(all(feature = "session", feature = "codeintel")))]
    {
        let _ = (
            sessions_root,
            session_id,
            lifecycle,
            status,
            strategy,
            stage,
            duration_ms,
            timeout_secs,
            used_tokens,
            ctx_window,
            reason,
            error_message,
            detail,
        );
    }
}

impl std::ops::Deref for PrecomputeRuntimeState {
    type Target = SharedPrecomputeSlot;

    fn deref(&self) -> &Self::Target {
        &self.shared
    }
}

fn trace_precompute_restored(
    sessions_root: Option<&Path>,
    session_id: Option<&str>,
    saved: Option<&PrecomputedSidecar>,
) {
    let Some(sc) = saved else {
        return;
    };
    tracing::info!(
        session_id = session_id.unwrap_or("-"),
        ts_ms = super::compaction_now_ms(),
        lifecycle = "precompute_restored",
        status = "ready",
        takeoff_at_ms = sc.created_ms,
        drain_to = sc.drain_to,
        summarized_end = sc.summarized_end,
        summary_mode = %sc.summary_mode,
        "compaction precompute sidecar restored from disk"
    );
    emit_lifecycle_event(
        sessions_root,
        session_id,
        "precompute_restored",
        "ready",
        Some("precompute"),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        Some(serde_json::json!({
            "takeoff_at_ms": sc.created_ms,
            "drain_to": sc.drain_to,
            "summarized_end": sc.summarized_end,
            "summary_mode": sc.summary_mode,
        })),
    );
}

impl PrecomputeRuntimeState {
    pub(super) fn new(
        precompute_path: Option<PathBuf>,
        session_id: Option<String>,
        telemetry_sessions_root: Option<PathBuf>,
        archive: Option<Arc<ArtifactStore>>,
        runtime_config: Option<jeikcode_kernel::message::SharedCompactionConfig>,
    ) -> Arc<Self> {
        let shared = if let Some(sid) = session_id.as_deref().filter(|sid| !sid.is_empty()) {
            let key = (sid.to_string(), precompute_path.clone());
            let mut slots = session_slots().lock().unwrap_or_else(|e| e.into_inner());
            slots.retain(|_, weak| weak.strong_count() > 0);
            if let Some(existing) = slots.get(&key).and_then(Weak::upgrade) {
                existing
            } else {
                let initial_saved = precompute_path.as_deref().and_then(load_sidecar_tolerant);
                trace_precompute_restored(
                    telemetry_sessions_root.as_deref(),
                    Some(sid),
                    initial_saved.as_ref(),
                );
                let slot = Arc::new(SharedPrecomputeSlot::new(initial_saved));
                slots.insert(key, Arc::downgrade(&slot));
                slot
            }
        } else {
            let initial_saved = precompute_path.as_deref().and_then(load_sidecar_tolerant);
            trace_precompute_restored(
                telemetry_sessions_root.as_deref(),
                None,
                initial_saved.as_ref(),
            );
            Arc::new(SharedPrecomputeSlot::new(initial_saved))
        };
        let rt = Arc::new(Self {
            instance_id: NEXT_RUNTIME_ID.fetch_add(1, Ordering::Relaxed),
            precompute_path,
            session_id,
            telemetry_sessions_root,
            archive,
            runtime_config,
            shared,
        });
        register_active_runtime(&rt);
        rt
    }

    pub(super) fn effective_config(
        &self,
        view: Option<&CompactionView<'_>>,
    ) -> ContextCompactionRuntimeConfig {
        if let Some(shared) = &self.runtime_config {
            if let Ok(guard) = shared.read() {
                return guard.clone().normalized();
            }
        }
        let mut cfg = ContextCompactionRuntimeConfig::default();
        if let Some(v) = view {
            if let Some(ct) = v.compact_threshold.filter(|t| t.is_finite() && *t > 0.0) {
                cfg.compact_threshold = ct;
            }
        }
        cfg.normalized()
    }

    /// 删除/清空会话时同时中止前台同步摘要与后台预压缩并清理侧文件。
    pub(super) fn cancel_session_all(&self) {
        self.fg_cancel_gate.cancel_all();
        self.cancel_and_purge_all();
    }

    /// 彻底取消在飞预压缩并作废侧文件及临时 `.pin`（切换 `Legacy` 策略 / 关闭清洗）。
    /// 不取消前台同步摘要（由 `fg_cancel_gate` 单独管控）。
    pub(super) fn cancel_and_purge_all(&self) {
        self.cancel_gate.cancel_all();
        let (stale_saved, inflight_handle) = {
            let mut g = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            g.generation = g.generation.saturating_add(1);
            let saved = g.saved.take();
            let h = g.inflight.take().and_then(|f| f.join_handle);
            (saved, h)
        };
        if stale_saved.is_some() || inflight_handle.is_some() {
            tracing::info!(
                session_id = self.session_id.as_deref().unwrap_or("-"),
                ts_ms = super::compaction_now_ms(),
                lifecycle = "precompute_cancelled",
                status = "cancelled",
                had_saved = stale_saved.is_some(),
                had_inflight = inflight_handle.is_some(),
                "compaction precompute cancelled and purged"
            );
            emit_lifecycle_event(
                self.telemetry_sessions_root.as_deref(),
                self.session_id.as_deref(),
                "precompute_cancelled",
                "cancelled",
                Some("precompute"),
                None,
                None,
                None,
                None,
                None,
                Some("purged"),
                None,
                Some(serde_json::json!({
                    "had_saved": stale_saved.is_some(),
                    "had_inflight": inflight_handle.is_some(),
                })),
            );
        }
        drop(inflight_handle);
        purge_sidecar_and_unpin(
            self.precompute_path.as_deref(),
            stale_saved.as_ref().and_then(|s| s.artifact_id.as_deref()),
            self.archive.as_deref(),
        );
    }

    /// 取消当前在飞任务（保留合法已落盘侧文件，例如 User Stop 或 `Drop`）。
    pub(super) fn cancel_inflight_only(&self) {
        self.cancel_gate.cancel_all();
        let (had_inflight, generation) = {
            let mut g = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            let had_inflight = g.inflight.is_some();
            g.generation = g.generation.saturating_add(1);
            g.inflight = None;
            (had_inflight, g.generation)
        };
        if had_inflight {
            tracing::info!(
                session_id = self.session_id.as_deref().unwrap_or("-"),
                ts_ms = super::compaction_now_ms(),
                lifecycle = "precompute_cancelled",
                status = "cancelled",
                generation,
                "compaction precompute inflight cancelled"
            );
            emit_lifecycle_event(
                self.telemetry_sessions_root.as_deref(),
                self.session_id.as_deref(),
                "precompute_cancelled",
                "cancelled",
                Some("precompute"),
                None,
                None,
                None,
                None,
                None,
                Some("inflight_only"),
                None,
                Some(serde_json::json!({ "generation": generation })),
            );
        }
    }

    /// 仅核验语义指纹；若因用户 edit/delete/rewind 失配，立即取消在飞、删除侧文件并 `unpin`。
    pub(super) fn invalidate_if_stale(&self, msgs: &[Message]) -> bool {
        let mut dirty = false;
        let mut artifact_to_unpin: Option<String> = None;
        let mut cancel_tok: Option<CancellationToken> = None;
        {
            let mut g = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref sc) = g.saved {
                let valid = is_sidecar_bounds_valid(sc.drain_to, sc.summarized_end, msgs.len())
                    && compute_semantic_fingerprint(msgs, sc.summarized_end)
                        == sc.semantic_fingerprint;
                if !valid {
                    dirty = true;
                    tracing::warn!(
                        session_id = self.session_id.as_deref().unwrap_or("-"),
                        ts_ms = super::compaction_now_ms(),
                        lifecycle = "precompute_invalidated",
                        status = "invalidated",
                        kind = "saved_sidecar",
                        summarized_end = sc.summarized_end,
                        drain_to = sc.drain_to,
                        messages = msgs.len(),
                        "compaction precompute result invalidated (edited or rewound)"
                    );
                    emit_lifecycle_event(
                        self.telemetry_sessions_root.as_deref(),
                        self.session_id.as_deref(),
                        "precompute_invalidated",
                        "invalidated",
                        Some("precompute"),
                        Some("saved_sidecar"),
                        None,
                        None,
                        None,
                        None,
                        Some("edited_or_rewound"),
                        None,
                        Some(serde_json::json!({
                            "summarized_end": sc.summarized_end,
                            "drain_to": sc.drain_to,
                            "messages": msgs.len(),
                        })),
                    );
                    artifact_to_unpin = sc.artifact_id.clone();
                    g.saved = None;
                }
            }
            if let Some(ref inf) = g.inflight {
                let valid = is_sidecar_bounds_valid(inf.drain_to, inf.summarized_end, msgs.len())
                    && compute_semantic_fingerprint(msgs, inf.summarized_end)
                        == inf.semantic_fingerprint;
                if !valid {
                    dirty = true;
                    tracing::warn!(
                        session_id = self.session_id.as_deref().unwrap_or("-"),
                        ts_ms = super::compaction_now_ms(),
                        lifecycle = "precompute_invalidated",
                        status = "invalidated",
                        kind = "inflight_task",
                        summarized_end = inf.summarized_end,
                        drain_to = inf.drain_to,
                        messages = msgs.len(),
                        "compaction precompute inflight invalidated (edited or rewound)"
                    );
                    emit_lifecycle_event(
                        self.telemetry_sessions_root.as_deref(),
                        self.session_id.as_deref(),
                        "precompute_invalidated",
                        "invalidated",
                        Some("precompute"),
                        Some("inflight_task"),
                        None,
                        None,
                        None,
                        None,
                        Some("edited_or_rewound"),
                        None,
                        Some(serde_json::json!({
                            "summarized_end": inf.summarized_end,
                            "drain_to": inf.drain_to,
                            "messages": msgs.len(),
                        })),
                    );
                    cancel_tok = Some(inf.cancel.clone());
                    g.generation = g.generation.saturating_add(1);
                    g.inflight = None;
                }
            }
        }
        if let Some(tok) = cancel_tok {
            tok.cancel();
        }
        if dirty {
            purge_sidecar_and_unpin(
                self.precompute_path.as_deref(),
                artifact_to_unpin.as_deref(),
                self.archive.as_deref(),
            );
        }
        dirty
    }
}

/// 预先构造当前会话状态下唯一合法的预压缩起飞目标（常态完整轮次 vs 巨型单轮安全步骤）。
#[derive(Debug, Clone)]
pub(super) struct PlannedPrecomputeTarget {
    pub(super) drain_to: usize,
    pub(super) summarized_end: usize,
    pub(super) giant_split: Option<GiantTurnSplitPlan>,
}

pub(super) fn select_precompute_target(
    msgs: &[Message],
    floor: usize,
    rt: &ContextCompactionRuntimeConfig,
    budget: u32,
) -> Option<PlannedPrecomputeTarget> {
    if !rt.is_precompute() || msgs.len() <= floor {
        return None;
    }
    let (drain_to, giant_split) = resolve_drain_target(msgs, floor, rt, budget, false, None);
    if drain_to > floor && span_has_non_anchor(&msgs[floor..drain_to]) {
        return Some(PlannedPrecomputeTarget {
            drain_to,
            summarized_end: msgs.len(),
            giant_split,
        });
    }
    None
}
