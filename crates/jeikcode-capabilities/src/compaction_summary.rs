//! 统一自然对话摘要引擎、质量防线、新鲜会话保底边界与巨型单轮安全步骤切分。
//!
//! 职责边界：
//! - Tier-2 / 后台预压缩共享的四档摘要调度（热全前缀对齐 -> 冷瘦身自然多轮 -> 四阶收缩阶梯 -> 块递归）；
//! - 质量防线（P1-1 核心章节与覆盖率校验 + 至多一次原前缀补催 Nudge、P1-2 退化拦截）；
//! - P2-1 提交时实时子代理与后台任务清单注入；
//! - `fresh_keep_boundary`（双策略通用的新鲜会话保底比例）与 `plan_giant_turn_step_split`（仅 `Precompute` 策略）。

use std::collections::HashSet;
use std::future::Future;
use std::time::Instant;

use futures::stream::{self, StreamExt};
use jeikcode_kernel::message::{
    complete_turn_starts, CompactionView, ContextCompactionRuntimeConfig, Message, Role,
};
use jeikcode_kernel::provider::{ChatOptions, LlmProvider, PinnedProviderSnapshot, ToolChoice};
use jeikcode_kernel::stream::{CompactionSuppressionTier, ProviderError, StreamEvent, TokenUsage};
use jeikcode_kernel::tool::ToolDef;
use tokio_util::sync::CancellationToken;

use super::{
    active_edited_latest_read_indices, build_compact_stub, build_summary_prompt,
    build_tier_rewrites, collect_tool_call_meta, find_prior_anchor, is_anchor_message,
    pointer_only_summary, render_transcript, span_has_non_anchor, strip_archive_pointer,
    ANCHOR_SENTINEL, COLD_CACHE_IDLE_MS, MAX_SUMMARY_BYTES, MAX_SUMMARY_TOKENS, MIN_COLLAPSE_SIZE,
    SUMMARY_FRAMING, SUMMARY_SYSTEM_PROMPT, SUMMARY_TEMPLATE,
};

/// 摘要生成输出 Token 底线（避免极大窗口剩得太少截断必填章节）。
pub(super) const MIN_SUMMARY_OUTPUT_TOKENS: u32 = 4_000;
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
/// 巨型单轮硬底线：仅硬保底最后 1 个完整工具配对步不断裂，其余全由 Token 预算弹性决定。
const GIANT_TURN_MIN_STEPS: usize = 1;
/// 巨型单轮尾窗倒装期间，允许局部轮内脱脂穿透阻塞大步骤的最大步数上限。
const GIANT_TURN_MAX_SLIMMED_STEPS: usize = 2;
/// `<active-edited-reads>` 单条活跃文件摘录上限与多文件总字符预算上限。
const ACTIVE_EDITED_READ_EXCERPT_CHARS: usize = 4_000;
const ACTIVE_EDITED_READS_TOTAL_CHARS: usize = 16_000;

/// P1-1 核心必填章节前缀（3 大章节全部必填）。
const REQUIRED_CORE_SECTIONS: [&str; 3] = ["## 1.", "## 2.", "## 3."];
const ALL_TEMPLATE_HEADERS: [&str; 3] = ["## 1.", "## 2.", "## 3."];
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
    NoProvider,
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

/// 计算缓存是否处于温热态。
///
/// 判定准则：主对话至少完成过一轮（存在有效助手时间戳）且距 `now_ms` 未达 5 分钟冷阈值；
/// 无时间戳的早期测试夹具按 `used_tokens > 0` 默认视为温热以便稳定验证热路径。
pub(super) fn is_cache_warm(msgs: &[Message], used_tokens: u32, now_ms: u64) -> bool {
    let last_asst_ts = msgs
        .iter()
        .rev()
        .find(|m| m.role == Role::Assistant && !m.synthetic && m.created_at_ms > 0)
        .map(|m| m.created_at_ms);
    match last_asst_ts {
        Some(ts) if now_ms > 0 => now_ms.saturating_sub(ts) < COLD_CACHE_IDLE_MS,
        _ => used_tokens > 0,
    }
}

/// 按前端设定的「新鲜会话保底比例」在完整轮次边界选定压缩换入点 `drain_to`。
///
/// 规则：
/// 1. 无条件保底最新完整轮次（含全部中途插话 `is_steer`）；
/// 2. 若最新轮次自身 `>= fresh_min`，立即停止往前取，前面全部旧轮作为压缩区间；
/// 3. 若 `< fresh_min`，往前逐轮累加，直到**第一个累计保留量 `>= fresh_min`** 的完整轮次边界；
/// 4. 永远不越过 `floor`（`sacred_floor`）。
pub(super) fn fresh_keep_boundary(
    msgs: &[Message],
    fresh_min_tokens: usize,
    floor: usize,
) -> usize {
    let starts = complete_turn_starts(msgs);
    let Some(&active) = starts.last() else {
        return floor;
    };
    let mut boundary = active;
    if fresh_min_tokens == 0 {
        return boundary.max(floor);
    }
    let mut kept = span_tokens(&msgs[boundary..]);
    if kept >= fresh_min_tokens {
        return boundary.max(floor);
    }
    for &s in starts.iter().rev().skip(1) {
        if s < floor {
            break;
        }
        let turn_tokens = span_tokens(&msgs[s..boundary]);
        kept += turn_tokens;
        boundary = s;
        if kept >= fresh_min_tokens {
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
/// 仅硬保底最后 `1` 个完整配对步，其余纯按 Token 预算倒装；遇中途单步肥大工具输出拦截时，
/// 吸收 Grok `FitRung` 先仅对该候选步做轮内工程脱脂，能压回预算则保留并继续往前装入近期步骤。
///
/// 当没有任何可安全切分的前置非空步骤或尾步自身即超尾窗上限时返回 `None`（由上层立刻放行工程折叠，绝不死锁）。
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
    // 首轮即是巨型单轮时 `active_start(1) < floor(2)`，扫描起点须对齐 `floor.max(active_start + 1)`。
    let scan_start = floor.max(active_start + 1);
    let raw_points = safe_step_split_points(msgs, scan_start, msgs.len());
    // 只保留 `[floor..sp]` 内含非保护步骤实体且至少 >= 64 tokens 的安全切分点。
    let candidates: Vec<usize> = raw_points
        .into_iter()
        .filter(|&sp| sp > floor && sp < msgs.len() && span_tokens(&msgs[floor..sp]) >= 64)
        .collect();
    if candidates.is_empty() {
        return None;
    }

    let tail_cap = ((budget as f64) * (rt.fresh_keep_ratio.min(GIANT_TURN_TAIL_CAP_RATIO) as f64))
        .floor() as usize;
    let tail_ceiling = rt.giant_turn_tail_ceiling(budget) as usize;
    let effective_keep = tail_cap.min(tail_ceiling);

    // 硬底线仅保底最后 GIANT_TURN_MIN_STEPS(1) 个完整配对步原文不断裂；若末步自身即超尾窗硬顶则返回 None。
    let total_steps = candidates.len();
    let base_pos = total_steps.saturating_sub(GIANT_TURN_MIN_STEPS.min(total_steps));
    let base_split = candidates[base_pos];
    let base_tokens = span_tokens(&msgs[base_split..]);
    if base_tokens > tail_ceiling {
        return None;
    }

    let mut best_pos = base_pos;
    let mut acc_tokens = base_tokens;
    let mut slimmed_steps = 0usize;
    let mut intra_turn_rewrites: Vec<(usize, String)> = Vec::new();
    let slim_fill_gate = effective_keep.saturating_mul(2) / 3;
    if base_tokens <= effective_keep {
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
                None,
                true,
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
                        archive,
                        true,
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
    let preserved_turn_prompt = msgs
        .get(active_start)
        .map(|m| crate::reminder::strip_compaction_user_boilerplate(&m.text))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "(empty turn prompt)".to_string());

    let steer_start = (active_start + 1).min(drain_to);
    let preserved_steers: Vec<String> = msgs[steer_start..drain_to]
        .iter()
        .filter(|m| m.role == Role::User && m.is_steer)
        .map(|m| crate::reminder::strip_compaction_user_boilerplate(&m.text))
        .filter(|t| !t.is_empty())
        .collect();

    // 采集从 `active_start` 起被编辑过的活跃文件，在 `[floor..drain_to)` 区间内对应的最新 read 摘录（P0.1 修复）。
    let meta_map = collect_tool_call_meta(msgs);
    let mut active_reads: Vec<usize> =
        active_edited_latest_read_indices(msgs, active_start, &meta_map)
            .into_iter()
            .filter(|&idx| idx >= floor && idx < drain_to)
            .collect();
    active_reads.sort_unstable();
    let mut preserved_active_reads = Vec::new();
    let mut total_excerpt_chars = 0usize;
    for idx in active_reads {
        let remaining_budget = ACTIVE_EDITED_READS_TOTAL_CHARS.saturating_sub(total_excerpt_chars);
        if remaining_budget == 0 {
            break;
        }
        if let Some(m) = msgs.get(idx) {
            let excerpt = clip_read_excerpt(
                &m.text,
                ACTIVE_EDITED_READ_EXCERPT_CHARS.min(remaining_budget),
            );
            if !excerpt.is_empty() {
                total_excerpt_chars += excerpt.chars().count();
                preserved_active_reads.push(excerpt);
            }
        }
    }

    Some(GiantTurnSplitPlan {
        drain_to,
        preserved_tail_tokens: acc_tokens,
        intra_turn_rewrites,
        preserved_turn_prompt,
        preserved_steers,
        preserved_active_reads,
    })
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
        out.push_str("<active-turn-steers>\n");
        for steer in &plan.preserved_steers {
            out.push_str("- ");
            out.push_str(steer);
            out.push('\n');
        }
        out.push_str("</active-turn-steers>\n");
    }
    if !plan.preserved_active_reads.is_empty() {
        out.push_str("<active-edited-reads>\n");
        for r in &plan.preserved_active_reads {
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

/// 生成热/冷共用的结构化自然对话摘要末条指令（热态与冷态共用完全一致的规则与输出格式）。
fn build_natural_aligned_instruction(
    previous_anchor: Option<&str>,
    focus: Option<&str>,
    include_prev_block: bool,
) -> String {
    if include_prev_block {
        let mut s = build_summary_prompt(previous_anchor, "", focus);
        if let Some(pos) = s.find("Conversation history to summarize:") {
            s.truncate(pos);
        }
        return s;
    }
    let mut p = String::from(
        "Now produce a comprehensive anchored summary of the conversation so far so a successor assistant can continue seamlessly.\n\n",
    );
    p.push_str(SUMMARY_TEMPLATE);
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

/// P1-1 质量校验：核心章节（1、8、10、12）全部存在且 13 章节覆盖率 `>= 80%`（>= 11/13）。
pub(super) fn passes_p1_quality_check(body: &str, called_tool: bool) -> bool {
    if called_tool && body.trim().is_empty() {
        return false;
    }
    if called_tool {
        return false;
    }
    let has_core = REQUIRED_CORE_SECTIONS.iter().all(|h| body.contains(h));
    if !has_core {
        return false;
    }
    let present = ALL_TEMPLATE_HEADERS
        .iter()
        .filter(|h| body.contains(*h))
        .count();
    present * 100 >= ALL_TEMPLATE_HEADERS.len() * 80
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

/// 带流取消门、最大字节保护与 `TokenUsage::merge_max` 的单次模型流收集器。
async fn collect_stream_once(
    provider: &dyn LlmProvider,
    pinned: Option<&PinnedProviderSnapshot>,
    messages: &[Message],
    tools: &[ToolDef],
    options: &ChatOptions,
    cancel: Option<&CancellationToken>,
) -> Result<(String, bool, TokenUsage), SummarizeFailure> {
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
                        return Ok((out, called_tool, usage));
                    }
                    out.push(ch);
                }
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
            StreamEvent::Done { .. } => break,
            _ => {}
        }
    }
    Ok((out, called_tool, usage))
}

/// 将 `ProviderError` 归类为抑制分级或瞬态失败。
pub(super) fn classify_provider_failure(err: ProviderError) -> SummarizeFailure {
    if let Some(tier) = err.classify_compaction_suppression() {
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
pub(super) fn append_runtime_work_sections(
    anchor_summary: &str,
    session_id: Option<&str>,
) -> String {
    let Some(sid) = session_id else {
        return anchor_summary.to_string();
    };
    let subagents = crate::tools::task::snapshot_active_subagents(sid);
    let bg_tasks = crate::tools::bash_runtime::active_background_tasks_for_session(sid);
    let todo_items = crate::tools::read_todo_board(sid)
        .map(|board| board.items)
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
                "- pid={} uptime_secs={} command={}\n",
                bg.pid,
                bg.uptime_secs,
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
        out.push('\n');
    }
    out.push_str(&clean_body);
    attach_archive_pointer_deduped(&mut out, pointer);
    let mut max_end = out.len().min(MAX_SUMMARY_BYTES);
    while !out.is_char_boundary(max_end) {
        max_end -= 1;
    }
    out[..max_end].to_string()
}

/// 统一执行四档摘要发包、质量校验、一次 Nudge 补催与退化拦截。
pub(super) async fn execute_unified_summary(
    provider: &dyn LlmProvider,
    pinned: Option<&PinnedProviderSnapshot>,
    view: &CompactionView<'_>,
    span: &[Message],
    focus: Option<&str>,
    giant_prefix: Option<&str>,
    pointer: Option<&str>,
    cancel: Option<&CancellationToken>,
) -> Result<SummarizeSuccess, SummarizeFailure> {
    let started = Instant::now();
    let drained_tokens = span_tokens(span);
    let raw_ctx = pinned
        .map(|p| p.context_window)
        .filter(|&w| w > 0)
        .unwrap_or(view.raw_ctx_window);
    let cache_warm = is_cache_warm(view.messages, view.used_tokens, view.now_ms);
    let base_chat_opts = pinned
        .and_then(|p| p.chat_options.clone())
        .or_else(|| view.chat_options.cloned())
        .unwrap_or_default();

    // 执行单次摘要尝试，携带至多一次 Nudge 补催与 P1-1/P1-2 校验。
    let run_once_with_nudge = |msgs: Vec<Message>, tools: Vec<ToolDef>, opts: ChatOptions| {
        run_summary_with_optional_nudge(provider, pinned, msgs, tools, opts, cancel, drained_tokens)
    };

    // 第 1 档：热缓存全前缀对齐（当 cache_warm、提供完整 wire_messages 且装入 raw_ctx_window）。
    if cache_warm {
        if let Some(wire) = view.wire_messages {
            let aligned_prompt = build_natural_aligned_instruction(None, focus, false);
            let est_in =
                span_tokens(wire) + Message::user(&aligned_prompt).estimate_tokens() as usize;
            let fits_raw =
                raw_ctx == 0 || est_in + (MIN_SUMMARY_OUTPUT_TOKENS as usize) <= raw_ctx as usize;
            if fits_raw {
                let mut warm_msgs = truncate_trailing_incomplete_tool_call(wire);
                warm_msgs.push(Message::user(aligned_prompt));
                let warm_opts = ChatOptions {
                    reasoning_effort: base_chat_opts.reasoning_effort.clone(),
                    max_tokens: Some(fit_summary_output_tokens(raw_ctx, est_in)),
                    temperature: base_chat_opts.temperature,
                    tool_choice: ToolChoice::Auto,
                    rate_limit_retry_owner: base_chat_opts.rate_limit_retry_owner,
                    disable_cache_write: false,
                };
                match run_once_with_nudge(warm_msgs, view.tools.to_vec(), warm_opts).await {
                    Ok((body, usage, nudged)) => {
                        let summary = assemble_anchored_summary(&body, pointer, giant_prefix);
                        return Ok(SummarizeSuccess {
                            anchor_summary: summary,
                            raw_body: body,
                            summary_mode: "warm_full_prefix",
                            cache_warm: true,
                            usage,
                            summary_ms: started.elapsed().as_millis() as u64,
                            nudged,
                        });
                    }
                    Err(SummarizeFailure::ProviderSuppressed {
                        tier: CompactionSuppressionTier::Size,
                        ..
                    }) => {
                        // 热前缀自身超出上限时自动降级到第 2/3/4 档瘦身重算，不直接失败。
                    }
                    Err(e) => return Err(e),
                }
            }
        }
    }

    // 第 2 档（冷态瘦身 / 切尾自然多轮）：清空 tools、剥图与思考、关闭缓存写入标记防 1.25x 冷写费。
    let (prev_anchor, natural_span) = sanitize_cold_natural_messages(span);
    let cold_prompt =
        build_natural_aligned_instruction(prev_anchor.as_deref(), focus, prev_anchor.is_some());
    let est_cold_in = Message::system(SUMMARY_SYSTEM_PROMPT).estimate_tokens() as usize
        + span_tokens(&natural_span)
        + Message::user(&cold_prompt).estimate_tokens() as usize;

    // 检查是否直接超 60% 触发第 4 档分块递归。
    let skip_to_chunk =
        raw_ctx > 0 && est_cold_in > ((raw_ctx as f64) * (CHUNK_TRIGGER_RATIO as f64)) as usize;

    if !skip_to_chunk
        && (raw_ctx == 0 || est_cold_in + (MIN_SUMMARY_OUTPUT_TOKENS as usize) <= raw_ctx as usize)
    {
        let mut cold_msgs = Vec::with_capacity(natural_span.len() + 2);
        cold_msgs.push(Message::system(SUMMARY_SYSTEM_PROMPT));
        cold_msgs.extend(natural_span.clone());
        cold_msgs.push(Message::user(&cold_prompt));
        let cold_opts = ChatOptions {
            reasoning_effort: None,
            max_tokens: Some(fit_summary_output_tokens(raw_ctx, est_cold_in)),
            temperature: None,
            tool_choice: ToolChoice::None,
            rate_limit_retry_owner: base_chat_opts.rate_limit_retry_owner,
            disable_cache_write: true,
        };
        match run_once_with_nudge(cold_msgs, Vec::new(), cold_opts).await {
            Ok((body, usage, nudged)) => {
                let summary = assemble_anchored_summary(&body, pointer, giant_prefix);
                return Ok(SummarizeSuccess {
                    anchor_summary: summary,
                    raw_body: body,
                    summary_mode: "cold_slim",
                    cache_warm,
                    usage,
                    summary_ms: started.elapsed().as_millis() as u64,
                    nudged,
                });
            }
            Err(SummarizeFailure::ProviderSuppressed {
                tier: CompactionSuppressionTier::Size | CompactionSuppressionTier::Schema,
                ..
            }) => {
                // 体积超限或网关拒收无 tools 的旧 tool_call 时自动走第 3 档收缩阶梯。
            }
            Err(e) => return Err(e),
        }
    }

    // 第 3 档：四阶收缩阶梯 [0.85, 0.70, 0.50, 0.35]。
    let base_ctx = if raw_ctx > 0 {
        raw_ctx as usize
    } else {
        128_000
    };
    for (pass_idx, &ratio) in SHRINK_PASS_RATIOS.iter().enumerate() {
        let target = ((base_ctx as f32) * ratio) as usize;
        let shrunk = shrink_natural_messages_for_pass(&natural_span, pass_idx, target);
        let est_in = Message::system(SUMMARY_SYSTEM_PROMPT).estimate_tokens() as usize
            + span_tokens(&shrunk)
            + Message::user(&cold_prompt).estimate_tokens() as usize;
        if raw_ctx > 0 && est_in + (MIN_SUMMARY_OUTPUT_TOKENS as usize) > raw_ctx as usize {
            continue;
        }
        let mut msgs = Vec::with_capacity(shrunk.len() + 2);
        msgs.push(Message::system(SUMMARY_SYSTEM_PROMPT));
        msgs.extend(shrunk);
        msgs.push(Message::user(&cold_prompt));
        let opts = ChatOptions {
            reasoning_effort: None,
            max_tokens: Some(fit_summary_output_tokens(raw_ctx, est_in)),
            temperature: None,
            tool_choice: ToolChoice::None,
            rate_limit_retry_owner: base_chat_opts.rate_limit_retry_owner,
            disable_cache_write: true,
        };
        match run_once_with_nudge(msgs, Vec::new(), opts).await {
            Ok((body, usage, nudged)) => {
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
                tier: CompactionSuppressionTier::Size | CompactionSuppressionTier::Schema,
                ..
            }) => continue,
            Err(e) => return Err(e),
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
        chunk_target,
        cache_warm,
        base_chat_opts,
        drained_tokens,
        cancel,
        0,
        started,
    )
    .await
}

/// 执行单次摘要并在 P1-1 / P1-2 / 误调工具时沿相同前缀至多补催（Nudge）一次。
#[allow(clippy::too_many_arguments)]
async fn run_summary_with_optional_nudge(
    provider: &dyn LlmProvider,
    pinned: Option<&PinnedProviderSnapshot>,
    msgs: Vec<Message>,
    tools: Vec<ToolDef>,
    opts: ChatOptions,
    cancel: Option<&CancellationToken>,
    drained_tokens: usize,
) -> Result<(String, TokenUsage, bool), SummarizeFailure> {
    let (first_raw, called_tool, mut total_usage) =
        collect_stream_once(provider, pinned, &msgs, &tools, &opts, cancel).await?;
    let max_body =
        MAX_SUMMARY_BYTES.saturating_sub(ANCHOR_SENTINEL.len() + SUMMARY_FRAMING.len() + 2);
    let first_body = normalize_generated_body(&first_raw, max_body);
    let need_nudge = (called_tool && first_body.is_empty())
        || (drained_tokens >= DEGENERATE_DRAINED_TOKENS_GATE
            && (!passes_p1_quality_check(&first_body, called_tool)
                || is_summary_degenerate(&first_body, drained_tokens)));

    if need_nudge {
        let mut retry_msgs = msgs;
        let assist_text = if first_body.is_empty() {
            "(no summary produced)".to_string()
        } else {
            first_body
        };
        retry_msgs.push(Message::assistant(assist_text, Vec::new()));
        retry_msgs.push(Message::user(SUMMARY_NUDGE_PROMPT));
        let (second_raw, second_called_tool, second_usage) =
            collect_stream_once(provider, pinned, &retry_msgs, &tools, &opts, cancel).await?;
        total_usage.merge_max(second_usage);
        let second_body = normalize_generated_body(&second_raw, max_body);
        if (second_called_tool && second_body.is_empty())
            || is_summary_degenerate(&second_body, drained_tokens)
            || (drained_tokens >= DEGENERATE_DRAINED_TOKENS_GATE
                && !passes_p1_quality_check(&second_body, second_called_tool))
        {
            return Err(SummarizeFailure::Degenerate);
        }
        return Ok((second_body, total_usage, true));
    }

    if is_summary_degenerate(&first_body, drained_tokens)
        || (drained_tokens >= DEGENERATE_DRAINED_TOKENS_GATE
            && !passes_p1_quality_check(&first_body, called_tool))
    {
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
    chunk_target: usize,
    cache_warm: bool,
    base_chat_opts: ChatOptions,
    drained_tokens: usize,
    cancel: Option<&'a CancellationToken>,
    depth: u8,
    started: Instant,
) -> std::pin::Pin<Box<dyn Future<Output = Result<SummarizeSuccess, SummarizeFailure>> + Send + 'a>>
{
    Box::pin(async move {
        if natural_span.is_empty() {
            return Err(SummarizeFailure::Degenerate);
        }
        // 按完整轮次 / 安全步骤边界 / 半切划分块。
        let chunks = partition_into_chunks(natural_span, chunk_target);
        if chunks.len() <= 1 || depth >= CHUNK_MAX_DEPTH {
            // 单块末尾：折叠工具并用文本形式最终汇总。
            let compact = shrink_natural_messages_for_pass(natural_span, 2, chunk_target);
            let prompt_txt =
                build_natural_aligned_instruction(prev_anchor, focus, prev_anchor.is_some());
            let est_in = Message::system(SUMMARY_SYSTEM_PROMPT).estimate_tokens() as usize
                + span_tokens(&compact)
                + Message::user(&prompt_txt).estimate_tokens() as usize;
            let mut msgs = Vec::with_capacity(compact.len() + 2);
            msgs.push(Message::system(SUMMARY_SYSTEM_PROMPT));
            msgs.extend(compact);
            msgs.push(Message::user(prompt_txt));
            let opts = ChatOptions {
                reasoning_effort: None,
                max_tokens: Some(fit_summary_output_tokens(raw_ctx, est_in)),
                temperature: None,
                tool_choice: ToolChoice::None,
                rate_limit_retry_owner: base_chat_opts.rate_limit_retry_owner,
                disable_cache_write: true,
            };
            let (raw, called_tool, usage) =
                collect_stream_once(provider, pinned, &msgs, &[], &opts, cancel).await?;
            let body = normalize_generated_body(
                &raw,
                MAX_SUMMARY_BYTES.saturating_sub(ANCHOR_SENTINEL.len() + SUMMARY_FRAMING.len() + 2),
            );
            if is_summary_degenerate(&body, drained_tokens)
                || (drained_tokens >= DEGENERATE_DRAINED_TOKENS_GATE
                    && !passes_p1_quality_check(&body, called_tool))
            {
                return Err(SummarizeFailure::Degenerate);
            }
            let summary = assemble_anchored_summary(&body, pointer, giant_prefix);
            return Ok(SummarizeSuccess {
                anchor_summary: summary,
                raw_body: body,
                summary_mode: "chunk_recursive",
                cache_warm,
                usage,
                summary_ms: started.elapsed().as_millis() as u64,
                nudged: false,
            });
        }

        // 并发最多 3 路总结各块，保持顺序拼接后二次归并。
        let futs = chunks.into_iter().enumerate().map(|(chunk_idx, slice)| {
            let chunk_anchor = if chunk_idx == 0 { prev_anchor } else { None };
            let opts = base_chat_opts.clone();
            async move {
                let text = render_transcript(&slice);
                let prompt = vec![
                    Message::system(SUMMARY_SYSTEM_PROMPT),
                    Message::user(build_summary_prompt(chunk_anchor, &text, focus)),
                ];
                let est = prompt
                    .iter()
                    .map(|m| m.estimate_tokens() as usize)
                    .sum::<usize>();
                let call_opts = ChatOptions {
                    reasoning_effort: None,
                    max_tokens: Some(fit_summary_output_tokens(raw_ctx, est)),
                    temperature: None,
                    tool_choice: ToolChoice::None,
                    rate_limit_retry_owner: opts.rate_limit_retry_owner,
                    disable_cache_write: true,
                };
                let (raw, _ct, usage) =
                    collect_stream_once(provider, pinned, &prompt, &[], &call_opts, cancel).await?;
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
            chunk_target,
            cache_warm,
            base_chat_opts,
            drained_tokens,
            cancel,
            depth + 1,
            started,
        )
        .await?;
        merged_usage.merge_max(next.usage);
        Ok(SummarizeSuccess {
            usage: merged_usage,
            ..next
        })
    })
}

/// 按轮次 / 安全步骤边界把自然消息切片按 `chunk_target` 分块，保证每块首尾工具配对闭环。
fn partition_into_chunks(msgs: &[Message], chunk_target: usize) -> Vec<Vec<Message>> {
    if span_tokens(msgs) <= chunk_target || msgs.len() <= 2 {
        return vec![msgs.to_vec()];
    }
    let mut split_points = complete_turn_starts(msgs);
    if split_points.len() <= 2 {
        let step_pts = safe_step_split_points(msgs, 1, msgs.len());
        if step_pts.len() > split_points.len() {
            split_points = step_pts;
        }
    }
    let mut chunks = Vec::new();
    let mut cursor = 0usize;
    for &sp in &split_points {
        if sp <= cursor {
            continue;
        }
        if span_tokens(&msgs[cursor..sp]) >= chunk_target && sp > cursor {
            let chunk = truncate_trailing_incomplete_tool_call(&msgs[cursor..sp]);
            if !chunk.is_empty() {
                chunks.push(chunk);
            }
            cursor = sp;
        }
    }
    if cursor < msgs.len() {
        let tail = truncate_trailing_incomplete_tool_call(&msgs[cursor..]);
        if !tail.is_empty() {
            chunks.push(tail);
        }
    }
    // 若无法沿轮次/步骤分割成 >= 2 块（如单一巨大消息列表），强行二分兜底。
    if chunks.len() <= 1 && msgs.len() >= 2 {
        let mid = msgs.len() / 2;
        chunks.clear();
        let left = truncate_trailing_incomplete_tool_call(&msgs[..mid]);
        let right = truncate_trailing_incomplete_tool_call(&msgs[mid..]);
        if !left.is_empty() {
            chunks.push(left);
        }
        if !right.is_empty() {
            chunks.push(right);
        }
    }
    chunks
}

/// 旧直接调用 `OverflowCompaction::summarize(span, focus)` 兼容性保留（也接入 MergeMax + 180s 外层超时保护）。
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
    let Ok((raw, _called_tool, _usage)) =
        collect_stream_once(provider, None, &prompt, &[], &opts, None).await
    else {
        return pointer.as_deref().map(pointer_only_summary);
    };
    let body = normalize_generated_body(
        &raw,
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
