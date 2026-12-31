//! 统一自然对话摘要引擎、质量防线、新鲜会话保底边界与巨型单轮安全步骤切分。
//!
//! 职责边界：
//! - Tier-2 / 后台预压缩共享的四档摘要调度（热全前缀对齐 -> 冷瘦身自然多轮 -> 四阶收缩阶梯 -> 块递归）；
//! - 质量防线（P1-1 核心章节与覆盖率校验 + 至多一次原前缀补催 Nudge、P1-2 退化拦截）；
//! - P2-1 提交时实时子代理与后台任务清单注入；
//! - `fresh_keep_boundary`（双策略通用的新鲜会话保底比例）与 `plan_giant_turn_step_split`（仅 `Precompute` 策略）。

use std::collections::HashSet;
use std::future::Future;
use std::time::{Duration, Instant};

use futures::stream::{self, StreamExt};
use jeikcode_kernel::message::{
    complete_turn_starts, CompactionView, ContextCompactionRuntimeConfig, Message, Role,
};
use jeikcode_kernel::provider::{
    ChatOptions, LlmProvider, PinnedProviderSnapshot, ReasoningEffort, ToolChoice,
};
use jeikcode_kernel::stream::{CompactionSuppressionTier, ProviderError, StreamEvent, TokenUsage};
use jeikcode_kernel::tool::ToolDef;
use tokio_util::sync::CancellationToken;

use super::{
    active_edited_latest_read_indices, build_compact_stub, build_summary_prompt_with_mcp,
    build_tier_rewrites, collect_tool_call_meta, extract_active_mcp_servers, find_prior_anchor,
    has_prior_mcp_context, is_anchor_message, render_transcript, span_has_non_anchor,
    strip_archive_pointer, strip_mcp_summary_section, McpSummaryContext, ANCHOR_SENTINEL,
    COLD_CACHE_IDLE_MS, MAX_SUMMARY_BYTES, MAX_SUMMARY_TOKENS, MCP_DISABLED_NOTICE,
    MCP_SUMMARY_SECTION, MIN_COLLAPSE_SIZE, SUMMARY_FRAMING, SUMMARY_SYSTEM_PROMPT,
    SUMMARY_TEMPLATE,
};
#[cfg(test)]
use super::{build_summary_prompt, pointer_only_summary};

/// 摘要生成输出 Token 底线（避免极大窗口剩得太少截断必填章节）。
pub(super) const MIN_SUMMARY_OUTPUT_TOKENS: u32 = 4_000;
/// 摘要可用的最小有效输入预算底线（低于此值判定为预算无解，拒绝盲发压缩请求）。
pub(super) const MIN_USABLE_SUMMARY_BUDGET_TOKENS: usize = 4_000;
/// 单次摘要任务总预算的兜底默认值（真实值由系统配置 `compaction_summary_timeout_secs` 提供）。
pub(super) const DEFAULT_SUMMARY_TOTAL_TIMEOUT_SECS: u64 = 600;
/// Share of the configured total budget reserved for the first thinking attempt;
/// the remainder is kept for the explicit Off-thinking fallback.
const FIRST_ATTEMPT_BUDGET_SHARE: f64 = 0.75;
/// 触发 Off 兜底所需的最小剩余预算（过小则直接报超时，避免空转）。
const SUMMARY_MIN_RETRY_WINDOW: Duration = Duration::from_secs(5);
/// 收缩阶梯比例（第 3 档由老到新依次收紧至有效原始窗口的 85% / 70% / 50% / 35%）。
const SHRINK_PASS_RATIOS: [f32; 4] = [0.85, 0.70, 0.50, 0.35];
/// 第 4 档（分块递归）触发阈值：超过原始窗口 60% 即直接走分块。
const CHUNK_TRIGGER_RATIO: f32 = 0.60;
/// 每个递归块目标大小：原始窗口的 55%。
const CHUNK_TARGET_RATIO: f32 = 0.55;
/// 分块递归最大并发与最大深度。
const CHUNK_CONCURRENCY: usize = 3;
const CHUNK_MAX_DEPTH: u8 = 3;

/// 巨型单轮步骤切分：尾窗按新鲜保底比例封顶 40%（确保单次至少腾出 60% 空间）。
const GIANT_TURN_TAIL_CAP_RATIO: f32 = 0.40;
/// 巨型单轮硬底线：硬保底最后 2 个完整工具配对步不断裂，其余全由 Token 预算弹性决定。
pub(super) const GIANT_TURN_MIN_STEPS: usize = 2;
/// 巨型单轮尾窗倒装期间，允许局部轮内脱脂穿透阻塞大步骤的最大步数上限。
const GIANT_TURN_MAX_SLIMMED_STEPS: usize = 2;
/// `<active-edited-reads>` 单条活跃文件摘录上限与多文件总字符预算上限。
const ACTIVE_EDITED_READ_EXCERPT_CHARS: usize = 4_000;
const ACTIVE_EDITED_READS_TOTAL_CHARS: usize = 16_000;

/// P1-1 核心必填章节前缀（3 大章节全部必填）。
const REQUIRED_CORE_SECTIONS: [&str; 3] = ["## 1.", "## 2.", "## 3."];
/// P1-2 退化校验门槛：仅当被排水区间达到至少 2_000 tokens 时才判定有效字符 < 200 为退化，
/// 避免微小单元夹具返回简短测试桩时误杀。
pub(super) const DEGENERATE_DRAINED_TOKENS_GATE: usize = 2_000;
const MIN_DEGENERATE_EFFECTIVE_CHARS: usize = 200;

/// P1-1 质量不合格或误调工具时追加的至多一次 Nudge 提示。
const SUMMARY_NUDGE_PROMPT: &str = "Your previous response missed required sections or attempted to call a tool. \
Do NOT call any tools. Output ONLY the anchored summary directly using all sections from \
`## 1. Original User Messages` through `## 3. Notes & User Preferences` in order (write `(none)` for any empty section).";

/// 摘要失败类别（供预压缩/Agent 抑制状态机与回退分支精确判别）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SummarizeFailure {
    Cancelled,
    TimedOut,
    Degenerate,
    ProviderSuppressed {
        tier: CompactionSuppressionTier,
        message: String,
    },
    ProviderTransient {
        message: String,
    },
    /// 网关返回 413 / 请求体字节过大（剥离旧工具输出与媒体后仍失败则升级为 Size 抑制）。
    PayloadTooLarge {
        message: String,
    },
    /// 目标窗口扣除系统提示词、安全余量与最小摘要输出后仍低于可用底线（数学无解，直接拒绝并粘性抑制）。
    WindowBudgetInfeasible {
        raw_ctx: u32,
        base_overhead: usize,
        usable_budget: usize,
    },
    NoProvider,
}

impl SummarizeFailure {
    /// 观测日志用：稳定类别标签 + 可读细节。
    pub(super) fn log_kind(&self) -> (&'static str, String) {
        match self {
            Self::Cancelled => ("cancelled", String::new()),
            Self::TimedOut => ("timed_out", String::new()),
            Self::Degenerate => ("degenerate", String::new()),
            Self::ProviderSuppressed { tier, message } => {
                ("provider_suppressed", format!("{tier:?}: {message}"))
            }
            Self::ProviderTransient { message } => ("provider_transient", message.clone()),
            Self::PayloadTooLarge { message } => ("payload_too_large", message.clone()),
            Self::WindowBudgetInfeasible {
                raw_ctx,
                base_overhead,
                usable_budget,
            } => (
                "window_budget_infeasible",
                format!(
                    "raw_ctx={raw_ctx} base_overhead={base_overhead} usable_budget={usable_budget}"
                ),
            ),
            Self::NoProvider => ("no_provider", String::new()),
        }
    }
}

/// 摘要执行成功产物与度量快照。
#[derive(Debug, Clone)]
pub(super) struct SummarizeSuccess {
    pub(super) anchor_summary: String,
    #[allow(dead_code)]
    pub(super) raw_body: String,
    pub(super) summary_mode: &'static str,
    pub(super) cache_warm: bool,
    pub(super) usage: TokenUsage,
    pub(super) summary_ms: u64,
    pub(super) nudged: bool,
}

/// 巨型单轮安全步骤切分计划（仅 `Precompute` 策略下启用）。
#[derive(Debug, Clone)]
pub(super) struct GiantTurnSplitPlan {
    pub(super) drain_to: usize,
    pub(super) preserved_tail_tokens: usize,
    pub(super) intra_turn_rewrites: Vec<(usize, String)>,
    pub(super) preserved_turn_prompt: String,
    pub(super) preserved_steers: Vec<String>,
    pub(super) preserved_active_reads: Vec<String>,
}

/// 估算一段消息切片的保守 token 总数（含每条消息固定封装开销）。
pub(super) fn span_tokens(msgs: &[Message]) -> usize {
    msgs.iter()
        .map(|m| m.estimate_tokens_for_wire(true) as usize)
        .sum()
}

/// 锚定到 provider 实测 `used_tokens`，仅对最后一条真实 assistant 之后尚未计费的
/// 尾部消息做增量估算；`used_tokens == 0` 时回退到全量 `span_tokens`。
/// 避免在 CJK / 代码 / JSON 上用偏高 ~30% 的启发式值覆盖真实 token 计数。
pub(super) fn calibrated_context_tokens(used_tokens: u32, msgs: &[Message]) -> usize {
    if used_tokens == 0 {
        return span_tokens(msgs);
    }
    let tail_start = msgs
        .iter()
        .rposition(|m| m.role == Role::Assistant && !m.synthetic && !m.is_display_only())
        .map(|idx| idx + 1)
        .unwrap_or(msgs.len());
    (used_tokens as usize).saturating_add(span_tokens(&msgs[tail_start..]))
}

/// 最后一条真实助手消息的完成时间戳。
///
/// 排除 synthetic 与 display-only 诊断消息（限流/报错/超时提示等），只有模型真正完成一轮
/// 响应（正文/工具调用/思考任一部件）才能刷新冷热计时。
pub(super) fn last_assistant_activity_ms(msgs: &[Message]) -> Option<u64> {
    msgs.iter()
        .rev()
        .find(|m| {
            m.role == Role::Assistant && !m.synthetic && !m.is_display_only() && m.created_at_ms > 0
        })
        .map(|m| m.created_at_ms)
}

/// 计算缓存是否处于温热态。
///
/// 判定准则：主对话至少完成过一轮（存在有效真实助手时间戳）且距 `now_ms` 未达 5 分钟冷阈值；
/// 无时间戳的早期测试夹具按 `used_tokens > 0` 默认视为温热以便稳定验证热路径。
pub(super) fn is_cache_warm(msgs: &[Message], used_tokens: u32, now_ms: u64) -> bool {
    match last_assistant_activity_ms(msgs) {
        Some(ts) if now_ms > 0 => now_ms.saturating_sub(ts) < COLD_CACHE_IDLE_MS,
        _ => used_tokens > 0,
    }
}

/// 按前端设定的「新鲜会话保底比例」在完整轮次边界选定压缩换入点 `drain_to`，并受硬上限约束：
///
/// 规则：
/// 1. 至少保底最新完整轮次（含全部中途插话 `is_steer`）；
/// 2. 目标保留量为 `fresh_min_tokens`（不超过 `keep_cap_tokens`）；
/// 3. 往前逐轮累加前先判断 `kept + turn_tokens <= keep_cap_tokens`，绝不把巨型上一轮整轮硬吞进保留区；
/// 4. 永远不越过 `floor`（`sacred_floor`）。
pub(super) fn fresh_keep_boundary(
    msgs: &[Message],
    fresh_min_tokens: usize,
    keep_cap_tokens: usize,
    floor: usize,
) -> usize {
    let starts = complete_turn_starts(msgs);
    let Some(&active) = starts.last() else {
        return floor;
    };
    let mut boundary = active;
    let effective_min = if keep_cap_tokens > 0 {
        fresh_min_tokens.min(keep_cap_tokens)
    } else {
        fresh_min_tokens
    };
    if effective_min == 0 {
        return boundary.max(floor);
    }
    let mut kept = span_tokens(&msgs[boundary..]);
    if kept >= effective_min {
        return boundary.max(floor);
    }
    for &s in starts.iter().rev().skip(1) {
        if s < floor {
            break;
        }
        let turn_tokens = span_tokens(&msgs[s..boundary]);
        if keep_cap_tokens > 0 && kept.saturating_add(turn_tokens) > keep_cap_tokens {
            break;
        }
        kept = kept.saturating_add(turn_tokens);
        boundary = s;
        if kept >= effective_min {
            break;
        }
    }
    boundary.max(floor)
}

/// 枚举 `[range_start, range_end)` 内全部不拆散工具调用配对的安全步骤边界。
///
/// 当边界 `idx` 之前所有已发出的 `Assistant(tool_calls)` 均已收到对应 `Tool` 返回、
/// 且 `msgs[idx]` 本身不是 `Role::Tool`（即新的一步助手思考/响应或中途 `is_steer`），即视为安全切刀。
pub(super) fn safe_step_split_points(
    msgs: &[Message],
    range_start: usize,
    range_end: usize,
) -> Vec<usize> {
    let mut points = Vec::new();
    let end = range_end.min(msgs.len());
    if range_start >= end {
        return points;
    }
    // 先把 range_start 之前的未完成调用清点一遍，再在进入范围后追踪配对闭环。
    let mut pending: HashSet<String> = HashSet::new();
    for (idx, msg) in msgs.iter().enumerate().take(end) {
        if idx >= range_start && pending.is_empty() && msg.role != Role::Tool {
            if matches!(msg.role, Role::Assistant | Role::User) {
                points.push(idx);
            }
        }
        if msg.role == Role::Assistant && !msg.tool_calls.is_empty() {
            for tc in &msg.tool_calls {
                pending.insert(tc.id.clone());
            }
        } else if msg.role == Role::Tool {
            if let Some(id) = msg.tool_call_id.as_deref() {
                pending.remove(id);
            }
        }
    }
    points
}

/// 铁律 7 唯一激活判据（仅 `Precompute` 策略调用）：
/// 若前面无旧轮可压，或压完旧轮后预估残留仍超过 `half_mark`（`min(budget*0.50, watermark*0.65)`），启用巨型单轮步骤切分。
#[allow(dead_code)]
pub(super) fn should_activate_giant_turn_track(
    msgs: &[Message],
    floor: usize,
    active_start: usize,
    rt: &ContextCompactionRuntimeConfig,
    budget: u32,
) -> bool {
    if !rt.is_precompute() || active_start >= msgs.len() {
        return false;
    }
    if active_start <= floor || !span_has_non_anchor(&msgs[floor..active_start]) {
        return true;
    }
    let active_tokens = span_tokens(&msgs[active_start..]);
    let estimated_post_anchor_tokens = 2_500usize;
    active_tokens + estimated_post_anchor_tokens > rt.half_mark(budget) as usize
}

/// 对巨型单轮尝试按「新鲜会话保底比例（封顶 40%）」+「安全尾窗上限」规划步骤级切分：
/// 仅硬保底最后 `GIANT_TURN_MIN_STEPS`（2）个完整配对步不断裂，其余纯按 Token 预算倒装；遇中途或末步肥大工具输出拦截时，
/// 吸收 Grok `FitRung` 先对该步做轮内工程脱脂，能压回预算则保留并继续往前装入近期步骤。
///
/// 当没有任何可安全切分的前置非空步骤或脱脂后尾步仍超尾窗上限时返回 `None`。
#[cfg(test)]
pub(super) fn plan_giant_turn_step_split(
    msgs: &[Message],
    floor: usize,
    active_start: usize,
    rt: &ContextCompactionRuntimeConfig,
    budget: u32,
    archive: Option<&crate::tools::ArtifactStore>,
) -> Option<GiantTurnSplitPlan> {
    if !rt.is_precompute() || active_start >= msgs.len() {
        return None;
    }
    let tail_cap = (rt.fresh_min(budget) as usize)
        .min(((budget as f64) * (GIANT_TURN_TAIL_CAP_RATIO as f64)).floor() as usize);
    let tail_ceiling = rt.giant_turn_tail_ceiling(budget) as usize;
    plan_step_split_in_span(
        msgs,
        floor,
        active_start,
        msgs.len(),
        tail_cap,
        tail_ceiling,
        false,
        archive,
    )
}

/// 统一规划当前会话的有界排水切点 `drain_to` 与（必要时的）巨型轮步骤切分：
/// 1. 优先尝试常规完整轮次边界（受 `tail_ceiling` 硬顶约束，不再整轮吞入巨型上一轮）；
/// 2. 若当前轮需要或无旧轮可压且满足单轮切分条件（含急诊模式当前轮自身超尾窗顶），切分当前轮内部步骤；
/// 3. 若因上一轮超大而在 `boundary` 截断、导致后续保留不足 `fresh_min`，尝试切分上一轮内部末尾步骤填补预算（切不开则保底在 `boundary` 整轮送压，绝不卡死）。
pub(super) fn resolve_drain_target(
    msgs: &[Message],
    floor: usize,
    rt: &ContextCompactionRuntimeConfig,
    budget: u32,
    emergency: bool,
    archive: Option<&crate::tools::ArtifactStore>,
) -> (usize, Option<GiantTurnSplitPlan>) {
    let starts = complete_turn_starts(msgs);
    let Some(&active_start) = starts.last() else {
        return (floor, None);
    };
    let tail_ceiling = rt.giant_turn_tail_ceiling(budget) as usize;
    let fresh_min = if emergency {
        0
    } else {
        rt.fresh_min(budget) as usize
    };
    let boundary = fresh_keep_boundary(msgs, fresh_min, tail_ceiling, floor);
    let tail_cap =
        fresh_min.min(((budget as f64) * (GIANT_TURN_TAIL_CAP_RATIO as f64)).floor() as usize);

    // 轨道 A：当前轮无前置旧轮可压、当前轮单独超半窗红线、或急诊模式下当前轮本身已撑爆尾窗硬顶。
    let active_tokens = span_tokens(&msgs[active_start..]);
    let activate_current = if emergency {
        boundary <= floor
            || !span_has_non_anchor(&msgs[floor..boundary])
            || (tail_ceiling > 0 && active_tokens > tail_ceiling)
    } else {
        active_start <= floor
            || !span_has_non_anchor(&msgs[floor..active_start])
            || active_tokens > fresh_min
    };
    if activate_current {
        let split_budget = if emergency { 0 } else { tail_cap };
        if let Some(gp) = plan_step_split_in_span(
            msgs,
            floor,
            active_start,
            msgs.len(),
            split_budget,
            tail_ceiling,
            emergency,
            archive,
        ) {
            return (gp.drain_to, Some(gp));
        }
    }

    // 轨道 B：上一轮是巨无霸导致 `fresh_keep_boundary` 提前停在 `boundary`，且后续新鲜部分仍小于目标下限。
    if !emergency && boundary > floor {
        let kept_after = span_tokens(&msgs[boundary..]);
        if kept_after < fresh_min {
            if let Some(&prev_start) = starts.iter().rev().find(|&&s| s < boundary && s >= floor) {
                let rem_ceiling = tail_ceiling.saturating_sub(kept_after);
                let rem_budget = fresh_min.min(tail_ceiling).saturating_sub(kept_after);
                if rem_ceiling >= 1_024
                    && rem_budget >= 512
                    && span_tokens(&msgs[prev_start..boundary]) > rem_ceiling
                {
                    if let Some(gp) = plan_step_split_in_span(
                        msgs,
                        floor,
                        prev_start,
                        boundary,
                        rem_budget,
                        rem_ceiling,
                        false,
                        archive,
                    ) {
                        return (gp.drain_to, Some(gp));
                    }
                }
            }
        }
    }

    (boundary, None)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn plan_step_split_in_span(
    msgs: &[Message],
    floor: usize,
    turn_start: usize,
    turn_end: usize,
    tail_budget: usize,
    tail_ceiling: usize,
    force_keep_last_step_on_oversize: bool,
    archive: Option<&crate::tools::ArtifactStore>,
) -> Option<GiantTurnSplitPlan> {
    let end = turn_end.min(msgs.len());
    if turn_start >= end {
        return None;
    }
    // 首轮即是巨型单轮时 `turn_start(1) < floor(2)`，扫描起点须对齐 `floor.max(turn_start + 1)`。
    let scan_start = floor.max(turn_start + 1);
    let raw_points = safe_step_split_points(msgs, scan_start, end);
    let candidates: Vec<usize> = raw_points
        .into_iter()
        .filter(|&sp| {
            sp > floor
                && sp < end
                && (span_tokens(&msgs[floor..sp]) >= 64
                    || (force_keep_last_step_on_oversize && span_has_non_anchor(&msgs[floor..sp])))
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }

    let effective_keep = if tail_ceiling > 0 {
        tail_budget.min(tail_ceiling)
    } else {
        tail_budget
    };

    // 硬底线仅保底最后 `GIANT_TURN_MIN_STEPS`（2）个完整配对步不断裂；若末步自身超 tail_ceiling，先尝试工程脱脂再决策。
    let total_steps = candidates.len();
    let base_pos = total_steps.saturating_sub(GIANT_TURN_MIN_STEPS.min(total_steps));
    let base_split = candidates[base_pos];
    let base_tokens = span_tokens(&msgs[base_split..end]);

    let mut best_pos = base_pos;
    let mut acc_tokens = base_tokens;
    let mut slimmed_steps = 0usize;
    let mut intra_turn_rewrites: Vec<(usize, String)> = Vec::new();
    let slim_fill_gate = effective_keep.saturating_mul(2) / 3;

    if tail_ceiling > 0 && base_tokens > tail_ceiling {
        let sim = build_tier_rewrites(
            msgs,
            base_split,
            end,
            MIN_COLLAPSE_SIZE,
            false,
            false,
            false,
            None,
            archive.is_some(),
            &HashSet::new(),
        );
        let slimmed = base_tokens.saturating_sub(sim.estimated_saved_tokens);
        if !sim.rewrites.is_empty() && (slimmed <= tail_ceiling || force_keep_last_step_on_oversize)
        {
            if archive.is_some() {
                let committed = build_tier_rewrites(
                    msgs,
                    base_split,
                    end,
                    MIN_COLLAPSE_SIZE,
                    false,
                    false,
                    false,
                    archive,
                    true,
                    &HashSet::new(),
                );
                intra_turn_rewrites.extend(committed.rewrites);
            } else {
                intra_turn_rewrites.extend(sim.rewrites);
            }
            acc_tokens = slimmed;
            slimmed_steps = 1;
        } else if !force_keep_last_step_on_oversize {
            return None;
        }
    }

    if acc_tokens <= effective_keep {
        let mut pos = base_pos;
        while pos > 0 {
            let prev_split = candidates[pos - 1];
            let cur_split = candidates[pos];
            let step_tokens = span_tokens(&msgs[prev_split..cur_split]);
            if acc_tokens + step_tokens <= effective_keep {
                acc_tokens += step_tokens;
                pos -= 1;
                best_pos = pos;
                continue;
            }
            // 仅当已装入尾窗尚不足 2/3 预算（遇到单步巨型输出拦路）且脱脂次数未超上限时，
            // 才借鉴 Grok FitRung 对该阻塞步做局部脱脂并继续往前填满近期步骤；已填满 >=2/3 则直接交由摘要压缩。
            if slimmed_steps >= GIANT_TURN_MAX_SLIMMED_STEPS || acc_tokens >= slim_fill_gate {
                break;
            }
            let sim = build_tier_rewrites(
                msgs,
                prev_split,
                cur_split,
                MIN_COLLAPSE_SIZE,
                false,
                false,
                false,
                None,
                archive.is_some(),
                &HashSet::new(),
            );
            let slimmed_tokens = step_tokens.saturating_sub(sim.estimated_saved_tokens);
            if !sim.rewrites.is_empty() && acc_tokens + slimmed_tokens <= effective_keep {
                if archive.is_some() {
                    let committed = build_tier_rewrites(
                        msgs,
                        prev_split,
                        cur_split,
                        MIN_COLLAPSE_SIZE,
                        false,
                        false,
                        false,
                        archive,
                        true,
                        &HashSet::new(),
                    );
                    intra_turn_rewrites.extend(committed.rewrites);
                } else {
                    intra_turn_rewrites.extend(sim.rewrites);
                }
                acc_tokens += slimmed_tokens;
                slimmed_steps += 1;
                pos -= 1;
                best_pos = pos;
            } else {
                break;
            }
        }
    }
    intra_turn_rewrites.sort_by_key(|(idx, _)| *idx);

    let drain_to = candidates[best_pos];
    if drain_to <= floor || drain_to >= msgs.len() {
        return None;
    }

    // 锁定四锚点前三项文字原文（第 4 项为归档 .pin，在 apply_plan/archive_span 落盘），
    // 剥离运行时注入的 `<system-reminder>` 与 `[jeikcode-steer]` 调度八股文，避免锚点冗余膨胀。
    // 若当前轮承接在前代压缩锚点之后且 `turn_start < floor`（`complete_turn_starts` 因旧回复已入摘要而退回首轮），
    // 优先继承前代锚点保存的 `<original-turn-prompt>`（或首个非 steer 新用户提问），避免误把已被 `sacred_floor`
    // 永久保留的首轮提问覆盖成当前轮目标。
    let prior_anchor = find_prior_anchor(&msgs[floor..drain_to]);
    let clean_prompt_text = |m: &Message| -> String {
        if let Some(dt) = m
            .display_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return dt.to_string();
        }
        crate::reminder::strip_compaction_user_boilerplate(&m.text)
    };
    let preserved_turn_prompt = if turn_start < floor {
        if let Some(anchor_body) = prior_anchor {
            extract_anchor_original_turn_prompt(anchor_body)
                .or_else(|| {
                    msgs[floor..drain_to]
                        .iter()
                        .find(|m| m.role == Role::User && !m.synthetic && !m.is_steer)
                        .map(clean_prompt_text)
                        .filter(|t| !t.is_empty())
                })
                .unwrap_or_default()
        } else {
            msgs.get(turn_start)
                .map(clean_prompt_text)
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "(empty turn prompt)".to_string())
        }
    } else {
        msgs.get(turn_start)
            .map(clean_prompt_text)
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "(empty turn prompt)".to_string())
    };

    let steer_start = (turn_start + 1).max(floor).min(drain_to);
    let preserved_steers: Vec<String> = msgs[steer_start..drain_to]
        .iter()
        .filter(|m| m.role == Role::User && m.is_steer)
        .map(clean_prompt_text)
        .filter(|t| !t.is_empty())
        .collect();

    // 采集从 `turn_start` 起被编辑过的活跃文件，在 `[floor..drain_to)` 区间内对应的最新 read 摘录。
    // 按最新优先扣减预算，避免早期改过的旧文件占满额度、挤掉当前正在改的大文件；输出前再恢复时间升序。
    let meta_map = collect_tool_call_meta(msgs);
    let mut active_reads: Vec<usize> =
        active_edited_latest_read_indices(msgs, turn_start, &meta_map)
            .into_iter()
            .filter(|&idx| idx >= floor && idx < drain_to)
            .collect();
    active_reads.sort_unstable_by(|a, b| b.cmp(a));
    let mut selected_active_reads: Vec<(usize, String)> = Vec::new();
    let mut total_excerpt_chars = 0usize;
    for idx in active_reads {
        let remaining_budget = ACTIVE_EDITED_READS_TOTAL_CHARS.saturating_sub(total_excerpt_chars);
        if remaining_budget == 0 {
            break;
        }
        if let Some(m) = msgs.get(idx) {
            let tool_meta = m.tool_call_id.as_deref().and_then(|id| meta_map.get(id));
            let header = match tool_meta.and_then(|tm| tm.path.as_deref()) {
                Some(path) => match tool_meta.and_then(|tm| tm.offset).filter(|&o| o > 0) {
                    Some(offset) => format!("=== File: {path} (offset={offset}) ===\n"),
                    None => format!("=== File: {path} ===\n"),
                },
                None => String::new(),
            };
            let header_chars = header.chars().count();
            let body_budget = ACTIVE_EDITED_READ_EXCERPT_CHARS
                .min(remaining_budget)
                .saturating_sub(header_chars);
            if body_budget < 64 {
                break;
            }
            let body = clip_read_excerpt(&m.text, body_budget);
            if !body.is_empty() {
                let block = format!("{header}{body}");
                total_excerpt_chars += block.chars().count();
                selected_active_reads.push((idx, block));
            }
        }
    }
    selected_active_reads.sort_by_key(|(idx, _)| *idx);
    let preserved_active_reads: Vec<String> = selected_active_reads
        .into_iter()
        .map(|(_, block)| block)
        .collect();

    Some(GiantTurnSplitPlan {
        drain_to,
        preserved_tail_tokens: acc_tokens.saturating_add(span_tokens(&msgs[end..])),
        intra_turn_rewrites,
        preserved_turn_prompt,
        preserved_steers,
        preserved_active_reads,
    })
}

fn extract_anchor_original_turn_prompt(anchor_body: &str) -> Option<String> {
    let start_tag = "<original-turn-prompt>\n";
    let end_tag = "\n</original-turn-prompt>";
    let start = anchor_body.find(start_tag)? + start_tag.len();
    let rest = anchor_body.get(start..)?;
    let end = rest.find(end_tag)?;
    let extracted = rest[..end].trim();
    (!extracted.is_empty()).then(|| extracted.to_string())
}

/// 裁剪单条活跃文件 read 摘录至指定字符上限（UTF-8 边界安全）。
fn clip_read_excerpt(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let count = trimmed.chars().count();
    if count <= max_chars {
        return trimmed.to_string();
    }
    let head: String = trimmed.chars().take(max_chars).collect();
    format!("{head}\n[... {} chars omitted ...]", count - max_chars)
}

/// 将巨型单轮切分锁定的原始提问、中途插话与活跃文件 latest read 组装为前置保护块。
pub(super) fn format_giant_turn_preserved_prefix(plan: &GiantTurnSplitPlan) -> String {
    let mut out = String::new();
    if !plan.preserved_turn_prompt.is_empty() {
        out.push_str("<original-turn-prompt>\n");
        out.push_str(&plan.preserved_turn_prompt);
        out.push_str("\n</original-turn-prompt>\n");
    }
    if !plan.preserved_steers.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("<active-turn-steers>\n");
        for steer in &plan.preserved_steers {
            out.push_str("- ");
            out.push_str(steer);
            out.push('\n');
        }
        out.push_str("</active-turn-steers>\n");
    }
    if !plan.preserved_active_reads.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("<active-edited-reads>\n");
        for (i, r) in plan.preserved_active_reads.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(r);
            out.push('\n');
        }
        out.push_str("</active-edited-reads>\n");
    }
    out
}

/// 剥离末尾悬空的未闭合 `Assistant(tool_calls)` 或开头孤立 `Role::Tool`，保证自然多轮请求契约严格合法。
pub(super) fn truncate_trailing_incomplete_tool_call(msgs: &[Message]) -> Vec<Message> {
    let mut list: Vec<Message> = msgs.to_vec();
    // 1. 剥离头部没有任何匹配 Assistant(tool_calls) 的孤立 Role::Tool。
    let mut known_calls: HashSet<String> = HashSet::new();
    let mut cleaned = Vec::with_capacity(list.len());
    for m in list.drain(..) {
        if m.role == Role::Assistant && !m.tool_calls.is_empty() {
            for tc in &m.tool_calls {
                known_calls.insert(tc.id.clone());
            }
            cleaned.push(m);
        } else if m.role == Role::Tool {
            let valid = m
                .tool_call_id
                .as_deref()
                .is_some_and(|id| known_calls.remove(id));
            if valid {
                cleaned.push(m);
            }
        } else {
            cleaned.push(m);
        }
    }
    // 2. 剥离尾部没有匹配 ToolResult 闭环的悬空 Assistant(tool_calls)。
    while let Some(last) = cleaned.last() {
        if last.role == Role::Assistant && !last.tool_calls.is_empty() {
            let mut stripped = last.clone();
            stripped.tool_calls.clear();
            if stripped.text.trim().is_empty() {
                cleaned.pop();
            } else {
                *cleaned.last_mut().unwrap() = stripped;
                break;
            }
        } else {
            break;
        }
    }
    // 如果尾部有未闭环的较早 Assistant(tool_calls) 也清理其悬空 tool_calls（例如中间丢失了 result）。
    let result_ids: HashSet<String> = cleaned
        .iter()
        .filter(|m| m.role == Role::Tool)
        .filter_map(|m| m.tool_call_id.clone())
        .collect();
    for m in &mut cleaned {
        if m.role == Role::Assistant && !m.tool_calls.is_empty() {
            m.tool_calls.retain(|tc| result_ids.contains(&tc.id));
        }
    }
    // 反向清理没有保留任何 Assistant 调用的孤立 Tool 消息。
    let surviving_calls: HashSet<String> = cleaned
        .iter()
        .filter(|m| m.role == Role::Assistant)
        .flat_map(|m| m.tool_calls.iter().map(|tc| tc.id.clone()))
        .collect();
    cleaned.retain(|m| {
        m.role != Role::Tool
            || m.tool_call_id
                .as_deref()
                .is_some_and(|id| surviving_calls.contains(id))
    });
    cleaned
}

/// 动态计算摘要调用的输出 Token 上限 `max_tokens`。
///
/// 规则：按 `raw_ctx_window - est_input - safety_margin` 裁剪，封顶 `16_000`、底线 `4_000`（超小窗口保半窗）。
/// 若调用方未传入 `raw_ctx_window`（如 `0`），保守回退 `MAX_SUMMARY_TOKENS`（16_000）。
pub(super) fn fit_summary_output_tokens(raw_ctx_window: u32, est_input_tokens: usize) -> u32 {
    if raw_ctx_window == 0 {
        return MAX_SUMMARY_TOKENS;
    }
    let margin = (raw_ctx_window / 20).clamp(1_024, 4_096) as usize;
    let avail = (raw_ctx_window as usize)
        .saturating_sub(est_input_tokens)
        .saturating_sub(margin);
    if avail >= MIN_SUMMARY_OUTPUT_TOKENS as usize {
        (avail as u32).min(MAX_SUMMARY_TOKENS)
    } else {
        (avail as u32).max(1_024).min(raw_ctx_window / 2).max(256)
    }
}

/// 跨模型降窗时同时受「执行模型窗口」与「目标模型窗口」约束的摘要输出上限：
/// 避免 1M 执行模型吐出 16K 摘要塞满 32K/64K 的小目标窗口。
pub(super) fn fit_summary_output_tokens_for_target(
    exec_raw_ctx: u32,
    est_input_tokens: usize,
    target_raw_ctx: u32,
) -> u32 {
    let exec_cap = fit_summary_output_tokens(exec_raw_ctx, est_input_tokens);
    if target_raw_ctx == 0 {
        return exec_cap;
    }
    let target_share =
        (target_raw_ctx / 4).max(MIN_SUMMARY_OUTPUT_TOKENS.min(target_raw_ctx / 2).max(512));
    exec_cap.min(MAX_SUMMARY_TOKENS).min(target_share)
}

/// 目标窗口摘要可行性评估结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WindowBudgetCheck {
    pub(super) usable_summary_budget: usize,
    pub(super) base_overhead: usize,
    pub(super) raw_ctx: u32,
}

/// 检查给定原始窗口扣除系统提示词、工具开销/提示词包装、安全余量与最小摘要输出后，
/// 是否仍有足够空间完成压缩（低于 `MIN_USABLE_SUMMARY_BUDGET_TOKENS` 返回 `Err((base_overhead, usable))`）。
pub(super) fn check_summary_window_budget(
    raw_ctx: u32,
    tools: &[ToolDef],
    prev_anchor: Option<&str>,
    focus: Option<&str>,
    mcp: &McpSummaryContext,
) -> Result<WindowBudgetCheck, (usize, usize)> {
    let sys_est = Message::system(SUMMARY_SYSTEM_PROMPT).estimate_tokens() as usize;
    let wrapper_est = Message::user(build_summary_prompt_with_mcp(prev_anchor, "", focus, mcp))
        .estimate_tokens() as usize;
    let summary_overhead = sys_est.saturating_add(wrapper_est);
    let tool_overhead = estimate_tool_defs_tokens(tools);
    let base_overhead = summary_overhead.saturating_add(tool_overhead);
    if raw_ctx == 0 {
        return Ok(WindowBudgetCheck {
            usable_summary_budget: MAX_SUMMARY_TOKENS as usize * 8,
            base_overhead,
            raw_ctx,
        });
    }
    let margin = (raw_ctx / 20).clamp(1_024, 4_096) as usize;
    let reserve_out = MIN_SUMMARY_OUTPUT_TOKENS as usize;
    // 纯文本分块路径不含工具定义，但主对话回归新窗口时必须容纳 `tool_overhead + summary + margin`；
    // 因此同时约束 `raw_ctx - reserve_out - margin - summary_overhead >= MIN_USABLE_SUMMARY_BUDGET_TOKENS`
    // 且 `base_overhead + reserve_out + margin < raw_ctx`。
    let summary_usable = (raw_ctx as usize)
        .saturating_sub(reserve_out)
        .saturating_sub(margin)
        .saturating_sub(summary_overhead);
    let target_headroom = (raw_ctx as usize)
        .saturating_sub(reserve_out)
        .saturating_sub(margin)
        .saturating_sub(base_overhead);
    if summary_usable < MIN_USABLE_SUMMARY_BUDGET_TOKENS
        || target_headroom < (MIN_USABLE_SUMMARY_BUDGET_TOKENS / 2)
    {
        return Err((
            base_overhead
                .saturating_add(reserve_out)
                .saturating_add(margin),
            summary_usable.min(target_headroom),
        ));
    }
    Ok(WindowBudgetCheck {
        usable_summary_budget: summary_usable,
        base_overhead,
        raw_ctx,
    })
}

/// 生成热/冷共用的结构化自然对话摘要末条指令（热态与冷态共用完全一致的规则与输出格式）。
fn build_natural_aligned_instruction(
    previous_anchor: Option<&str>,
    focus: Option<&str>,
    include_prev_block: bool,
    mcp: &McpSummaryContext,
) -> String {
    if include_prev_block {
        let mut s = build_summary_prompt_with_mcp(previous_anchor, "", focus, mcp);
        if let Some(pos) = s.find("Conversation history to summarize:") {
            s.truncate(pos);
        }
        return s;
    }
    let mut p = String::from(
        "Now produce a comprehensive anchored summary of the conversation so far so a successor assistant can continue seamlessly.\n\n",
    );
    p.push_str(SUMMARY_TEMPLATE);
    if mcp.enabled {
        p.push_str("\n\n");
        p.push_str(MCP_SUMMARY_SECTION);
        if !mcp.active_servers.is_empty() {
            p.push_str(&format!(
                "\n\nCurrently mounted MCP servers: {}.",
                mcp.active_servers.join(", ")
            ));
        }
    } else if mcp.had_prior_context {
        p.push_str("\n\n");
        p.push_str(MCP_DISABLED_NOTICE);
    }
    if let Some(f) = focus.map(str::trim).filter(|f| !f.is_empty()) {
        p.push_str(&format!(
            "\n\nPay special attention to anything related to: {f}."
        ));
    }
    p
}

/// 将区间消息清洗为冷态轻量多轮对话消息（剥离 System / 图片 / 历史思考，清理前次锚点哨兵与孤立工具调用）。
fn sanitize_cold_natural_messages(span: &[Message]) -> (Option<String>, Vec<Message>) {
    let prev_anchor = find_prior_anchor(span).map(strip_archive_pointer);
    let mut out = Vec::with_capacity(span.len());
    for m in span {
        if m.role == Role::System || is_anchor_message(m) {
            continue;
        }
        let mut cloned = m.clone();
        let had_images = !cloned.images.is_empty();
        cloned.images.clear();
        cloned.reasoning = None;
        cloned.reasoning_provider = None;
        cloned.reasoning_blocks.clear();
        if cloned.role == Role::User && !cloned.synthetic {
            let cleaned = crate::reminder::strip_compaction_user_boilerplate(&cloned.text);
            cloned.text = if !cleaned.is_empty() {
                cleaned
            } else if had_images {
                "(user attached image(s))".to_string()
            } else {
                "(empty user message)".to_string()
            };
        } else if cloned.role == Role::Tool && cloned.text.chars().count() > 2_400 {
            // 冷态初版适度控制单条巨量工具正文，保留首尾上下文。
            let head: String = cloned.text.chars().take(1_600).collect();
            let total_chars = cloned.text.chars().count();
            let tail: String = cloned
                .text
                .chars()
                .skip(total_chars.saturating_sub(600))
                .collect();
            cloned.text = format!(
                "{head}\n[... {} chars omitted ...]\n{tail}",
                total_chars.saturating_sub(2_200)
            );
        }
        out.push(cloned);
    }
    (prev_anchor, truncate_trailing_incomplete_tool_call(&out))
}

/// 第 3 档：四阶由老到新收缩消息序列（pass = 0..4 对应比例 `[0.85, 0.70, 0.50, 0.35]`）。
fn shrink_natural_messages_for_pass(
    msgs: &[Message],
    pass_idx: usize,
    target_tokens: usize,
) -> Vec<Message> {
    let mut work = msgs.to_vec();
    // Pass 0 (0.85): 由老到新截断超长 Tool 正文至 600 chars。
    for idx in 0..work.len() {
        let should_trim = work[idx].role == Role::Tool && work[idx].text.chars().count() > 600;
        if should_trim {
            let total = work[idx].text.chars().count();
            let head: String = work[idx].text.chars().take(400).collect();
            let tail: String = work[idx]
                .text
                .chars()
                .skip(total.saturating_sub(180))
                .collect();
            work[idx].text = format!("{head}\n[... truncated ...]\n{tail}");
            if span_tokens(&work) <= target_tokens {
                return truncate_trailing_incomplete_tool_call(&work);
            }
        }
    }
    if pass_idx == 0 {
        return truncate_trailing_incomplete_tool_call(&work);
    }

    // Pass 1 (0.70): 由老到新把 Tool 结果压成极短摘要占位（保留末尾几条较新的工具响应）。
    let keep_recent_tools_from = work.len().saturating_sub(4);
    for idx in 0..work.len() {
        if idx < keep_recent_tools_from && work[idx].role == Role::Tool {
            work[idx].text = build_compact_stub("tool", &work[idx].text, !work[idx].is_error);
            if span_tokens(&work) <= target_tokens {
                return truncate_trailing_incomplete_tool_call(&work);
            }
        }
    }
    if pass_idx == 1 {
        return truncate_trailing_incomplete_tool_call(&work);
    }

    // Pass 2 (0.50): 去除 Tool 结果与 tool_calls 仅保留自然 User / Assistant 文本（极紧凑且全网关零兼容风险）。
    let mut text_only = Vec::with_capacity(work.len());
    for mut m in work {
        if m.role == Role::Tool {
            continue;
        }
        m.tool_calls.clear();
        m.tool_call_id = None;
        if m.text.trim().is_empty() && m.role == Role::Assistant {
            continue;
        }
        text_only.push(m);
    }
    if span_tokens(&text_only) <= target_tokens || pass_idx == 2 {
        return text_only;
    }

    // Pass 3 (0.35): 由老到新裁剪较早消息（保底留最近 2 轮对话防止空窗口）。
    let keep_floor = text_only.len().saturating_sub(4);
    let mut start = 0usize;
    while start < keep_floor && span_tokens(&text_only[start..]) > target_tokens {
        start += 1;
    }
    text_only[start..].to_vec()
}

/// P1-1 质量校验：未误调工具且 3 大必填章节（`## 1.` / `## 2.` / `## 3.`）全部存在。
pub(super) fn passes_p1_quality_check(body: &str, called_tool: bool) -> bool {
    if called_tool {
        return false;
    }
    REQUIRED_CORE_SECTIONS.iter().all(|h| body.contains(h))
}

/// P1-2 退化拦截：仅当排水区间 `>= 2_000` tokens 时，剥离标签/`(none)` 后有效字符 `< 200` 判为退化。
pub(super) fn is_summary_degenerate(body: &str, drained_tokens: usize) -> bool {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return true;
    }
    if drained_tokens < DEGENERATE_DRAINED_TOKENS_GATE {
        return false;
    }
    // 剔除章节标题与 "(none)" 占位符，统计实质信息字符量。
    let effective_chars: usize = trimmed
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("<!--")
                && !line.starts_with("## ")
                && !line.eq_ignore_ascii_case("(none)")
                && !line.eq_ignore_ascii_case("- (none)")
        })
        .map(|line| line.chars().count())
        .sum();
    effective_chars < MIN_DEGENERATE_EFFECTIVE_CHARS
}

/// 截断到字节上限（UTF-8 字符边界安全），并去除可能被模型重复回吐的旧锚点哨兵/Framing。
fn normalize_generated_body(raw: &str, max_body_bytes: usize) -> String {
    let after_sentinel = raw
        .trim()
        .strip_prefix(ANCHOR_SENTINEL)
        .map(str::trim_start)
        .unwrap_or_else(|| raw.trim());
    let clean = after_sentinel
        .strip_prefix(SUMMARY_FRAMING)
        .map(str::trim_start)
        .unwrap_or(after_sentinel)
        .trim();
    let mut end = clean.len().min(max_body_bytes);
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    clean[..end].to_string()
}

/// 单次流式摘要采集结果（含截断与思考信号，供思考跑空兜底重跑判定）。
struct StreamCollectOutcome {
    text: String,
    called_tool: bool,
    truncated: bool,
    saw_reasoning: bool,
    usage: TokenUsage,
}

/// Derive MCP summary eligibility from the mounted toolset at compaction time.
pub(super) fn compaction_has_mcp_tools(tools: &[ToolDef]) -> bool {
    tools
        .iter()
        .any(|tool| matches!(tool.name.as_str(), "mcp_call" | "mcp_search"))
}

/// 估算工具定义数组占用的 token 数。
fn estimate_tool_defs_tokens(tools: &[ToolDef]) -> usize {
    tools
        .iter()
        .map(|td| {
            let params_len = td.parameters.to_string().len();
            ((td.name.len() + td.description.len() + params_len) / 4).max(16) + 12
        })
        .sum()
}

/// 带流取消门、最大字节保护与 `TokenUsage::merge_max` 的单次模型流收集器。
async fn collect_stream_once(
    provider: &dyn LlmProvider,
    pinned: Option<&PinnedProviderSnapshot>,
    messages: &[Message],
    tools: &[ToolDef],
    options: &ChatOptions,
    cancel: Option<&CancellationToken>,
) -> Result<StreamCollectOutcome, SummarizeFailure> {
    let open_fut = async {
        match pinned {
            Some(_) => provider.chat_stream_pinned(messages, tools, options).await,
            None => provider.chat_stream(messages, tools, options).await,
        }
    };
    let mut stream = if let Some(tok) = cancel {
        tokio::select! {
            biased;
            _ = tok.cancelled() => return Err(SummarizeFailure::Cancelled),
            res = open_fut => res.map_err(classify_provider_failure)?,
        }
    } else {
        open_fut.await.map_err(classify_provider_failure)?
    };

    let mut out = String::new();
    let mut called_tool = false;
    let mut truncated = false;
    let mut saw_reasoning = false;
    let mut usage = TokenUsage::default();
    let body_cap =
        MAX_SUMMARY_BYTES.saturating_sub(ANCHOR_SENTINEL.len() + SUMMARY_FRAMING.len() + 2);

    loop {
        let next = if let Some(tok) = cancel {
            tokio::select! {
                biased;
                _ = tok.cancelled() => return Err(SummarizeFailure::Cancelled),
                ev = stream.next() => ev,
            }
        } else {
            stream.next().await
        };
        let Some(ev) = next else { break };
        match ev {
            StreamEvent::TextDelta(chunk) => {
                for ch in chunk.chars() {
                    if out.len() + ch.len_utf8() > body_cap {
                        return Ok(StreamCollectOutcome {
                            text: out,
                            called_tool,
                            truncated: false,
                            saw_reasoning,
                            usage,
                        });
                    }
                    out.push(ch);
                }
            }
            ev if ev.is_thinking() => {
                saw_reasoning = true;
            }
            StreamEvent::ToolCall(_) => {
                called_tool = true;
            }
            StreamEvent::Usage(u) => {
                usage.merge_max(u);
            }
            StreamEvent::Error(err) => {
                return Err(classify_provider_failure(err));
            }
            StreamEvent::Done { truncated: t } => {
                truncated = t;
                break;
            }
            _ => {}
        }
    }
    Ok(StreamCollectOutcome {
        text: out,
        called_tool,
        truncated,
        saw_reasoning,
        usage,
    })
}

/// 采集单次摘要流；首趟若因过度思考超时/被截断/正文为空，自动以显式关闭思考兜底重跑一次。
///
/// 首趟与 Off 兜底共享配置的总预算 deadline；流式阶段分别由 provider TimeoutPolicy 约束。
#[allow(clippy::too_many_arguments)]
async fn collect_with_thinking_fallback(
    provider: &dyn LlmProvider,
    pinned: Option<&PinnedProviderSnapshot>,
    msgs: &[Message],
    tools: &[ToolDef],
    opts: &mut ChatOptions,
    cancel: Option<&CancellationToken>,
    deadline: Instant,
    attempt_label: &str,
    telemetry: (Option<&std::path::Path>, Option<&str>),
) -> Result<(String, bool, TokenUsage), SummarizeFailure> {
    let max_body =
        MAX_SUMMARY_BYTES.saturating_sub(ANCHOR_SENTINEL.len() + SUMMARY_FRAMING.len() + 2);
    let first_effort = opts.reasoning_effort.clone();
    let first_off = matches!(first_effort, Some(ReasoningEffort::Off));
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        tracing::warn!(
            attempt = attempt_label,
            reasoning_effort = ?first_effort,
            reason = "insufficient_remaining_budget",
            "compaction summary attempt skipped: remaining budget exhausted"
        );
        crate::compaction::compaction_precompute::emit_lifecycle_event(
            telemetry.0,
            telemetry.1,
            "summary_attempt",
            "timed_out",
            Some("summary"),
            Some(attempt_label),
            Some(0),
            Some(0),
            None,
            None,
            Some("insufficient_remaining_budget"),
            None,
            Some(serde_json::json!({
                "attempt_label": attempt_label,
                "budget_ms": 0,
                "reasoning_effort": format!("{first_effort:?}"),
            })),
        );
        return Err(SummarizeFailure::TimedOut);
    }
    let first_budget = if first_off {
        remaining
    } else {
        remaining.mul_f64(FIRST_ATTEMPT_BUDGET_SHARE)
    };
    let first_budget_ms = first_budget.as_millis() as u64;
    let first_timeout_secs = if first_budget_ms > 0 {
        Some(first_budget_ms.div_ceil(1_000))
    } else {
        Some(0)
    };
    let first_started = Instant::now();
    let first_result = match tokio::time::timeout(
        first_budget,
        collect_stream_once(provider, pinned, msgs, tools, opts, cancel),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => {
            let elapsed_ms = first_started.elapsed().as_millis() as u64;
            tracing::warn!(
                attempt = attempt_label,
                reasoning_effort = ?first_effort,
                elapsed_ms,
                budget_ms = first_budget_ms,
                outcome = "timed_out",
                "compaction summary attempt timed out"
            );
            crate::compaction::compaction_precompute::emit_lifecycle_event(
                telemetry.0,
                telemetry.1,
                "summary_attempt",
                "timed_out",
                Some("summary"),
                Some(attempt_label),
                Some(elapsed_ms),
                first_timeout_secs,
                None,
                None,
                Some("attempt_timed_out"),
                None,
                Some(serde_json::json!({
                    "attempt_label": attempt_label,
                    "budget_ms": first_budget_ms,
                    "reasoning_effort": format!("{first_effort:?}"),
                })),
            );
            if first_off {
                return Err(SummarizeFailure::TimedOut);
            }
            let retry_remaining = deadline.saturating_duration_since(Instant::now());
            if retry_remaining < SUMMARY_MIN_RETRY_WINDOW {
                let retry_ms = retry_remaining.as_millis() as u64;
                tracing::warn!(
                    attempt = attempt_label,
                    remaining_ms = retry_ms,
                    reason = "insufficient_remaining_budget",
                    "compaction summary off-thinking retry skipped after timeout"
                );
                crate::compaction::compaction_precompute::emit_lifecycle_event(
                    telemetry.0,
                    telemetry.1,
                    "summary_off_thinking_retry",
                    "timed_out",
                    Some("summary"),
                    Some(attempt_label),
                    Some(0),
                    Some(retry_ms.div_ceil(1_000)),
                    None,
                    None,
                    Some("insufficient_remaining_budget"),
                    None,
                    Some(serde_json::json!({
                        "attempt_label": attempt_label,
                        "budget_ms": retry_ms,
                        "reasoning_effort": "Off",
                    })),
                );
                return Err(SummarizeFailure::TimedOut);
            }
            return run_off_thinking_retry(
                provider,
                pinned,
                msgs,
                tools,
                opts,
                cancel,
                max_body,
                TokenUsage::default(),
                deadline,
                attempt_label,
                "timeout_fallback",
                telemetry,
            )
            .await;
        }
    };
    let first = match first_result {
        Ok(first) => first,
        Err(error) => {
            let elapsed_ms = first_started.elapsed().as_millis() as u64;
            let is_cancelled = matches!(error, SummarizeFailure::Cancelled);
            let status = if is_cancelled { "cancelled" } else { "failed" };
            if is_cancelled {
                tracing::info!(
                    attempt = attempt_label,
                    reasoning_effort = ?first_effort,
                    elapsed_ms,
                    outcome = error.log_kind().0,
                    "compaction summary attempt cancelled"
                );
            } else {
                tracing::warn!(
                    attempt = attempt_label,
                    reasoning_effort = ?first_effort,
                    elapsed_ms,
                    outcome = error.log_kind().0,
                    "compaction summary attempt failed"
                );
            }
            crate::compaction::compaction_precompute::emit_lifecycle_event(
                telemetry.0,
                telemetry.1,
                "summary_attempt",
                status,
                Some("summary"),
                Some(attempt_label),
                Some(elapsed_ms),
                first_timeout_secs,
                None,
                None,
                Some(error.log_kind().0),
                None,
                Some(serde_json::json!({
                    "attempt_label": attempt_label,
                    "budget_ms": first_budget_ms,
                    "reasoning_effort": format!("{first_effort:?}"),
                })),
            );
            return Err(error);
        }
    };
    let total_usage = first.usage;
    let first_body = normalize_generated_body(&first.text, max_body);
    let thinking_exhausted =
        !first_off && (first.truncated || (first_body.is_empty() && first.saw_reasoning));
    let elapsed_ms = first_started.elapsed().as_millis() as u64;
    tracing::info!(
        attempt = attempt_label,
        reasoning_effort = ?first_effort,
        elapsed_ms,
        truncated = first.truncated,
        saw_reasoning = first.saw_reasoning,
        called_tool = first.called_tool,
        body_chars = first_body.chars().count(),
        outcome = if thinking_exhausted { "thinking_exhausted" } else { "ok" },
        "compaction summary attempt finished"
    );
    crate::compaction::compaction_precompute::emit_lifecycle_event(
        telemetry.0,
        telemetry.1,
        "summary_attempt",
        if thinking_exhausted { "warning" } else { "ok" },
        Some("summary"),
        Some(attempt_label),
        Some(elapsed_ms),
        first_timeout_secs,
        None,
        None,
        Some(if thinking_exhausted {
            "thinking_exhausted"
        } else {
            "ok"
        }),
        None,
        Some(serde_json::json!({
            "attempt_label": attempt_label,
            "budget_ms": first_budget_ms,
            "reasoning_effort": format!("{first_effort:?}"),
            "truncated": first.truncated,
            "saw_reasoning": first.saw_reasoning,
            "called_tool": first.called_tool,
            "body_chars": first_body.chars().count(),
        })),
    );
    if thinking_exhausted {
        let retry_remaining = deadline.saturating_duration_since(Instant::now());
        if retry_remaining < SUMMARY_MIN_RETRY_WINDOW {
            let retry_ms = retry_remaining.as_millis() as u64;
            tracing::warn!(
                attempt = attempt_label,
                remaining_ms = retry_ms,
                reason = "insufficient_remaining_budget",
                "compaction summary off-thinking retry skipped after thinking exhaustion"
            );
            crate::compaction::compaction_precompute::emit_lifecycle_event(
                telemetry.0,
                telemetry.1,
                "summary_off_thinking_retry",
                "timed_out",
                Some("summary"),
                Some(attempt_label),
                Some(0),
                Some(retry_ms.div_ceil(1_000)),
                None,
                None,
                Some("insufficient_remaining_budget"),
                None,
                Some(serde_json::json!({
                    "attempt_label": attempt_label,
                    "budget_ms": retry_ms,
                    "reasoning_effort": "Off",
                })),
            );
            return Err(SummarizeFailure::TimedOut);
        }
        return run_off_thinking_retry(
            provider,
            pinned,
            msgs,
            tools,
            opts,
            cancel,
            max_body,
            total_usage,
            deadline,
            attempt_label,
            if first.truncated {
                "truncated_fallback"
            } else {
                "empty_reasoning_fallback"
            },
            telemetry,
        )
        .await;
    }
    Ok((first_body, first.called_tool, total_usage))
}

#[allow(clippy::too_many_arguments)]
async fn run_off_thinking_retry(
    provider: &dyn LlmProvider,
    pinned: Option<&PinnedProviderSnapshot>,
    msgs: &[Message],
    tools: &[ToolDef],
    opts: &mut ChatOptions,
    cancel: Option<&CancellationToken>,
    max_body: usize,
    mut total_usage: TokenUsage,
    deadline: Instant,
    attempt_label: &str,
    fallback_reason: &'static str,
    telemetry: (Option<&std::path::Path>, Option<&str>),
) -> Result<(String, bool, TokenUsage), SummarizeFailure> {
    let mut off_opts = opts.clone();
    off_opts.reasoning_effort = Some(ReasoningEffort::Off);
    let remaining = deadline.saturating_duration_since(Instant::now());
    let stage_label = format!("{attempt_label}_off_thinking");
    if remaining.is_zero() {
        tracing::warn!(
            attempt = attempt_label,
            fallback_reason,
            reason = "insufficient_remaining_budget",
            "compaction summary off-thinking retry skipped: remaining budget exhausted"
        );
        crate::compaction::compaction_precompute::emit_lifecycle_event(
            telemetry.0,
            telemetry.1,
            "summary_off_thinking_retry",
            "timed_out",
            Some("summary"),
            Some(&stage_label),
            Some(0),
            Some(0),
            None,
            None,
            Some("insufficient_remaining_budget"),
            None,
            Some(serde_json::json!({
                "attempt_label": attempt_label,
                "fallback_reason": fallback_reason,
                "budget_ms": 0,
                "reasoning_effort": "Off",
            })),
        );
        return Err(SummarizeFailure::TimedOut);
    }
    let budget_ms = remaining.as_millis() as u64;
    let timeout_secs = Some(budget_ms.div_ceil(1_000));
    let started = Instant::now();
    tracing::info!(
        attempt = attempt_label,
        reason = fallback_reason,
        budget_ms,
        "compaction summary retrying with reasoning disabled"
    );
    crate::compaction::compaction_precompute::emit_lifecycle_event(
        telemetry.0,
        telemetry.1,
        "summary_off_thinking_retry",
        "started",
        Some("summary"),
        Some(&stage_label),
        None,
        timeout_secs,
        None,
        None,
        Some(fallback_reason),
        None,
        Some(serde_json::json!({
            "attempt_label": attempt_label,
            "fallback_reason": fallback_reason,
            "budget_ms": budget_ms,
            "reasoning_effort": "Off",
        })),
    );
    let second = match tokio::time::timeout(
        remaining,
        collect_stream_once(provider, pinned, msgs, tools, &off_opts, cancel),
    )
    .await
    {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(error)) => {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let is_cancelled = matches!(error, SummarizeFailure::Cancelled);
            let status = if is_cancelled { "cancelled" } else { "failed" };
            if is_cancelled {
                tracing::info!(
                    attempt = attempt_label,
                    reasoning_effort = "off",
                    elapsed_ms,
                    outcome = error.log_kind().0,
                    "compaction summary off-thinking retry cancelled"
                );
            } else {
                tracing::warn!(
                    attempt = attempt_label,
                    reasoning_effort = "off",
                    elapsed_ms,
                    outcome = error.log_kind().0,
                    "compaction summary off-thinking retry failed"
                );
            }
            crate::compaction::compaction_precompute::emit_lifecycle_event(
                telemetry.0,
                telemetry.1,
                "summary_off_thinking_retry",
                status,
                Some("summary"),
                Some(&stage_label),
                Some(elapsed_ms),
                timeout_secs,
                None,
                None,
                Some(error.log_kind().0),
                None,
                Some(serde_json::json!({
                    "attempt_label": attempt_label,
                    "fallback_reason": fallback_reason,
                    "budget_ms": budget_ms,
                    "reasoning_effort": "Off",
                })),
            );
            return Err(error);
        }
        Err(_) => {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            tracing::warn!(
                attempt = attempt_label,
                reasoning_effort = "off",
                elapsed_ms,
                budget_ms,
                outcome = "timed_out",
                "compaction summary off-thinking retry timed out"
            );
            crate::compaction::compaction_precompute::emit_lifecycle_event(
                telemetry.0,
                telemetry.1,
                "summary_off_thinking_retry",
                "timed_out",
                Some("summary"),
                Some(&stage_label),
                Some(elapsed_ms),
                timeout_secs,
                None,
                None,
                Some("timed_out"),
                None,
                Some(serde_json::json!({
                    "attempt_label": attempt_label,
                    "fallback_reason": fallback_reason,
                    "budget_ms": budget_ms,
                    "reasoning_effort": "Off",
                })),
            );
            return Err(SummarizeFailure::TimedOut);
        }
    };
    total_usage.merge_max(second.usage);
    *opts = off_opts;
    let second_body = normalize_generated_body(&second.text, max_body);
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let degraded = second.truncated || second.called_tool || second_body.is_empty();
    let outcome = if second.truncated {
        "truncated"
    } else if second.called_tool {
        "called_tool"
    } else if second_body.is_empty() {
        "empty"
    } else {
        "ok"
    };
    let status = if degraded { "warning" } else { "ok" };
    tracing::info!(
        attempt = attempt_label,
        reasoning_effort = "off",
        elapsed_ms,
        truncated = second.truncated,
        saw_reasoning = second.saw_reasoning,
        called_tool = second.called_tool,
        body_chars = second_body.chars().count(),
        fallback_reason,
        outcome,
        "compaction summary off-thinking retry finished"
    );
    crate::compaction::compaction_precompute::emit_lifecycle_event(
        telemetry.0,
        telemetry.1,
        "summary_off_thinking_retry",
        status,
        Some("summary"),
        Some(&stage_label),
        Some(elapsed_ms),
        timeout_secs,
        None,
        None,
        Some(outcome),
        None,
        Some(serde_json::json!({
            "attempt_label": attempt_label,
            "fallback_reason": fallback_reason,
            "budget_ms": budget_ms,
            "reasoning_effort": "Off",
            "truncated": second.truncated,
            "saw_reasoning": second.saw_reasoning,
            "called_tool": second.called_tool,
            "body_chars": second_body.chars().count(),
        })),
    );
    Ok((second_body, second.called_tool, total_usage))
}

/// 将 `ProviderError` 归类为 413 载荷过大、抑制分级或瞬态失败。
pub(super) fn classify_provider_failure(err: ProviderError) -> SummarizeFailure {
    if err.is_payload_too_large() {
        SummarizeFailure::PayloadTooLarge {
            message: err.message,
        }
    } else if let Some(tier) = err.classify_compaction_suppression() {
        SummarizeFailure::ProviderSuppressed {
            tier,
            message: err.message,
        }
    } else {
        SummarizeFailure::ProviderTransient {
            message: err.message,
        }
    }
}

/// P2-1：将实时运行中的子代理（<= 10 条）、后台 bash 任务及当前会话 TODO 清单注入最终锚定摘要末尾（严禁跨重放/Sidecar 缓存陈旧清单）。
#[cfg(test)]
pub(super) fn append_runtime_work_sections(
    anchor_summary: &str,
    session_id: Option<&str>,
) -> String {
    append_runtime_work_sections_with_runtime(anchor_summary, session_id, None)
}

/// P2-1：优先使用绑定运行时句柄读取实时后台任务，否则回退按会话 ID 索引查询。
pub(super) fn append_runtime_work_sections_with_runtime(
    anchor_summary: &str,
    session_id: Option<&str>,
    bash_runtime: Option<&crate::tools::bash_runtime::BashRuntimeState>,
) -> String {
    let subagents = session_id
        .map(crate::tools::task::snapshot_active_subagents)
        .unwrap_or_default();
    let bg_tasks = match bash_runtime {
        Some(rt) => rt.active_background_tasks(),
        None => session_id
            .map(crate::tools::bash_runtime::active_background_tasks_for_session)
            .unwrap_or_default(),
    };
    let todo_items = session_id
        .and_then(|sid| crate::tools::read_todo_board(sid).map(|board| board.items))
        .unwrap_or_default();
    if subagents.is_empty() && bg_tasks.is_empty() && todo_items.is_empty() {
        return anchor_summary.to_string();
    }
    let mut out = anchor_summary.to_string();
    if !subagents.is_empty() {
        out.push_str("\n\n<subagents>\n");
        for sa in subagents {
            out.push_str(&format!(
                "- child={} kind={} uptime_secs={} desc={}\n",
                sa.child_session_id.as_deref().unwrap_or("-"),
                sa.kind,
                sa.uptime_secs,
                sa.description
            ));
        }
        out.push_str("</subagents>");
    }
    if !bg_tasks.is_empty() {
        out.push_str("\n\n<background-work>\n");
        for bg in bg_tasks {
            out.push_str(&format!(
                "- task_id={} kind={} pid={} uptime_secs={} hard_limit_secs={} log_path={} command={}\n",
                bg.task_id,
                bg.kind.as_str(),
                bg.pid,
                bg.uptime_secs,
                bg.hard_limit_secs,
                if bg.log_path.is_empty() { "-" } else { &bg.log_path },
                bg.command.chars().take(120).collect::<String>()
            ));
        }
        out.push_str("</background-work>");
    }
    if !todo_items.is_empty() {
        out.push_str("\n\n<active-and-process-todos>\n");
        for item in todo_items {
            out.push_str(&format!("- [{}] {}\n", item.status, item.content));
        }
        out.push_str("</active-and-process-todos>");
    }
    out
}

/// 压缩后代码层去重检测：清理正文中可能回吐的归档恢复引导，并在尾部 `\n\n` 至多追加一次规范归档引导。
pub(super) fn attach_archive_pointer_deduped(out: &mut String, pointer: Option<&str>) {
    let Some(ptr) = pointer.map(str::trim).filter(|p| !p.is_empty()) else {
        return;
    };
    if out.contains(crate::compaction::ARCHIVE_POINTER_PREFIX)
        || out.contains(crate::compaction::ARCHIVE_RECOVERY_GUIDANCE_PREFIX)
    {
        return;
    }
    let has_body_above = !out.ends_with(&format!("{SUMMARY_FRAMING}\n"));
    if !out.ends_with('\n') {
        out.push('\n');
    }
    if has_body_above {
        out.push('\n');
    }
    out.push_str(ptr);
}

/// 为完整锚定摘要补上 `ANCHOR_SENTINEL`、`SUMMARY_FRAMING`（已内置 recall 引导）、巨型单轮锁死前置块与去重后的 `artifact://` 恢复引导尾块。
pub(super) fn assemble_anchored_summary(
    raw_body: &str,
    pointer: Option<&str>,
    giant_prefix: Option<&str>,
) -> String {
    let clean_body = crate::compaction::strip_embedded_archive_guidance(raw_body);
    let mut out = format!("{ANCHOR_SENTINEL}\n{SUMMARY_FRAMING}\n");
    if let Some(gp) = giant_prefix.map(str::trim).filter(|g| !g.is_empty()) {
        out.push_str(gp);
        out.push_str("\n\n");
    }
    out.push_str(&clean_body);
    attach_archive_pointer_deduped(&mut out, pointer);
    let mut max_end = out.len().min(MAX_SUMMARY_BYTES);
    while !out.is_char_boundary(max_end) {
        max_end -= 1;
    }
    out[..max_end].to_string()
}

/// 统一执行主全量摘要（热/冷同构 + 禁止调用工具）、思考跑空重跑、与超窗草稿瘦身/分块递归兜底。
///
/// `target_raw_ctx` 表示摘要结果最终要住进的目标窗口（跨模型降窗时可小于执行模型 `pinned.context_window`）。
#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_unified_summary(
    provider: &dyn LlmProvider,
    pinned: Option<&PinnedProviderSnapshot>,
    view: &CompactionView<'_>,
    span: &[Message],
    focus: Option<&str>,
    giant_prefix: Option<&str>,
    pointer: Option<&str>,
    target_raw_ctx: u32,
    cancel: Option<&CancellationToken>,
    telemetry: (Option<&std::path::Path>, Option<&str>),
) -> Result<SummarizeSuccess, SummarizeFailure> {
    let started = Instant::now();
    let timeout_secs = view
        .runtime_config
        .map(|cfg| cfg.compaction_summary_timeout_secs)
        .unwrap_or(DEFAULT_SUMMARY_TOTAL_TIMEOUT_SECS)
        .clamp(60, 1800);
    let deadline = started + Duration::from_secs(timeout_secs);
    let drained_tokens = span_tokens(span);
    let raw_ctx = pinned
        .map(|p| p.context_window)
        .filter(|&w| w > 0)
        .unwrap_or(view.raw_ctx_window);
    let effective_target_ctx = if target_raw_ctx > 0 {
        target_raw_ctx
    } else {
        raw_ctx
    };
    let (prev_anchor_precheck, sanitized_span) = sanitize_cold_natural_messages(span);
    let full_base_raw = view.wire_messages.unwrap_or(view.messages);
    let mcp_ctx = McpSummaryContext {
        enabled: compaction_has_mcp_tools(view.tools),
        had_prior_context: has_prior_mcp_context(
            prev_anchor_precheck.as_deref(),
            if full_base_raw.is_empty() {
                span
            } else {
                full_base_raw
            },
        ),
        active_servers: extract_active_mcp_servers(view.messages),
    };
    if raw_ctx > 0 {
        if let Err((base_overhead, usable_budget)) = check_summary_window_budget(
            raw_ctx,
            view.tools,
            prev_anchor_precheck.as_deref(),
            focus,
            &mcp_ctx,
        ) {
            tracing::warn!(
                session_id = telemetry.1.unwrap_or("-"),
                lifecycle = "window_budget_infeasible",
                status = "skipped",
                stage = "budget_gate",
                raw_ctx,
                target_raw_ctx = effective_target_ctx,
                base_overhead,
                usable_budget,
                "summary budget gate rejected undersized executor window"
            );
            crate::compaction::compaction_precompute::emit_lifecycle_event(
                telemetry.0,
                telemetry.1,
                "window_budget_infeasible",
                "skipped",
                Some("summary"),
                Some("budget_gate"),
                None,
                None,
                Some(u64::from(view.used_tokens)),
                Some(u64::from(raw_ctx)),
                Some("window_budget_infeasible"),
                Some(format!(
                    "raw_ctx={raw_ctx} base_overhead={base_overhead} usable_budget={usable_budget}"
                )),
                Some(serde_json::json!({
                    "raw_ctx": raw_ctx,
                    "target_raw_ctx": effective_target_ctx,
                    "base_overhead": base_overhead,
                    "usable_budget": usable_budget,
                })),
            );
            return Err(SummarizeFailure::WindowBudgetInfeasible {
                raw_ctx,
                base_overhead,
                usable_budget,
            });
        }
    }
    let cache_warm = is_cache_warm(view.messages, view.used_tokens, view.now_ms);
    let base_chat_opts = pinned
        .and_then(|p| p.chat_options.clone())
        .or_else(|| view.chat_options.cloned())
        .or_else(|| provider.effective_chat_options())
        .unwrap_or_default();

    // 执行单次摘要尝试，携带至多一次 Nudge 补催、思考跑空关思考兜底、与 P1-1/P1-2 校验。
    let run_once_with_nudge = |msgs: Vec<Message>, tools: Vec<ToolDef>, opts: ChatOptions| {
        run_summary_with_optional_nudge(
            provider,
            pinned,
            msgs,
            tools,
            opts,
            cancel,
            drained_tokens,
            deadline,
            telemetry,
        )
    };

    let mut force_tool_free = false;
    // 第 1 档（热/冷统一全量路径）：对齐 OpenCode，保留历史、图片与工具定义并保持 `ToolChoice::Auto`
    // （Responses/Chat/Anthropic 省略 tool_choice、Gemini 发送 AUTO，与主对话前缀一致），
    // 依靠系统/模板提示词禁止调用工具 + `called_tool` 检测与至多一次 Nudge 兜底，避免网关拒收 `"none"`。
    // 估算上叠加实测基线（防低估），一旦已经超过物理窗口上限（如 272k/262k），直接跳过本档进草稿瘦身/分块急救。
    if !full_base_raw.is_empty() {
        let aligned_prompt = build_natural_aligned_instruction(None, focus, false, &mcp_ctx);
        let prompt_tokens = Message::user(&aligned_prompt).estimate_tokens() as usize;
        let tool_tokens = estimate_tool_defs_tokens(view.tools);
        let local_est = span_tokens(full_base_raw).saturating_add(tool_tokens);
        let est_in = local_est
            .max(view.used_tokens as usize)
            .saturating_add(prompt_tokens);
        let fits_raw =
            raw_ctx == 0 || est_in + (MIN_SUMMARY_OUTPUT_TOKENS as usize) <= raw_ctx as usize;
        if fits_raw {
            // 绝不改写 Tier 1 热前缀中的旧 anchor；状态变更通过尾部提示词通知并在输出侧兜底裁剪。
            let mut full_msgs = truncate_trailing_incomplete_tool_call(full_base_raw);
            full_msgs.push(Message::user(aligned_prompt));
            let full_opts = ChatOptions {
                reasoning_effort: base_chat_opts.reasoning_effort.clone(),
                max_tokens: Some(fit_summary_output_tokens_for_target(
                    raw_ctx,
                    est_in,
                    effective_target_ctx,
                )),
                temperature: base_chat_opts.temperature,
                tool_choice: ToolChoice::Auto,
                rate_limit_retry_owner: base_chat_opts.rate_limit_retry_owner,
                disable_cache_write: !cache_warm,
            };
            match run_once_with_nudge(full_msgs, view.tools.to_vec(), full_opts).await {
                Ok((body, usage, nudged)) => {
                    let body = if mcp_ctx.enabled {
                        body
                    } else {
                        strip_mcp_summary_section(&body)
                    };
                    let summary = assemble_anchored_summary(&body, pointer, giant_prefix);
                    return Ok(SummarizeSuccess {
                        anchor_summary: summary,
                        raw_body: body,
                        summary_mode: if cache_warm {
                            "warm_full_prefix"
                        } else {
                            "cold_full_prefix"
                        },
                        cache_warm,
                        usage,
                        summary_ms: started.elapsed().as_millis() as u64,
                        nudged,
                    });
                }
                Err(SummarizeFailure::PayloadTooLarge { .. }) => {
                    tracing::warn!(
                        session_id = telemetry.1.unwrap_or("-"),
                        lifecycle = "payload_too_large_retry",
                        status = "warning",
                        stage = "full_prefix_stripped",
                        used_tokens = view.used_tokens,
                        raw_ctx,
                        "compaction summary full prefix hit 413; retrying stripped transcript"
                    );
                    crate::compaction::compaction_precompute::emit_lifecycle_event(
                        telemetry.0,
                        telemetry.1,
                        "payload_too_large_retry",
                        "warning",
                        Some("summary"),
                        Some("full_prefix_stripped"),
                        None,
                        None,
                        Some(u64::from(view.used_tokens)),
                        Some(u64::from(raw_ctx)),
                        Some("payload_too_large"),
                        None,
                        None,
                    );
                    // 413 字节过大：使用已清洗的自然消息（去 system/anchor/图片）转纯文本转录重试一次。
                    let stripped = shrink_natural_messages_for_pass(
                        &sanitized_span,
                        2,
                        (raw_ctx as usize).max(8_000),
                    );
                    let transcript = render_transcript(&stripped);
                    let wrapper_est = Message::system(SUMMARY_SYSTEM_PROMPT).estimate_tokens()
                        as usize
                        + Message::user(build_summary_prompt_with_mcp(
                            prev_anchor_precheck.as_deref(),
                            "",
                            focus,
                            &mcp_ctx,
                        ))
                        .estimate_tokens() as usize;
                    let clipped = if raw_ctx > 0 {
                        let margin = (raw_ctx / 20).clamp(1_024, 4_096) as usize;
                        let avail = (raw_ctx as usize)
                            .saturating_sub(MIN_SUMMARY_OUTPUT_TOKENS as usize)
                            .saturating_sub(margin)
                            .saturating_sub(wrapper_est);
                        clip_transcript_to_token_budget(&transcript, avail)
                    } else {
                        transcript
                    };
                    let user_msg = Message::user(build_summary_prompt_with_mcp(
                        prev_anchor_precheck.as_deref(),
                        &clipped,
                        focus,
                        &mcp_ctx,
                    ));
                    let est = Message::system(SUMMARY_SYSTEM_PROMPT).estimate_tokens() as usize
                        + user_msg.estimate_tokens() as usize;
                    let retry_opts = ChatOptions {
                        reasoning_effort: Some(ReasoningEffort::Off),
                        max_tokens: Some(fit_summary_output_tokens_for_target(
                            raw_ctx,
                            est,
                            effective_target_ctx,
                        )),
                        temperature: None,
                        tool_choice: ToolChoice::Auto,
                        rate_limit_retry_owner: base_chat_opts.rate_limit_retry_owner,
                        disable_cache_write: true,
                    };
                    match run_once_with_nudge(
                        vec![Message::system(SUMMARY_SYSTEM_PROMPT), user_msg],
                        Vec::new(),
                        retry_opts,
                    )
                    .await
                    {
                        Ok((body, usage, nudged)) => {
                            let body = if mcp_ctx.enabled {
                                body
                            } else {
                                strip_mcp_summary_section(&body)
                            };
                            let summary = assemble_anchored_summary(&body, pointer, giant_prefix);
                            return Ok(SummarizeSuccess {
                                anchor_summary: summary,
                                raw_body: body,
                                summary_mode: "payload_stripped_retry",
                                cache_warm: false,
                                usage,
                                summary_ms: started.elapsed().as_millis() as u64,
                                nudged,
                            });
                        }
                        Err(
                            SummarizeFailure::PayloadTooLarge { .. }
                            | SummarizeFailure::ProviderSuppressed {
                                tier: CompactionSuppressionTier::Size,
                                ..
                            },
                        ) => {
                            tracing::warn!(
                                session_id = telemetry.1.unwrap_or("-"),
                                lifecycle = "summary_shrink_fallback",
                                status = "warning",
                                stage = "payload_stripped_to_shrink_ladder",
                                "compaction stripped 413 retry still oversized; falling back to shrink ladder"
                            );
                            crate::compaction::compaction_precompute::emit_lifecycle_event(
                                telemetry.0,
                                telemetry.1,
                                "summary_shrink_fallback",
                                "warning",
                                Some("summary"),
                                Some("payload_stripped_to_shrink_ladder"),
                                None,
                                None,
                                None,
                                None,
                                Some("payload_or_size_after_strip"),
                                None,
                                None,
                            );
                        }
                        Err(e) => return Err(e),
                    }
                }
                Err(SummarizeFailure::ProviderSuppressed {
                    tier:
                        ref tier @ (CompactionSuppressionTier::Size | CompactionSuppressionTier::Schema),
                    ..
                }) => {
                    if matches!(tier, CompactionSuppressionTier::Schema) {
                        force_tool_free = true;
                    }
                    tracing::warn!(
                        session_id = telemetry.1.unwrap_or("-"),
                        lifecycle = "summary_shrink_fallback",
                        status = "warning",
                        stage = "full_prefix_to_shrink_ladder",
                        "compaction full prefix rejected (size/schema); falling back to shrink ladder"
                    );
                    crate::compaction::compaction_precompute::emit_lifecycle_event(
                        telemetry.0,
                        telemetry.1,
                        "summary_shrink_fallback",
                        "warning",
                        Some("summary"),
                        Some("full_prefix_to_shrink_ladder"),
                        None,
                        None,
                        None,
                        None,
                        Some("size_or_schema_suppressed"),
                        None,
                        None,
                    );
                    // 全量自身超出上限或网关协议拒收时，自动降级到草稿瘦身阶梯与分块递归重算。
                }
                Err(SummarizeFailure::Degenerate) if !view.tools.is_empty() => {
                    force_tool_free = true;
                    tracing::warn!(
                        session_id = telemetry.1.unwrap_or("-"),
                        lifecycle = "summary_shrink_fallback",
                        status = "warning",
                        stage = "full_prefix_to_shrink_ladder",
                        reason = "degenerate_with_tools",
                        "compaction full prefix remained degenerate with tools enabled; falling back to shrink ladder"
                    );
                    crate::compaction::compaction_precompute::emit_lifecycle_event(
                        telemetry.0,
                        telemetry.1,
                        "summary_shrink_fallback",
                        "warning",
                        Some("summary"),
                        Some("full_prefix_to_shrink_ladder"),
                        None,
                        None,
                        None,
                        None,
                        Some("degenerate_with_tools"),
                        None,
                        None,
                    );
                }
                Err(e) => return Err(e),
            }
        }
    }

    // 第 2/3 档（仅在全量装不下窗口或被上游超窗/格式拒收时出场）：草稿清洗与四阶收缩阶梯 [0.85, 0.70, 0.50, 0.35]。
    let (prev_anchor, natural_span) = (prev_anchor_precheck, sanitized_span);
    let cold_prompt = build_natural_aligned_instruction(
        prev_anchor.as_deref(),
        focus,
        prev_anchor.is_some(),
        &mcp_ctx,
    );
    let tool_tokens = estimate_tool_defs_tokens(view.tools);
    let natural_has_tools = natural_span
        .iter()
        .any(|m| m.role == Role::Tool || !m.tool_calls.is_empty());
    let est_cold_in = Message::system(SUMMARY_SYSTEM_PROMPT).estimate_tokens() as usize
        + span_tokens(&natural_span)
        + Message::user(&cold_prompt).estimate_tokens() as usize
        + if natural_has_tools && !view.tools.is_empty() {
            tool_tokens
        } else {
            0
        };

    // 若清洗后的局部 span 已经大于 60% 物理窗口，优先直接走第 4 档分块递归；
    // 否则按 [0.85, 0.70, 0.50, 0.35] 逐步收缩摘要草稿。
    let skip_to_chunk =
        raw_ctx > 0 && est_cold_in > ((raw_ctx as f64) * (CHUNK_TRIGGER_RATIO as f64)) as usize;
    let base_ctx = if raw_ctx > 0 {
        raw_ctx as usize
    } else {
        128_000
    };
    if !skip_to_chunk {
        for (pass_idx, &ratio) in SHRINK_PASS_RATIOS.iter().enumerate() {
            let target = ((base_ctx as f32) * ratio) as usize;
            let shrunk = shrink_natural_messages_for_pass(&natural_span, pass_idx, target);
            let has_tool_blocks = shrunk
                .iter()
                .any(|m| m.role == Role::Tool || !m.tool_calls.is_empty());
            let pass_tools = if !force_tool_free && has_tool_blocks && !view.tools.is_empty() {
                view.tools.to_vec()
            } else {
                Vec::new()
            };
            let pass_tool_tokens = if pass_tools.is_empty() {
                0
            } else {
                tool_tokens
            };

            let (msgs, est_in) = if has_tool_blocks && pass_tools.is_empty() {
                // 没有工具定义（或未传工具）时，把带工具块的草稿转为纯文本转录视图，绝不发送裸 tool_use/tool_result。
                let transcript = render_transcript(&shrunk);
                let user_msg = Message::user(build_summary_prompt_with_mcp(
                    prev_anchor.as_deref(),
                    &transcript,
                    focus,
                    &mcp_ctx,
                ));
                let est = Message::system(SUMMARY_SYSTEM_PROMPT).estimate_tokens() as usize
                    + user_msg.estimate_tokens() as usize;
                (vec![Message::system(SUMMARY_SYSTEM_PROMPT), user_msg], est)
            } else {
                let mut m = Vec::with_capacity(shrunk.len() + 2);
                m.push(Message::system(SUMMARY_SYSTEM_PROMPT));
                m.extend(shrunk);
                m.push(Message::user(&cold_prompt));
                let est = m
                    .iter()
                    .map(|x| x.estimate_tokens() as usize)
                    .sum::<usize>()
                    + pass_tool_tokens;
                (m, est)
            };

            if raw_ctx > 0 && est_in + (MIN_SUMMARY_OUTPUT_TOKENS as usize) > raw_ctx as usize {
                continue;
            }
            let opts = ChatOptions {
                reasoning_effort: Some(ReasoningEffort::Off),
                max_tokens: Some(fit_summary_output_tokens_for_target(
                    raw_ctx,
                    est_in,
                    effective_target_ctx,
                )),
                temperature: None,
                tool_choice: ToolChoice::Auto,
                rate_limit_retry_owner: base_chat_opts.rate_limit_retry_owner,
                disable_cache_write: true,
            };
            let sent_tools = !pass_tools.is_empty();
            match run_once_with_nudge(msgs, pass_tools, opts).await {
                Ok((body, usage, nudged)) => {
                    let body = if mcp_ctx.enabled {
                        body
                    } else {
                        strip_mcp_summary_section(&body)
                    };
                    let summary = assemble_anchored_summary(&body, pointer, giant_prefix);
                    return Ok(SummarizeSuccess {
                        anchor_summary: summary,
                        raw_body: body,
                        summary_mode: "shrink_ladder",
                        cache_warm,
                        usage,
                        summary_ms: started.elapsed().as_millis() as u64,
                        nudged,
                    });
                }
                Err(SummarizeFailure::ProviderSuppressed {
                    tier: CompactionSuppressionTier::Size,
                    ..
                }) => {
                    tracing::warn!(
                        session_id = telemetry.1.unwrap_or("-"),
                        lifecycle = "summary_shrink_step",
                        status = "warning",
                        pass_idx,
                        ratio,
                        reason = "size_suppressed",
                        "compaction shrink ladder step oversized; trying tighter ratio"
                    );
                    crate::compaction::compaction_precompute::emit_lifecycle_event(
                        telemetry.0,
                        telemetry.1,
                        "summary_shrink_step",
                        "warning",
                        Some("summary"),
                        Some("shrink_ladder"),
                        None,
                        None,
                        None,
                        None,
                        Some("size_suppressed"),
                        None,
                        Some(serde_json::json!({ "pass_idx": pass_idx, "ratio": ratio })),
                    );
                    continue;
                }
                Err(SummarizeFailure::ProviderSuppressed {
                    tier: CompactionSuppressionTier::Schema,
                    ..
                }) if sent_tools => {
                    force_tool_free = true;
                    tracing::warn!(
                        session_id = telemetry.1.unwrap_or("-"),
                        lifecycle = "summary_shrink_step",
                        status = "warning",
                        pass_idx,
                        ratio,
                        reason = "schema_suppressed",
                        "compaction shrink ladder step schema-rejected; retrying without tools/tighter"
                    );
                    crate::compaction::compaction_precompute::emit_lifecycle_event(
                        telemetry.0,
                        telemetry.1,
                        "summary_shrink_step",
                        "warning",
                        Some("summary"),
                        Some("shrink_ladder"),
                        None,
                        None,
                        None,
                        None,
                        Some("schema_suppressed"),
                        None,
                        Some(serde_json::json!({ "pass_idx": pass_idx, "ratio": ratio })),
                    );
                    continue;
                }
                Err(SummarizeFailure::PayloadTooLarge { .. }) => {
                    tracing::warn!(
                        session_id = telemetry.1.unwrap_or("-"),
                        lifecycle = "payload_too_large_retry",
                        status = "warning",
                        stage = "shrink_ladder_to_chunk",
                        pass_idx,
                        ratio,
                        used_tokens = view.used_tokens,
                        raw_ctx,
                        "compaction shrink ladder hit 413; escalating to chunk recursion"
                    );
                    crate::compaction::compaction_precompute::emit_lifecycle_event(
                        telemetry.0,
                        telemetry.1,
                        "payload_too_large_retry",
                        "warning",
                        Some("summary"),
                        Some("shrink_ladder_to_chunk"),
                        None,
                        None,
                        Some(u64::from(view.used_tokens)),
                        Some(u64::from(raw_ctx)),
                        Some("payload_too_large"),
                        Some(format!("pass_idx={pass_idx} ratio={ratio}")),
                        None,
                    );
                    break;
                }
                Err(SummarizeFailure::Degenerate) if sent_tools => {
                    force_tool_free = true;
                    tracing::warn!(
                        session_id = telemetry.1.unwrap_or("-"),
                        lifecycle = "summary_shrink_step",
                        status = "warning",
                        pass_idx,
                        ratio,
                        reason = "degenerate_with_tools",
                        "compaction shrink ladder step remained degenerate with tools enabled; retrying tighter/tool-free"
                    );
                    crate::compaction::compaction_precompute::emit_lifecycle_event(
                        telemetry.0,
                        telemetry.1,
                        "summary_shrink_step",
                        "warning",
                        Some("summary"),
                        Some("shrink_ladder"),
                        None,
                        None,
                        None,
                        None,
                        Some("degenerate_with_tools"),
                        None,
                        Some(serde_json::json!({ "pass_idx": pass_idx, "ratio": ratio })),
                    );
                    continue;
                }
                // 若 `pass_tools` 已为空且图片/思考均已剥离，继续缩小草稿无法消除 400 Schema 拒收，立即返回避免无效重试。
                Err(e) => return Err(e),
            }
        }
    }

    // 第 4 档（P2-3）：分块递归摘要（目标块长 0.55 * raw_ctx，并发 3，深度 <= 3）。
    let chunk_target = ((base_ctx as f64) * (CHUNK_TARGET_RATIO as f64)).max(8_000.0) as usize;
    chunk_recursive_summarize(
        provider,
        pinned,
        &natural_span,
        prev_anchor.as_deref(),
        focus,
        giant_prefix,
        pointer,
        raw_ctx,
        effective_target_ctx,
        chunk_target,
        cache_warm,
        base_chat_opts,
        drained_tokens,
        cancel,
        0,
        started,
        deadline,
        telemetry,
        &mcp_ctx,
    )
    .await
}

/// 执行单次摘要并在思考跑空（`collect_with_thinking_fallback`）及 P1-1 / P1-2 / 误调工具时至多补催（Nudge）一次。
#[allow(clippy::too_many_arguments)]
async fn run_summary_with_optional_nudge(
    provider: &dyn LlmProvider,
    pinned: Option<&PinnedProviderSnapshot>,
    msgs: Vec<Message>,
    tools: Vec<ToolDef>,
    mut opts: ChatOptions,
    cancel: Option<&CancellationToken>,
    drained_tokens: usize,
    deadline: Instant,
    telemetry: (Option<&std::path::Path>, Option<&str>),
) -> Result<(String, TokenUsage, bool), SummarizeFailure> {
    let (first_body, called_tool, mut total_usage) = collect_with_thinking_fallback(
        provider,
        pinned,
        &msgs,
        &tools,
        &mut opts,
        cancel,
        deadline,
        "attempt_1",
        telemetry,
    )
    .await?;
    let need_nudge = (called_tool && first_body.is_empty())
        || (drained_tokens >= DEGENERATE_DRAINED_TOKENS_GATE
            && (!passes_p1_quality_check(&first_body, called_tool)
                || is_summary_degenerate(&first_body, drained_tokens)));

    if need_nudge {
        let nudge_reason = if called_tool && first_body.is_empty() {
            "called_tool_empty"
        } else {
            "quality_or_degenerate"
        };
        tracing::warn!(
            session_id = telemetry.1.unwrap_or("-"),
            lifecycle = "summary_nudge",
            status = "warning",
            reason = nudge_reason,
            "compaction summary failed quality check; issuing nudge retry"
        );
        crate::compaction::compaction_precompute::emit_lifecycle_event(
            telemetry.0,
            telemetry.1,
            "summary_nudge",
            "warning",
            Some("summary"),
            Some("nudge"),
            None,
            None,
            None,
            None,
            Some(nudge_reason),
            None,
            None,
        );
        let mut retry_msgs = msgs;
        let assist_text = if first_body.is_empty() {
            "(no summary produced)".to_string()
        } else {
            first_body
        };
        retry_msgs.push(Message::assistant(assist_text, Vec::new()));
        retry_msgs.push(Message::user(SUMMARY_NUDGE_PROMPT));
        let (second_body, second_called_tool, second_usage) = collect_with_thinking_fallback(
            provider,
            pinned,
            &retry_msgs,
            &tools,
            &mut opts,
            cancel,
            deadline,
            "nudge_retry",
            telemetry,
        )
        .await?;
        total_usage.merge_max(second_usage);
        if (second_called_tool && second_body.is_empty())
            || is_summary_degenerate(&second_body, drained_tokens)
            || (drained_tokens >= DEGENERATE_DRAINED_TOKENS_GATE
                && !passes_p1_quality_check(&second_body, second_called_tool))
        {
            tracing::warn!(
                session_id = telemetry.1.unwrap_or("-"),
                lifecycle = "summary_degenerate",
                status = "failed",
                stage = "nudge",
                reason = "degenerate_after_nudge",
                "compaction summary remained degenerate after nudge"
            );
            crate::compaction::compaction_precompute::emit_lifecycle_event(
                telemetry.0,
                telemetry.1,
                "summary_degenerate",
                "failed",
                Some("summary"),
                Some("nudge"),
                None,
                None,
                None,
                None,
                Some("degenerate_after_nudge"),
                None,
                None,
            );
            return Err(SummarizeFailure::Degenerate);
        }
        return Ok((second_body, total_usage, true));
    }

    if is_summary_degenerate(&first_body, drained_tokens)
        || (drained_tokens >= DEGENERATE_DRAINED_TOKENS_GATE
            && !passes_p1_quality_check(&first_body, called_tool))
    {
        tracing::warn!(
            session_id = telemetry.1.unwrap_or("-"),
            lifecycle = "summary_degenerate",
            status = "failed",
            stage = "attempt_1",
            reason = "degenerate",
            "compaction summary degenerate"
        );
        crate::compaction::compaction_precompute::emit_lifecycle_event(
            telemetry.0,
            telemetry.1,
            "summary_degenerate",
            "failed",
            Some("summary"),
            Some("attempt_1"),
            None,
            None,
            None,
            None,
            Some("degenerate"),
            None,
            None,
        );
        return Err(SummarizeFailure::Degenerate);
    }
    Ok((first_body, total_usage, false))
}

/// 第 4 档 P2-3 分块递归合流（并发 <= 3，深度 <= 3）。
#[allow(clippy::too_many_arguments)]
fn chunk_recursive_summarize<'a>(
    provider: &'a dyn LlmProvider,
    pinned: Option<&'a PinnedProviderSnapshot>,
    natural_span: &'a [Message],
    prev_anchor: Option<&'a str>,
    focus: Option<&'a str>,
    giant_prefix: Option<&'a str>,
    pointer: Option<&'a str>,
    raw_ctx: u32,
    target_raw_ctx: u32,
    chunk_target: usize,
    cache_warm: bool,
    base_chat_opts: ChatOptions,
    drained_tokens: usize,
    cancel: Option<&'a CancellationToken>,
    depth: u8,
    started: Instant,
    deadline: Instant,
    telemetry: (Option<&'a std::path::Path>, Option<&'a str>),
    mcp: &'a McpSummaryContext,
) -> std::pin::Pin<Box<dyn Future<Output = Result<SummarizeSuccess, SummarizeFailure>> + Send + 'a>>
{
    Box::pin(async move {
        if natural_span.is_empty() {
            return Err(SummarizeFailure::Degenerate);
        }
        // 按有效窗口与提示词开销进一步收紧单块上限，防止任意单块越过 raw_ctx 触发整批失败。
        let sys_est = Message::system(SUMMARY_SYSTEM_PROMPT).estimate_tokens() as usize;
        let base_prompt_overhead = sys_est.saturating_add(
            Message::user(build_summary_prompt_with_mcp(prev_anchor, "", focus, mcp))
                .estimate_tokens() as usize,
        );
        let safe_chunk_budget = if raw_ctx > 0 {
            let margin = (raw_ctx / 20).clamp(1_024, 4_096) as usize;
            (raw_ctx as usize)
                .saturating_sub(MIN_SUMMARY_OUTPUT_TOKENS as usize)
                .saturating_sub(margin)
                .saturating_sub(base_prompt_overhead)
        } else {
            chunk_target
        };
        let effective_chunk_target = if raw_ctx > 0 {
            if safe_chunk_budget < MIN_USABLE_SUMMARY_BUDGET_TOKENS {
                tracing::warn!(
                    session_id = telemetry.1.unwrap_or("-"),
                    lifecycle = "window_budget_infeasible",
                    status = "skipped",
                    stage = "chunk_recursive",
                    raw_ctx,
                    target_raw_ctx,
                    base_overhead = base_prompt_overhead,
                    usable_budget = safe_chunk_budget,
                    "chunk recursive budget gate rejected undersized executor window"
                );
                crate::compaction::compaction_precompute::emit_lifecycle_event(
                    telemetry.0,
                    telemetry.1,
                    "window_budget_infeasible",
                    "skipped",
                    Some("summary"),
                    Some("chunk_recursive"),
                    None,
                    None,
                    None,
                    Some(u64::from(raw_ctx)),
                    Some("window_budget_infeasible"),
                    Some(format!(
                        "raw_ctx={raw_ctx} base_overhead={base_prompt_overhead} usable_budget={safe_chunk_budget}"
                    )),
                    Some(serde_json::json!({
                        "raw_ctx": raw_ctx,
                        "target_raw_ctx": target_raw_ctx,
                        "base_overhead": base_prompt_overhead,
                        "usable_budget": safe_chunk_budget,
                    })),
                );
                return Err(SummarizeFailure::WindowBudgetInfeasible {
                    raw_ctx,
                    base_overhead: base_prompt_overhead,
                    usable_budget: safe_chunk_budget,
                });
            }
            chunk_target.min(safe_chunk_budget)
        } else {
            chunk_target
        };
        // 按完整轮次 / 安全步骤边界 / 二分法分块，保证每块在进入模型前不超过预算。
        let chunks = partition_into_chunks(natural_span, effective_chunk_target);
        if chunks.len() <= 1 || depth >= CHUNK_MAX_DEPTH {
            // 单块末尾：折叠工具并用文本形式最终汇总；若单条巨消息仍超窗则安全截断首尾。
            let compact = shrink_natural_messages_for_pass(natural_span, 2, effective_chunk_target);
            let prompt_txt =
                build_natural_aligned_instruction(prev_anchor, focus, prev_anchor.is_some(), mcp);
            let mut est_in = sys_est
                + span_tokens(&compact)
                + Message::user(&prompt_txt).estimate_tokens() as usize;
            let mut msgs = Vec::with_capacity(compact.len() + 2);
            if raw_ctx > 0 && est_in + (MIN_SUMMARY_OUTPUT_TOKENS as usize) > raw_ctx as usize {
                let raw_text = render_transcript(&compact);
                let wrapper_est = sys_est.saturating_add(
                    Message::user(build_summary_prompt_with_mcp(prev_anchor, "", focus, mcp))
                        .estimate_tokens() as usize,
                );
                let margin = (raw_ctx / 20).clamp(1_024, 4_096) as usize;
                let avail_tokens = (raw_ctx as usize)
                    .saturating_sub(MIN_SUMMARY_OUTPUT_TOKENS as usize)
                    .saturating_sub(margin)
                    .saturating_sub(wrapper_est);
                let clipped = clip_transcript_to_token_budget(&raw_text, avail_tokens);
                let user_msg = Message::user(build_summary_prompt_with_mcp(
                    prev_anchor,
                    &clipped,
                    focus,
                    mcp,
                ));
                est_in = sys_est.saturating_add(user_msg.estimate_tokens() as usize);
                msgs.push(Message::system(SUMMARY_SYSTEM_PROMPT));
                msgs.push(user_msg);
            } else {
                msgs.push(Message::system(SUMMARY_SYSTEM_PROMPT));
                msgs.extend(compact);
                msgs.push(Message::user(prompt_txt));
            }
            let opts = ChatOptions {
                reasoning_effort: Some(ReasoningEffort::Off),
                max_tokens: Some(fit_summary_output_tokens_for_target(
                    raw_ctx,
                    est_in,
                    target_raw_ctx,
                )),
                temperature: None,
                tool_choice: ToolChoice::Auto,
                rate_limit_retry_owner: base_chat_opts.rate_limit_retry_owner,
                disable_cache_write: true,
            };
            let (body, usage, nudged) = run_summary_with_optional_nudge(
                provider,
                pinned,
                msgs,
                Vec::new(),
                opts,
                cancel,
                drained_tokens,
                deadline,
                telemetry,
            )
            .await?;
            let body = if mcp.enabled {
                body
            } else {
                strip_mcp_summary_section(&body)
            };
            let summary = assemble_anchored_summary(&body, pointer, giant_prefix);
            return Ok(SummarizeSuccess {
                anchor_summary: summary,
                raw_body: body,
                summary_mode: "chunk_recursive",
                cache_warm,
                usage,
                summary_ms: started.elapsed().as_millis() as u64,
                nudged,
            });
        }

        // 并发最多 3 路总结各块，保持顺序拼接后二次归并。
        let total_chunks = chunks.len();
        let futs = chunks.into_iter().enumerate().map(|(chunk_idx, slice)| {
            let chunk_anchor = if chunk_idx == 0 { prev_anchor } else { None };
            let opts = base_chat_opts.clone();
            async move {
                tracing::info!(
                    session_id = telemetry.1.unwrap_or("-"),
                    lifecycle = "chunk_progress",
                    status = "running",
                    chunk_index = chunk_idx + 1,
                    total_chunks,
                    depth,
                    effective_chunk_target,
                    raw_ctx,
                    "compaction recursive chunk summary started"
                );
                crate::compaction::compaction_precompute::emit_lifecycle_event(
                    telemetry.0,
                    telemetry.1,
                    "chunk_progress",
                    "running",
                    Some("summary"),
                    Some("chunk_recursive"),
                    None,
                    None,
                    None,
                    Some(u64::from(raw_ctx)),
                    None,
                    None,
                    Some(serde_json::json!({
                        "chunk_index": chunk_idx + 1,
                        "total_chunks": total_chunks,
                        "depth": depth,
                        "effective_chunk_target": effective_chunk_target,
                    })),
                );
                let mut text = render_transcript(&slice);
                let mut user_prompt =
                    build_summary_prompt_with_mcp(chunk_anchor, &text, focus, mcp);
                if raw_ctx > 0 {
                    let margin = (raw_ctx / 20).clamp(1_024, 4_096) as usize;
                    let sys_tokens =
                        Message::system(SUMMARY_SYSTEM_PROMPT).estimate_tokens() as usize;
                    let user_tokens = Message::user(&user_prompt).estimate_tokens() as usize;
                    if sys_tokens
                        .saturating_add(user_tokens)
                        .saturating_add(MIN_SUMMARY_OUTPUT_TOKENS as usize)
                        > raw_ctx as usize
                    {
                        let wrapper_tokens = Message::user(build_summary_prompt_with_mcp(
                            chunk_anchor,
                            "",
                            focus,
                            mcp,
                        ))
                        .estimate_tokens() as usize;
                        let avail_tokens = (raw_ctx as usize)
                            .saturating_sub(MIN_SUMMARY_OUTPUT_TOKENS as usize)
                            .saturating_sub(margin)
                            .saturating_sub(sys_tokens)
                            .saturating_sub(wrapper_tokens);
                        text = clip_transcript_to_token_budget(&text, avail_tokens);
                        user_prompt =
                            build_summary_prompt_with_mcp(chunk_anchor, &text, focus, mcp);
                    }
                }
                let prompt = vec![
                    Message::system(SUMMARY_SYSTEM_PROMPT),
                    Message::user(user_prompt),
                ];
                let est = prompt
                    .iter()
                    .map(|m| m.estimate_tokens() as usize)
                    .sum::<usize>();
                let mut call_opts = ChatOptions {
                    reasoning_effort: Some(ReasoningEffort::Off),
                    max_tokens: Some(fit_summary_output_tokens_for_target(
                        raw_ctx,
                        est,
                        target_raw_ctx,
                    )),
                    temperature: None,
                    tool_choice: ToolChoice::Auto,
                    rate_limit_retry_owner: opts.rate_limit_retry_owner,
                    disable_cache_write: true,
                };
                let attempt_label = format!("chunk_d{depth}_{}", chunk_idx + 1);
                let (raw, called_tool, usage) = collect_with_thinking_fallback(
                    provider,
                    pinned,
                    &prompt,
                    &[],
                    &mut call_opts,
                    cancel,
                    deadline,
                    &attempt_label,
                    telemetry,
                )
                .await?;
                if raw.trim().is_empty() || called_tool {
                    tracing::warn!(
                        session_id = telemetry.1.unwrap_or("-"),
                        lifecycle = "summary_degenerate",
                        status = "failed",
                        stage = %attempt_label,
                        called_tool,
                        body_chars = raw.chars().count(),
                        "compaction intermediate chunk returned empty or tool call"
                    );
                    crate::compaction::compaction_precompute::emit_lifecycle_event(
                        telemetry.0,
                        telemetry.1,
                        "summary_degenerate",
                        "failed",
                        Some("summary"),
                        Some(&attempt_label),
                        None,
                        None,
                        None,
                        Some(u64::from(raw_ctx)),
                        Some(if called_tool {
                            "chunk_called_tool"
                        } else {
                            "chunk_empty"
                        }),
                        None,
                        None,
                    );
                    return Err(SummarizeFailure::Degenerate);
                }
                Ok::<_, SummarizeFailure>((chunk_idx, raw, usage))
            }
        });

        let mut results: Vec<(usize, String, TokenUsage)> = stream::iter(futs)
            .buffer_unordered(CHUNK_CONCURRENCY)
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;
        results.sort_by_key(|(idx, _, _)| *idx);

        let mut merged_usage = TokenUsage::default();
        let mut partial_msgs = Vec::with_capacity(results.len());
        for (idx, chunk_summary, u) in results {
            merged_usage.merge_max(u);
            partial_msgs.push(Message::user(format!(
                "<chunk-summary index=\"{}\">\n{}\n</chunk-summary>",
                idx + 1,
                chunk_summary.trim()
            )));
        }

        let next = chunk_recursive_summarize(
            provider,
            pinned,
            &partial_msgs,
            None,
            focus,
            giant_prefix,
            pointer,
            raw_ctx,
            target_raw_ctx,
            chunk_target,
            cache_warm,
            base_chat_opts,
            drained_tokens,
            cancel,
            depth + 1,
            started,
            deadline,
            telemetry,
            mcp,
        )
        .await?;
        merged_usage.merge_max(next.usage);
        Ok(SummarizeSuccess {
            usage: merged_usage,
            ..next
        })
    })
}

/// 将超预算的纯文本转录按 token 预算做 UTF-8 安全首尾截断（仅用于单条巨消息兜底）。
fn clip_transcript_to_token_budget(text: &str, max_tokens: usize) -> String {
    let target = max_tokens.max(64);
    if (Message::user(text).estimate_tokens() as usize) <= target {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    // 使用保守比例（含 CJK 1 char/token 最坏情况）并二分收敛，确保最终 estimate_tokens <= target。
    let mut lo = 0usize;
    let mut hi = chars.len();
    let marker_reserve = 64usize;
    let build = |keep: usize| -> String {
        let head_n = (keep * 3) / 5;
        let tail_n = keep.saturating_sub(head_n);
        let head: String = chars[..head_n].iter().collect();
        let tail: String = chars[chars.len().saturating_sub(tail_n)..].iter().collect();
        let omitted = chars.len().saturating_sub(head_n + tail_n);
        format!("{head}\n[... {omitted} chars omitted to fit summary context window ...]\n{tail}")
    };
    while lo < hi {
        let mid = lo + (hi - lo + 1) / 2;
        if mid + marker_reserve >= chars.len() {
            hi = mid - 1;
            continue;
        }
        let candidate = build(mid);
        if (Message::user(&candidate).estimate_tokens() as usize) <= target {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 {
        return String::new();
    }
    build(lo)
}

/// 按给定切点贪心打包消息：先判断再封包，保证在超过 `chunk_target` 之前就切出上一块。
fn pack_segments_within_budget(
    msgs: &[Message],
    split_points: &[usize],
    chunk_target: usize,
) -> Vec<Vec<Message>> {
    let mut boundaries: Vec<usize> = split_points
        .iter()
        .copied()
        .filter(|&sp| sp > 0 && sp < msgs.len())
        .collect();
    boundaries.sort_unstable();
    boundaries.dedup();
    boundaries.push(msgs.len());

    let mut chunks = Vec::new();
    let mut cursor = 0usize;
    let mut last_fit = 0usize;

    for sp in boundaries {
        if sp <= cursor {
            continue;
        }
        let seg_tokens = span_tokens(&msgs[cursor..sp]);
        if seg_tokens <= chunk_target {
            last_fit = sp;
            continue;
        }
        if last_fit > cursor {
            chunks.push(msgs[cursor..last_fit].to_vec());
            cursor = last_fit;
            if span_tokens(&msgs[cursor..sp]) <= chunk_target {
                last_fit = sp;
                continue;
            }
        }
        chunks.push(msgs[cursor..sp].to_vec());
        cursor = sp;
        last_fit = sp;
    }

    if cursor < msgs.len() {
        chunks.push(msgs[cursor..].to_vec());
    }
    chunks
}

/// 将仍然超过 `chunk_target` 的大块递归细分：优先按轮次/安全步骤切分，不可分时二分兜底。
fn partition_into_chunks_inner(
    msgs: &[Message],
    chunk_target: usize,
    use_turns_first: bool,
) -> Vec<Vec<Message>> {
    if msgs.is_empty() {
        return Vec::new();
    }
    if span_tokens(msgs) <= chunk_target || msgs.len() <= 1 {
        return vec![msgs.to_vec()];
    }

    let split_points = if use_turns_first {
        let turns = complete_turn_starts(msgs);
        let usable_turns: Vec<usize> = turns
            .into_iter()
            .filter(|&sp| sp > 0 && sp < msgs.len())
            .collect();
        if !usable_turns.is_empty() {
            usable_turns
        } else {
            safe_step_split_points(msgs, 1, msgs.len())
        }
    } else {
        safe_step_split_points(msgs, 1, msgs.len())
    };

    let packed = pack_segments_within_budget(msgs, &split_points, chunk_target);
    let mut out = Vec::new();
    for chunk in packed {
        if span_tokens(&chunk) <= chunk_target || chunk.len() <= 1 {
            out.push(chunk);
            continue;
        }
        // 整轮仍超预算时，先退到安全步骤切分（不破坏工具配对）；仍无法切分再按中点二分。
        let step_pts: Vec<usize> = safe_step_split_points(&chunk, 1, chunk.len())
            .into_iter()
            .filter(|&sp| sp > 0 && sp < chunk.len())
            .collect();
        if !step_pts.is_empty() {
            let sub = pack_segments_within_budget(&chunk, &step_pts, chunk_target);
            if sub.len() > 1 {
                for item in sub {
                    out.extend(partition_into_chunks_inner(&item, chunk_target, false));
                }
                continue;
            }
        }
        // 不可按轮次/步骤拆分的超长多消息块按中点二分（保留全部消息文本交由 render_transcript）。
        let mid = chunk.len() / 2;
        out.extend(partition_into_chunks_inner(
            &chunk[..mid],
            chunk_target,
            false,
        ));
        out.extend(partition_into_chunks_inner(
            &chunk[mid..],
            chunk_target,
            false,
        ));
    }
    out
}

/// 按轮次 / 安全步骤边界 / 二分法把自然消息切片切入 `chunk_target` 预算内（先判超再切）。
fn partition_into_chunks(msgs: &[Message], chunk_target: usize) -> Vec<Vec<Message>> {
    partition_into_chunks_inner(msgs, chunk_target.max(1), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::tool::ToolCall;

    #[test]
    fn partition_into_chunks_flushes_before_exceeding_target() {
        // 第一轮约 1,000 tokens，第二轮约 1,500 tokens，目标 1,800 tokens：
        // 必须在超过目标之前就把第一轮单独切出，不能合并成 2,500 tokens 的超窗块。
        let msgs = vec![
            Message::user("a".repeat(2_000)),
            Message::assistant("b".repeat(2_000), vec![]),
            Message::user("c".repeat(3_000)),
            Message::assistant("d".repeat(3_000), vec![]),
        ];
        let target = 1_800usize;
        let chunks = partition_into_chunks(&msgs, target);
        assert_eq!(
            chunks.len(),
            2,
            "must split into two chunks before exceeding target"
        );
        assert!(
            span_tokens(&chunks[0]) <= target,
            "first chunk {} must fit <= {target}",
            span_tokens(&chunks[0])
        );
        assert!(
            span_tokens(&chunks[1]) <= target,
            "second chunk {} must fit <= {target}",
            span_tokens(&chunks[1])
        );
    }

    #[test]
    fn partition_into_chunks_splits_oversized_single_turn_by_safe_steps() {
        let mut msgs = vec![Message::user("start task")];
        for i in 0..4 {
            msgs.push(Message::assistant(
                format!("step {i}"),
                vec![ToolCall {
                    id: format!("c{i}"),
                    name: "read".into(),
                    arguments: "{}".into(),
                }],
            ));
            msgs.push(Message::tool_result(
                &format!("c{i}"),
                &"x".repeat(4_000),
                false,
            ));
        }
        let target = 1_500usize;
        let chunks = partition_into_chunks(&msgs, target);
        assert!(
            chunks.len() >= 3,
            "oversized turn must split across safe steps"
        );
        for (idx, chunk) in chunks.iter().enumerate() {
            assert!(
                span_tokens(chunk) <= target,
                "chunk {idx} tokens {} exceeded target {target}",
                span_tokens(chunk)
            );
        }
    }

    #[test]
    fn clip_transcript_to_token_budget_is_utf8_safe_for_cjk() {
        let big = "中文测试内容！".repeat(2_000);
        let clipped = clip_transcript_to_token_budget(&big, 500);
        assert!(clipped.contains("chars omitted to fit summary context window"));
        assert!(
            (Message::user(&clipped).estimate_tokens() as usize) <= 500,
            "clipped estimate {} must fit budget 500",
            Message::user(&clipped).estimate_tokens()
        );
    }

    #[test]
    fn mcp_summary_eligibility_uses_mounted_wrappers() {
        let mut call = jeikcode_kernel::tool::ToolDef {
            name: "mcp_call".into(),
            description: "call".into(),
            parameters: serde_json::json!({"type":"object"}),
        };
        assert!(compaction_has_mcp_tools(std::slice::from_ref(&call)));
        call.name = "mcp_search".into();
        assert!(compaction_has_mcp_tools(std::slice::from_ref(&call)));
        call.name = "read".into();
        assert!(!compaction_has_mcp_tools(&[call]));
        assert!(!compaction_has_mcp_tools(&[]));
    }

    #[test]
    fn check_summary_window_budget_rejects_infeasible_tiny_window_and_allows_262k() {
        let tiny =
            check_summary_window_budget(8_000, &[], None, None, &McpSummaryContext::default());
        assert!(tiny.is_err(), "8K window must be rejected as infeasible");
        let solvable =
            check_summary_window_budget(262_000, &[], None, None, &McpSummaryContext::default());
        assert!(solvable.is_ok(), "262K window must remain feasible");
    }

    #[test]
    fn fit_summary_output_tokens_for_target_caps_downshift_output() {
        let capped = fit_summary_output_tokens_for_target(1_000_000, 100_000, 32_000);
        assert!(
            capped <= 8_000,
            "1M -> 32K downshift summary cap should be <= 8000, got {capped}"
        );
        let normal = fit_summary_output_tokens_for_target(1_000_000, 100_000, 262_000);
        assert_eq!(normal, MAX_SUMMARY_TOKENS);
    }

    #[test]
    fn calibrated_context_tokens_anchors_to_used_tokens_plus_tail_delta() {
        let mut msgs = vec![
            Message::user("x".repeat(40_000)),
            Message::assistant("ok", vec![]),
        ];
        // When provider usage is absent, fall back to full local span estimate.
        let full = span_tokens(&msgs);
        assert_eq!(calibrated_context_tokens(0, &msgs), full);
        // When provider usage is present, do not let the inflated full heuristic overwrite it.
        assert_eq!(calibrated_context_tokens(6_000, &msgs), 6_000);
        // Messages added after the last real assistant contribute their incremental estimate.
        msgs.push(Message::tool_result("call-1", "y".repeat(400), false));
        let tail = span_tokens(&msgs[2..]);
        assert_eq!(calibrated_context_tokens(6_000, &msgs), 6_000 + tail);
    }

    #[test]
    fn active_edited_reads_prioritize_newest_files_within_budget() {
        let mut msgs = vec![Message::system("sys"), Message::user("refactor providers")];
        // 制造 5 个都被 read + edit 的活跃文件；每个 read 正文 4500 字符，
        // 触发单条 4000 截断与总预算 16000 上限，确保最旧的文件 f0 被淘汰、最新的 f1..f4 保留。
        for i in 0..5 {
            let read_id = format!("read_{i}");
            let edit_id = format!("edit_{i}");
            let path = format!("src/f{i}.rs");
            msgs.push(Message::assistant(
                "",
                vec![jeikcode_kernel::tool::ToolCall {
                    id: read_id.clone(),
                    name: "read".into(),
                    arguments: serde_json::json!({ "path": path }).to_string(),
                }],
            ));
            msgs.push(Message::tool_result(
                read_id,
                format!("fn f{i}() {{}}\n{}", "x".repeat(4500)),
                false,
            ));
            msgs.push(Message::assistant(
                "",
                vec![jeikcode_kernel::tool::ToolCall {
                    id: edit_id.clone(),
                    name: "edit".into(),
                    arguments: serde_json::json!({
                        "path": path,
                        "edits": [{ "old_string": "a", "new_string": "b" }]
                    })
                    .to_string(),
                }],
            ));
            msgs.push(Message::tool_result(edit_id, "updated", false));
        }
        // 再补一个尾部 step，让前面 5 个文件都落在 [floor..drain_to) 内。
        msgs.push(Message::assistant(
            "",
            vec![jeikcode_kernel::tool::ToolCall {
                id: "tail_read".into(),
                name: "read".into(),
                arguments: r#"{"path":"src/tail.rs"}"#.into(),
            }],
        ));
        msgs.push(Message::tool_result("tail_read", "tail ok", false));

        let plan = plan_step_split_in_span(&msgs, 1, 1, msgs.len(), 100, 200, true, None)
            .expect("should produce giant turn split plan");
        let joined = plan.preserved_active_reads.join("\n---\n");
        assert!(
            !joined.contains("src/f0.rs"),
            "oldest file must yield budget to newer files: {joined}"
        );
        for i in 1..=4 {
            assert!(
                joined.contains(&format!("src/f{i}.rs")),
                "newer file f{i} must be preserved: {joined}"
            );
        }
        let pos1 = joined.find("src/f1.rs").unwrap();
        let pos4 = joined.find("src/f4.rs").unwrap();
        assert!(pos1 < pos4, "display order should remain chronological");
    }
}

/// 旧直接调用 `OverflowCompaction::summarize(span, focus)` 测试兼容性保留（直接单次流式调用，无外层超时包装）。
#[cfg(test)]
pub(super) async fn execute_legacy_direct_summary(
    provider: &dyn LlmProvider,
    span: &[Message],
    focus: Option<&str>,
    pointer: Option<String>,
) -> Option<String> {
    let previous_anchor = find_prior_anchor(span);
    let non_anchor: Vec<Message> = span
        .iter()
        .filter(|m| !is_anchor_message(m))
        .cloned()
        .collect();
    let transcript = render_transcript(&non_anchor);
    let prompt = vec![
        Message::system(SUMMARY_SYSTEM_PROMPT),
        Message::user(build_summary_prompt(previous_anchor, &transcript, focus)),
    ];
    let opts = ChatOptions {
        max_tokens: Some(MAX_SUMMARY_TOKENS),
        ..ChatOptions::default()
    };
    let Ok(outcome) = collect_stream_once(provider, None, &prompt, &[], &opts, None).await else {
        return pointer.as_deref().map(pointer_only_summary);
    };
    let body = normalize_generated_body(
        &outcome.text,
        MAX_SUMMARY_BYTES.saturating_sub(ANCHOR_SENTINEL.len() + SUMMARY_FRAMING.len() + 2),
    );
    let clean_body = crate::compaction::strip_embedded_archive_guidance(&body);
    if clean_body.is_empty() {
        return pointer.as_deref().map(pointer_only_summary);
    }
    let mut summary = format!("{ANCHOR_SENTINEL}\n{SUMMARY_FRAMING}\n{clean_body}");
    attach_archive_pointer_deduped(&mut summary, pointer.as_deref());
    let mut end = summary.len().min(MAX_SUMMARY_BYTES);
    while !summary.is_char_boundary(end) {
        end -= 1;
    }
    Some(summary[..end].to_string())
}
